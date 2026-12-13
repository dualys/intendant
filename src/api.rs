use std::collections::HashMap;

use axum::{
    Json, Router,
    extract::{Path, State},
    http::StatusCode,
    response::{IntoResponse, Response},
    routing::{get, patch, post},
};
use chrono::{DateTime, Local, Utc};
use diesel::{
    prelude::*,
    r2d2::{ConnectionManager, Pool},
    result::{DatabaseErrorKind, Error as DieselError},
};
use serde::{Deserialize, Serialize};
use serde_json::json;

use crate::{
    advice::daily_briefing,
    command::{Command, describe_date, fold, parse},
    mind::{self, Kind},
    priority::{RankedTask, TaskInfo, TaskStatus, rank_tasks},
    schema::{conversations, memories, messages, notification_settings, projects, tasks},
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

fn deserialize_nullable<'de, D, T>(deserializer: D) -> Result<Option<Option<T>>, D::Error>
where
    D: serde::Deserializer<'de>,
    T: Deserialize<'de>,
{
    Option::<T>::deserialize(deserializer).map(Some)
}

#[derive(Debug, Deserialize)]
struct TaskUpdate {
    title: Option<String>,
    status: Option<String>,
    priority: Option<i16>,
    #[serde(default, deserialize_with = "deserialize_nullable")]
    project_id: Option<Option<i64>>,
    #[serde(default, deserialize_with = "deserialize_nullable")]
    due_at: Option<Option<DateTime<Utc>>>,
}

#[derive(AsChangeset)]
#[diesel(table_name = tasks)]
struct TaskChanges {
    title: Option<String>,
    status: Option<String>,
    priority: Option<i16>,
    project_id: Option<Option<i64>>,
    due_at: Option<Option<DateTime<Utc>>>,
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
        project_id: update.project_id,
        due_at: update.due_at,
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

async fn delete_task(
    State(pool): State<DbPool>,
    Path(id): Path<i64>,
) -> Result<StatusCode, ApiError> {
    with_db(pool, move |conn| {
        diesel::delete(tasks::table.find(id))
            .returning(tasks::id)
            .get_result::<i64>(conn)?;
        Ok(StatusCode::NO_CONTENT)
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
    with_db(pool, |conn| build_briefing(conn).map(Json)).await
}

pub fn load_ranked(conn: &mut PgConnection) -> Result<Vec<RankedTask>, ApiError> {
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
    Ok(rank_tasks(&infos, Utc::now()))
}

fn build_briefing(conn: &mut PgConnection) -> Result<Briefing, ApiError> {
    let ranked = load_ranked(conn)?;
    Ok(Briefing {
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
    })
}

#[derive(Deserialize)]
struct Message {
    message: String,
}

#[derive(Serialize)]
struct Reply {
    reply: String,
}

fn quoted(title: &str) -> String {
    format!("« {title} »")
}

fn run_command(conn: &mut PgConnection, command: Command, text: &str) -> Result<String, ApiError> {
    match command {
        Command::Briefing => Ok(build_briefing(conn)?.text),
        Command::Remember { text } => {
            diesel::insert_into(memories::table)
                .values(memories::content.eq(&text))
                .execute(conn)?;
            Ok(format!("Je le retiens, messire : {}.", quoted(&text)))
        }
        Command::ListMemories => {
            let list: Vec<String> = memories::table
                .select(memories::content)
                .order(memories::id.desc())
                .limit(8)
                .load(conn)?;
            if list.is_empty() {
                return Ok("Je ne garde encore aucun souvenir, messire. \
                           Dites-moi : « souviens-toi que… »."
                    .to_owned());
            }
            let lines: Vec<String> = list.iter().map(|m| format!("- {m}")).collect();
            Ok(format!(
                "Voici ce que je garde en mémoire :\n{}",
                lines.join("\n")
            ))
        }
        Command::NightReminders { enabled } => {
            diesel::update(notification_settings::table)
                .set(notification_settings::night_notifications_enabled.eq(enabled))
                .execute(conn)?;
            Ok(if enabled {
                "Fort bien : je pourrai vous rappeler vos ouvrages même la nuit.".to_owned()
            } else {
                "Entendu : je vous laisserai dormir, aucun rappel ne troublera vos nuits."
                    .to_owned()
            })
        }
        Command::Unknown => recall_reply(conn, text),
        Command::AddTask {
            title,
            due,
            priority,
            project,
        } => {
            let mut opened = false;
            let project_id = match project {
                None => None,
                Some(name) => {
                    let wanted = fold(&name);
                    let existing: Vec<(i64, String)> = projects::table
                        .select((projects::id, projects::name))
                        .load(conn)?;
                    match existing.into_iter().find(|(_, n)| fold(n) == wanted) {
                        Some((id, _)) => Some(id),
                        None => {
                            opened = true;
                            Some(
                                diesel::insert_into(projects::table)
                                    .values(projects::name.eq(&name))
                                    .returning(projects::id)
                                    .get_result(conn)?,
                            )
                        }
                    }
                }
            };
            let due_at = due.and_then(|date| {
                date.and_hms_opt(18, 0, 0)?
                    .and_local_timezone(Local)
                    .earliest()
                    .map(|date| date.with_timezone(&Utc))
            });
            diesel::insert_into(tasks::table)
                .values(&NewTask {
                    project_id,
                    title: title.clone(),
                    description: None,
                    priority,
                    is_private: false,
                    due_at,
                })
                .execute(conn)?;
            let mut reply = format!("C'est consigné, messire : {}", quoted(&title));
            if let Some(date) = due {
                reply.push_str(&format!(", pour {}", describe_date(date)));
            }
            if opened {
                reply.push_str(", et j'ai ouvert le projet que vous évoquiez");
            }
            reply.push('.');
            Ok(reply)
        }
        Command::CompleteTask { title } => {
            let wanted = fold(&title);
            let matches: Vec<(i64, String)> = tasks::table
                .filter(tasks::status.eq_any(["todo", "in_progress"]))
                .select((tasks::id, tasks::title))
                .load::<(i64, String)>(conn)?
                .into_iter()
                .filter(|(_, t)| {
                    let t = fold(t);
                    t.contains(&wanted) || wanted.contains(&t)
                })
                .collect();
            match matches.as_slice() {
                [] => Ok(format!(
                    "Je ne trouve aucun ouvrage en cours qui ressemble à {}.",
                    quoted(&title)
                )),
                [(id, found)] => {
                    let now = Utc::now();
                    diesel::update(tasks::table.find(id))
                        .set((
                            tasks::status.eq("done"),
                            tasks::completed_at.eq(Some(now)),
                            tasks::updated_at.eq(now),
                        ))
                        .execute(conn)?;
                    Ok(format!(
                        "Fort bien, messire : {} est accompli.",
                        quoted(found)
                    ))
                }
                many => Ok(format!(
                    "Plusieurs ouvrages conviendraient ({}). Précisez lequel, je vous prie.",
                    many.iter()
                        .map(|(_, t)| quoted(t))
                        .collect::<Vec<_>>()
                        .join(", ")
                )),
            }
        }
    }
}

const HELP: &str = "Pardonnez-moi, messire, je n'ai pas bien saisi. Dites par exemple : \
    « ajoute écrire l'article pour vendredi, urgent dans le projet Blog », \
    « j'ai terminé l'article » ou « suis-je à jour ? ».";

/// Interroge la mémoire associative (Kōgnitara) pour les phrases que l'analyseur ne comprend pas.
fn recall_reply(conn: &mut PgConnection, text: &str) -> Result<String, ApiError> {
    let projs: Vec<(i64, String)> = projects::table
        .select((projects::id, projects::name))
        .load(conn)?;
    let open: Vec<(i64, String, String)> = tasks::table
        .filter(tasks::status.ne("done"))
        .select((tasks::id, tasks::title, tasks::status))
        .load(conn)?;
    let mems: Vec<(i64, String)> = memories::table
        .select((memories::id, memories::content))
        .load(conn)?;

    let found = {
        let mut mind = mind::global().lock().unwrap_or_else(|e| e.into_inner());
        for (id, name) in &projs {
            mind.teach(Kind::Project, *id, name, "");
        }
        for (id, title, _) in &open {
            mind.teach(Kind::Task, *id, title, "");
        }
        for (id, content) in &mems {
            mind.teach(Kind::Memory, *id, content, "");
        }
        let found = mind.recall(text);
        mind.save();
        found
    };

    let lines: Vec<String> = found
        .iter()
        .filter_map(|(kind, id)| match kind {
            Kind::Project => projs
                .iter()
                .find(|p| p.0 == *id)
                .map(|p| format!("- le projet {}", quoted(&p.1))),
            Kind::Task => open
                .iter()
                .find(|t| t.0 == *id)
                .map(|t| format!("- l'ouvrage {} ({})", quoted(&t.1), t.2)),
            Kind::Memory => mems
                .iter()
                .find(|m| m.0 == *id)
                .map(|m| format!("- un souvenir : {}", quoted(&m.1))),
        })
        .take(4)
        .collect();
    if lines.is_empty() {
        return Ok(HELP.to_owned());
    }
    Ok(format!("Cela me rappelle, messire :\n{}", lines.join("\n")))
}

async fn assistant_message(
    State(pool): State<DbPool>,
    Json(input): Json<Message>,
) -> Result<Json<Reply>, ApiError> {
    let command = parse(&input.message, Local::now().date_naive());
    with_db(pool, move |conn| {
        let reply = run_command(conn, command, &input.message)?;
        log_exchange(conn, &input.message, &reply)?;
        Ok(Json(Reply { reply }))
    })
    .await
}

/// Conserve l'échange dans l'unique conversation du majordome.
fn log_exchange(conn: &mut PgConnection, user: &str, assistant: &str) -> Result<(), ApiError> {
    let existing: Option<i64> = conversations::table
        .select(conversations::id)
        .order(conversations::id)
        .first(conn)
        .optional()?;
    let conversation_id = match existing {
        Some(id) => id,
        None => diesel::insert_into(conversations::table)
            .default_values()
            .returning(conversations::id)
            .get_result(conn)?,
    };
    for (role, content) in [("user", user), ("assistant", assistant)] {
        diesel::insert_into(messages::table)
            .values((
                messages::conversation_id.eq(conversation_id),
                messages::role.eq(role),
                messages::content.eq(content),
            ))
            .execute(conn)?;
    }
    diesel::update(conversations::table.find(conversation_id))
        .set(conversations::updated_at.eq(Utc::now()))
        .execute(conn)?;
    Ok(())
}

#[derive(Serialize, Queryable, Selectable)]
#[diesel(table_name = memories)]
struct Memory {
    id: i64,
    content: String,
    created_at: DateTime<Utc>,
}

async fn list_memories(State(pool): State<DbPool>) -> Result<Json<Vec<Memory>>, ApiError> {
    with_db(pool, |conn| {
        Ok(Json(
            memories::table
                .select(Memory::as_select())
                .order(memories::id.desc())
                .load(conn)?,
        ))
    })
    .await
}

#[derive(Serialize, Queryable, Selectable)]
#[diesel(table_name = notification_settings)]
pub struct Settings {
    pub night_notifications_enabled: bool,
    pub min_interval_minutes: i32,
}

pub fn load_settings(conn: &mut PgConnection) -> Result<Settings, ApiError> {
    Ok(notification_settings::table
        .select(Settings::as_select())
        .first(conn)?)
}

#[derive(Deserialize, AsChangeset)]
#[diesel(table_name = notification_settings)]
struct SettingsUpdate {
    night_notifications_enabled: Option<bool>,
    min_interval_minutes: Option<i32>,
}

async fn get_settings(State(pool): State<DbPool>) -> Result<Json<Settings>, ApiError> {
    with_db(pool, |conn| load_settings(conn).map(Json)).await
}

async fn update_settings(
    State(pool): State<DbPool>,
    Json(update): Json<SettingsUpdate>,
) -> Result<Json<Settings>, ApiError> {
    with_db(pool, move |conn| {
        if update.night_notifications_enabled.is_some() || update.min_interval_minutes.is_some() {
            diesel::update(notification_settings::table)
                .set(&update)
                .execute(conn)?;
        }
        load_settings(conn).map(Json)
    })
    .await
}

pub fn routes() -> Router<DbPool> {
    Router::new()
        .route("/api/projects", get(list_projects).post(create_project))
        .route("/api/tasks", get(list_tasks).post(create_task))
        .route("/api/tasks/{id}", patch(update_task).delete(delete_task))
        .route("/api/briefing", get(briefing))
        .route("/api/assistant/message", post(assistant_message))
        .route("/api/memories", get(list_memories))
        .route("/api/settings", get(get_settings).patch(update_settings))
}

#[cfg(test)]
mod tests {
    use super::TaskUpdate;

    #[test]
    fn task_update_distinguishes_omitted_fields_from_null_values() {
        let omitted: TaskUpdate = serde_json::from_value(serde_json::json!({})).unwrap();
        assert_eq!(omitted.project_id, None);
        assert_eq!(omitted.due_at, None);

        let cleared: TaskUpdate =
            serde_json::from_value(serde_json::json!({"project_id": null, "due_at": null}))
                .unwrap();
        assert_eq!(cleared.project_id, Some(None));
        assert_eq!(cleared.due_at, Some(None));
    }
}
