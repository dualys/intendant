use std::collections::HashMap;

use axum::{
    Json, Router,
    extract::{Path, State},
    http::StatusCode,
    response::{IntoResponse, Response},
    routing::{get, patch},
};
use chrono::{DateTime, Utc};
use diesel::{
    prelude::*,
    r2d2::{ConnectionManager, Pool},
    result::{DatabaseErrorKind, Error as DieselError},
};
use serde::{Deserialize, Serialize};
use serde_json::json;

use crate::{
    advice::daily_briefing,
    priority::{TaskInfo, TaskStatus, rank_tasks},
    schema::{projects, tasks},
};

pub type DbPool = Pool<ConnectionManager<PgConnection>>;

pub fn pool(url: &str) -> Result<DbPool, diesel::r2d2::PoolError> {
    Pool::builder()
        .max_size(4)
        .build(ConnectionManager::new(url))
}

#[derive(Debug)]
pub enum ApiError {
    BadRequest(String),
    NotFound,
    Internal,
}

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        let (status, message) = match self {
            Self::BadRequest(message) => (StatusCode::BAD_REQUEST, message),
            Self::NotFound => (StatusCode::NOT_FOUND, "Introuvable.".to_owned()),
            Self::Internal => (
                StatusCode::INTERNAL_SERVER_ERROR,
                "Une erreur est survenue dans la base de données.".to_owned(),
            ),
        };
        (status, Json(json!({ "error": message }))).into_response()
    }
}

impl From<DieselError> for ApiError {
    fn from(error: DieselError) -> Self {
        match error {
            DieselError::NotFound => Self::NotFound,
            DieselError::DatabaseError(
                DatabaseErrorKind::CheckViolation | DatabaseErrorKind::ForeignKeyViolation,
                _,
            ) => Self::BadRequest("Les valeurs fournies ne sont pas valides.".to_owned()),
            other => {
                eprintln!("Erreur de base de données : {other}");
                Self::Internal
            }
        }
    }
}

/// Exécute une requête Diesel (bloquante) hors du thread asynchrone.
async fn with_db<T, F>(pool: DbPool, work: F) -> Result<T, ApiError>
where
    T: Send + 'static,
    F: FnOnce(&mut PgConnection) -> Result<T, ApiError> + Send + 'static,
{
    tokio::task::spawn_blocking(move || {
        let mut conn = pool.get().map_err(|error| {
            eprintln!("Connexion à la base impossible : {error}");
            ApiError::Internal
        })?;
        work(&mut conn)
    })
    .await
    .map_err(|_| ApiError::Internal)?
}

#[derive(Debug, Serialize, Queryable, Selectable)]
#[diesel(table_name = projects)]
struct Project {
    id: i64,
    name: String,
    description: Option<String>,
    status: String,
    is_private: bool,
    due_at: Option<DateTime<Utc>>,
    created_at: DateTime<Utc>,
    updated_at: DateTime<Utc>,
}

#[derive(Debug, Deserialize, Insertable)]
#[diesel(table_name = projects)]
struct NewProject {
    name: String,
    description: Option<String>,
    #[serde(default)]
    is_private: bool,
    due_at: Option<DateTime<Utc>>,
}

#[derive(Debug, Serialize, Queryable, Selectable)]
#[diesel(table_name = tasks)]
struct Task {
    id: i64,
    project_id: Option<i64>,
    title: String,
    description: Option<String>,
    status: String,
    priority: i16,
    is_private: bool,
    due_at: Option<DateTime<Utc>>,
    completed_at: Option<DateTime<Utc>>,
    created_at: DateTime<Utc>,
    updated_at: DateTime<Utc>,
}

#[derive(Debug, Deserialize, Insertable)]
#[diesel(table_name = tasks)]
struct NewTask {
    project_id: Option<i64>,
    title: String,
    description: Option<String>,
    priority: Option<i16>,
    #[serde(default)]
    is_private: bool,
    due_at: Option<DateTime<Utc>>,
}

#[derive(Debug, Deserialize)]
struct TaskUpdate {
    title: Option<String>,
    status: Option<String>,
    priority: Option<i16>,
}

#[derive(AsChangeset)]
#[diesel(table_name = tasks)]
struct TaskChanges {
    title: Option<String>,
    status: Option<String>,
    priority: Option<i16>,
    completed_at: Option<Option<DateTime<Utc>>>,
    updated_at: DateTime<Utc>,
}

