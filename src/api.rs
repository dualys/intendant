use std::collections::HashMap;

use axum::{
    Json, Router,
    extract::{Path, State},
    http::StatusCode,
    response::{IntoResponse, Response},
    routing::{get, patch, post},
};
use chrono::{DateTime, Datelike, Days, Local, NaiveDate, TimeZone, Utc};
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
    schema::{
        conversations, memories, messages, notification_settings, projects, quarterly_goals, tasks,
    },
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
    carry_day_offset: Option<i16>,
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
    carry_day_offset: Option<Option<i16>>,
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

fn quarter(date: NaiveDate) -> (i32, i16) {
    (date.year(), ((date.month() - 1) / 3 + 1) as i16)
}

fn validate_task_due(due: Option<DateTime<Utc>>, today: NaiveDate) -> Result<(), ApiError> {
    validate_task_date(
        due.map(|date| date.with_timezone(&Local).date_naive()),
        today,
    )
}

fn validate_task_date(due: Option<NaiveDate>, today: NaiveDate) -> Result<(), ApiError> {
    let Some(date) = due else {
        return Err(ApiError::BadRequest(
            "Une échéance est nécessaire pour planifier l'ouvrage.".to_owned(),
        ));
    };
    if date.year() != today.year() || quarter(date) < quarter(today) {
        return Err(ApiError::BadRequest(
            "L'échéance doit être dans le trimestre en cours ou un trimestre suivant de cette année.".to_owned(),
        ));
    }
    Ok(())
}

fn quarter_start(date: NaiveDate) -> NaiveDate {
    NaiveDate::from_ymd_opt(date.year(), ((date.month() - 1) / 3) * 3 + 1, 1)
        .expect("le début d'un trimestre est une date valide")
}

fn carried_date(offset: i16, today: NaiveDate) -> NaiveDate {
    let start = quarter_start(today);
    let next_quarter = if start.month() == 10 {
        NaiveDate::from_ymd_opt(start.year() + 1, 1, 1)
    } else {
        NaiveDate::from_ymd_opt(start.year(), start.month() + 3, 1)
    }
    .expect("le début du trimestre suivant est une date valide");
    let end = next_quarter
        .pred_opt()
        .expect("la fin du trimestre est une date valide");
    start
        .checked_add_days(Days::new(offset as u64))
        .unwrap_or(end)
        .min(end)
}