fn parse_status(value: &str) -> Option<TaskStatus> {
    match value {
        "todo" => Some(TaskStatus::Todo),
        "in_progress" => Some(TaskStatus::InProgress),
        "done" => Some(TaskStatus::Done),
        "cancelled" => Some(TaskStatus::Cancelled),
        _ => None,
    }
}

async fn list_projects(State(pool): State<DbPool>) -> Result<Json<Vec<Project>>, ApiError> {
    with_db(pool, |conn| {
        Ok(Json(
            projects::table
                .select(Project::as_select())
                .order(projects::id)
                .load(conn)?,
        ))
    })
    .await
}

async fn create_project(
    State(pool): State<DbPool>,
    Json(new): Json<NewProject>,
) -> Result<(StatusCode, Json<Project>), ApiError> {
    with_db(pool, move |conn| {
        let project = diesel::insert_into(projects::table)
            .values(&new)
            .returning(Project::as_returning())
            .get_result(conn)?;
        Ok((StatusCode::CREATED, Json(project)))
    })
    .await
}

async fn list_tasks(State(pool): State<DbPool>) -> Result<Json<Vec<Task>>, ApiError> {
    with_db(pool, |conn| {
        Ok(Json(
            tasks::table
                .select(Task::as_select())
                .order(tasks::id)
                .load(conn)?,
        ))
    })
    .await
}

async fn create_task(
    State(pool): State<DbPool>,
    Json(new): Json<NewTask>,
) -> Result<(StatusCode, Json<Task>), ApiError> {
    with_db(pool, move |conn| {
        let task = diesel::insert_into(tasks::table)
            .values(&new)
            .returning(Task::as_returning())
            .get_result(conn)?;
        Ok((StatusCode::CREATED, Json(task)))
    })
    .await
}

async fn update_task(
    State(pool): State<DbPool>,
    Path(id): Path<i64>,
    Json(update): Json<TaskUpdate>,
) -> Result<Json<Task>, ApiError> {
    let now = Utc::now();
    let completed_at = match update.status.as_deref() {
        None => None,
        Some(status) => match parse_status(status) {
            Some(TaskStatus::Done) => Some(Some(now)),
            Some(_) => Some(None),
            None => return Err(ApiError::BadRequest("Statut inconnu.".to_owned())),
        },
    };
    let changes = TaskChanges {
        title: update.title,
        status: update.status,
        priority: update.priority,
        completed_at,
        updated_at: now,
    };
    with_db(pool, move |conn| {
        Ok(Json(
            diesel::update(tasks::table.find(id))
                .set(&changes)
                .returning(Task::as_returning())
                .get_result(conn)?,
        ))
    })
    .await
}

#[derive(Serialize)]
struct BriefingTask {
    id: i64,
    title: String,
    project: Option<String>,
    score: i32,
}

#[derive(Serialize)]
struct Briefing {
    text: String,
    tasks: Vec<BriefingTask>,
}

async fn briefing(State(pool): State<DbPool>) -> Result<Json<Briefing>, ApiError> {
    with_db(pool, |conn| {
        let projects: HashMap<i64, (String, bool)> = projects::table
            .select((projects::id, projects::name, projects::is_private))
            .load::<(i64, String, bool)>(conn)?
            .into_iter()
            .map(|(id, name, private)| (id, (name, private)))
            .collect();
        let infos: Vec<TaskInfo> = tasks::table
            .select(Task::as_select())
            .load(conn)?
            .into_iter()
            .filter_map(|task| {
                let project = task.project_id.and_then(|id| projects.get(&id));
                Some(TaskInfo {
                    id: task.id,
                    title: task.title,
                    project: project.map(|(name, _)| name.clone()),
                    status: parse_status(&task.status)?,
                    priority: task.priority,
                    due_at: task.due_at,
                    updated_at: task.updated_at,
                    is_private: task.is_private || project.is_some_and(|(_, private)| *private),
                })
            })
            .collect();
        let ranked = rank_tasks(&infos, Utc::now());
        Ok(Json(Briefing {
            text: daily_briefing(&ranked),
            tasks: ranked
                .into_iter()
                .map(|ranked| BriefingTask {
                    id: ranked.task.id,
                    title: ranked.task.title,
                    project: ranked.task.project,
                    score: ranked.score,
                })
                .collect(),
        }))
    })
    .await
}

pub fn routes() -> Router<DbPool> {
    Router::new()
        .route("/api/projects", get(list_projects).post(create_project))
        .route("/api/tasks", get(list_tasks).post(create_task))
        .route("/api/tasks/{id}", patch(update_task))
        .route("/api/briefing", get(briefing))
}