pub fn carry_unfinished(conn: &mut PgConnection, now: DateTime<Local>) -> Result<(), ApiError> {
    let today = now.date_naive();
    let start = Local
        .from_local_datetime(&quarter_start(today).and_hms_opt(0, 0, 0).unwrap())
        .earliest()
        .ok_or_else(|| {
            eprintln!("Impossible de déterminer le début local du trimestre.");
            ApiError::Internal
        })?
        .with_timezone(&Utc);
    conn.transaction::<(), ApiError, _>(|conn| {
        let pending = tasks::table
            .filter(tasks::status.eq_any(["todo", "in_progress"]))
            .filter(tasks::due_at.lt(start))
            .select((tasks::id, tasks::due_at, tasks::carry_day_offset))
            .load::<(i64, Option<DateTime<Utc>>, Option<i16>)>(conn)?;
        for (id, due, saved_offset) in pending {
            let Some(due) = due else { continue };
            let local = due.with_timezone(&Local);
            let offset = saved_offset.unwrap_or_else(|| {
                local
                    .date_naive()
                    .signed_duration_since(quarter_start(local.date_naive()))
                    .num_days() as i16
            });
            let target = carried_date(offset, today).and_time(local.time());
            let next = Local
                .from_local_datetime(&target)
                .earliest()
                .ok_or_else(|| {
                    eprintln!("Impossible de reporter l'échéance locale de la tâche {id}.");
                    ApiError::Internal
                })?
                .with_timezone(&Utc);
            diesel::update(
                tasks::table
                    .find(id)
                    .filter(tasks::status.eq_any(["todo", "in_progress"]))
                    .filter(tasks::due_at.eq(due)),
            )
            .set((
                tasks::due_at.eq(next),
                tasks::carry_day_offset.eq(Some(offset)),
                tasks::updated_at.eq(Utc::now()),
            ))
            .execute(conn)?;
        }
        Ok(())
    })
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

#[derive(Deserialize)]
struct ProjectUpdate {
    #[serde(default, deserialize_with = "deserialize_nullable")]
    description: Option<Option<String>>,
}

async fn update_project(
    State(pool): State<DbPool>,
    Path(id): Path<i64>,
    Json(update): Json<ProjectUpdate>,
) -> Result<Json<Project>, ApiError> {
    let description = update
        .description
        .ok_or_else(|| ApiError::BadRequest("La description doit être fournie.".to_owned()))?;
    let description = description.and_then(|value| {
        let trimmed = value.trim().to_owned();
        (!trimmed.is_empty()).then_some(trimmed)
    });
    with_db(pool, move |conn| {
        Ok(Json(
            diesel::update(projects::table.find(id))
                .set((
                    projects::description.eq(description),
                    projects::updated_at.eq(Utc::now()),
                ))
                .returning(Project::as_returning())
                .get_result(conn)?,
        ))
    })
    .await
}

#[derive(Serialize, Queryable, Selectable)]
#[diesel(table_name = quarterly_goals)]
struct QuarterlyGoal {
    id: i64,
    project_id: i64,
    year: i32,
    quarter: i16,
    content: String,
    created_at: DateTime<Utc>,
    updated_at: DateTime<Utc>,
}

#[derive(Serialize)]
struct CurrentGoals {
    year: i32,
    quarter: i16,
    goals: Vec<QuarterlyGoal>,
}

async fn list_current_goals(State(pool): State<DbPool>) -> Result<Json<CurrentGoals>, ApiError> {
    let (year, quarter) = quarter(Local::now().date_naive());
    with_db(pool, move |conn| {
        let goals = quarterly_goals::table
            .filter(quarterly_goals::year.eq(year))
            .select(QuarterlyGoal::as_select())
            .load(conn)?;
        Ok(Json(CurrentGoals {
            year,
            quarter,
            goals,
        }))
    })
    .await
}

async fn list_project_goals(
    State(pool): State<DbPool>,
    Path(id): Path<i64>,
) -> Result<Json<Vec<QuarterlyGoal>>, ApiError> {
    with_db(pool, move |conn| {
        projects::table
            .find(id)
            .select(projects::id)
            .first::<i64>(conn)?;
        let goals = quarterly_goals::table
            .filter(quarterly_goals::project_id.eq(id))
            .order((
                quarterly_goals::year.desc(),
                quarterly_goals::quarter.desc(),
            ))
            .select(QuarterlyGoal::as_select())
            .load(conn)?;
        Ok(Json(goals))
    })
    .await
}

#[derive(Deserialize)]
struct GoalInput {
    year: i32,
    quarter: i16,
    content: String,
}

async fn save_current_goal(
    State(pool): State<DbPool>,
    Path(id): Path<i64>,
    Json(input): Json<GoalInput>,
) -> Result<Json<QuarterlyGoal>, ApiError> {
    if input.year != Local::now().year() || !(1..=4).contains(&input.quarter) {
        return Err(ApiError::BadRequest(
            "Les objectifs doivent appartenir à un trimestre de l'année en cours.".to_owned(),
        ));
    }
    let content = input.content.trim().to_owned();
    if content.is_empty() {
        return Err(ApiError::BadRequest(
            "Indiquez au moins un objectif.".to_owned(),
        ));
    }
    with_db(pool, move |conn| {
        Ok(Json(
            diesel::insert_into(quarterly_goals::table)
                .values((
                    quarterly_goals::project_id.eq(id),
                    quarterly_goals::year.eq(input.year),
                    quarterly_goals::quarter.eq(input.quarter),
                    quarterly_goals::content.eq(&content),
                ))
                .on_conflict((
                    quarterly_goals::project_id,
                    quarterly_goals::year,
                    quarterly_goals::quarter,
                ))
                .do_update()
                .set((
                    quarterly_goals::content.eq(&content),
                    quarterly_goals::updated_at.eq(Utc::now()),
                ))
                .returning(QuarterlyGoal::as_returning())
                .get_result(conn)?,
        ))
    })
    .await
}

async fn list_tasks(State(pool): State<DbPool>) -> Result<Json<Vec<Task>>, ApiError> {
    with_db(pool, |conn| {
        carry_unfinished(conn, Local::now())?;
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
    validate_task_due(new.due_at, Local::now().date_naive())?;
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
    let mut changes = TaskChanges {
        title: update.title,
        status: update.status,
        priority: update.priority,
        project_id: update.project_id,
        due_at: update.due_at,
        completed_at,
        carry_day_offset: None,
        updated_at: now,
    };
    if matches!(changes.due_at, Some(None)) {
        return Err(ApiError::BadRequest(
            "Une échéance est nécessaire pour planifier l'ouvrage.".to_owned(),
        ));
    }
    with_db(pool, move |conn| {
        if let Some(Some(due)) = changes.due_at {
            let existing = tasks::table
                .find(id)
                .select(tasks::due_at)
                .first::<Option<DateTime<Utc>>>(conn)?;
            if existing != Some(due) {
                validate_task_due(Some(due), Local::now().date_naive())?;
                changes.carry_day_offset = Some(None);
            }
        }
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
    carry_unfinished(conn, Local::now())?;
    let projects: HashMap<i64, (String, bool)> = projects::table
        .select((projects::id, projects::name, projects::is_private))
        .load::<(i64, String, bool)>(conn)?
        .into_iter()
        .map(|(id, name, private)| (id, (name, private)))
        .collect();
    let current = quarter(Local::now().date_naive());
    let infos: Vec<TaskInfo> = tasks::table
        .select(Task::as_select())
        .load(conn)?
        .into_iter()
        .filter(|task| {
            task.due_at
                .is_none_or(|due| quarter(due.with_timezone(&Local).date_naive()) <= current)
        })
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

pub fn spawn_quarter_rollover(pool: DbPool) {
    tokio::spawn(async move {
        loop {
            let pool = pool.clone();
            let result = tokio::task::spawn_blocking(move || {
                let mut conn = pool.get().map_err(|error| {
                    eprintln!("Connexion pour le report impossible : {error}");
                    ApiError::Internal
                })?;
                carry_unfinished(&mut conn, Local::now())
            })
            .await;
            match result {
                Ok(Ok(())) => {}
                Ok(Err(error)) => eprintln!("Report trimestriel impossible : {error:?}"),
                Err(error) => eprintln!("Report trimestriel interrompu : {error}"),
            }
            tokio::time::sleep(std::time::Duration::from_secs(60)).await;
        }
    });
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
            validate_task_date(due, Local::now().date_naive())?;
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
        .route("/api/projects/{id}", patch(update_project))
        .route("/api/projects/{id}/quarter-goals", get(list_project_goals))
        .route(
            "/api/projects/{id}/quarter-goal",
            axum::routing::put(save_current_goal),
        )
        .route("/api/project-goals", get(list_current_goals))
        .route("/api/tasks", get(list_tasks).post(create_task))
        .route("/api/tasks/{id}", patch(update_task).delete(delete_task))
        .route("/api/briefing", get(briefing))
        .route("/api/assistant/message", post(assistant_message))
        .route("/api/memories", get(list_memories))
        .route("/api/settings", get(get_settings).patch(update_settings))
}

#[cfg(test)]
mod tests {
    use super::{TaskUpdate, carried_date, quarter, quarter_start, validate_task_due};
    use chrono::{Local, NaiveDate, TimeZone, Utc};

    #[test]
    fn calendar_quarters_change_at_month_and_year_boundaries() {
        assert_eq!(
            quarter(NaiveDate::from_ymd_opt(2026, 3, 31).unwrap()),
            (2026, 1)
        );
        assert_eq!(
            quarter(NaiveDate::from_ymd_opt(2026, 4, 1).unwrap()),
            (2026, 2)
        );
        assert_eq!(
            quarter(NaiveDate::from_ymd_opt(2026, 7, 1).unwrap()),
            (2026, 3)
        );
        assert_eq!(
            quarter(NaiveDate::from_ymd_opt(2026, 12, 31).unwrap()),
            (2026, 4)
        );
        assert_eq!(
            quarter(NaiveDate::from_ymd_opt(2027, 1, 1).unwrap()),
            (2027, 1)
        );
    }

    #[test]
    fn task_due_date_must_be_in_current_or_later_quarter_this_year() {
        let today = NaiveDate::from_ymd_opt(2026, 4, 1).unwrap();
        let local = |month, day| {
            Local
                .with_ymd_and_hms(2026, month, day, 12, 0, 0)
                .unwrap()
                .with_timezone(&Utc)
        };
        assert!(validate_task_due(None, today).is_err());
        assert!(validate_task_due(Some(local(3, 31)), today).is_err());
        assert!(validate_task_due(Some(local(4, 1)), today).is_ok());
        assert!(validate_task_due(Some(local(12, 31)), today).is_ok());
        assert!(
            validate_task_due(
                Some(
                    Local
                        .with_ymd_and_hms(2027, 1, 1, 12, 0, 0)
                        .unwrap()
                        .with_timezone(&Utc)
                ),
                today
            )
            .is_err()
        );
    }

    #[test]
    fn rollover_preserves_offset_and_clamps_to_shorter_quarters() {
        let date = |year, month, day| NaiveDate::from_ymd_opt(year, month, day).unwrap();
        let offset =
            |due: NaiveDate| due.signed_duration_since(quarter_start(due)).num_days() as i16;
        assert_eq!(
            carried_date(offset(date(2026, 2, 15)), date(2026, 4, 1)),
            date(2026, 5, 16)
        );
        assert_eq!(
            carried_date(offset(date(2025, 12, 31)), date(2026, 1, 1)),
            date(2026, 3, 31)
        );
        assert_eq!(
            carried_date(offset(date(2025, 12, 31)), date(2026, 7, 1)),
            date(2026, 9, 30)
        );
        assert_eq!(
            carried_date(offset(date(2025, 10, 10)), date(2026, 7, 1)),
            date(2026, 7, 10)
        );
    }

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
