use std::{collections::HashMap, env, process::Command, time::Duration};

use chrono::{DateTime, Local, Timelike, Utc};
use diesel::prelude::*;

use crate::{
    advice::reminder_message,
    api::{ApiError, DbPool, Settings, load_ranked, load_settings},
    priority::RankedTask,
    schema::reminders,
};

const TICK: Duration = Duration::from_secs(60);
const NIGHT_START: u32 = 22;
const NIGHT_END: u32 = 7;

fn is_night(hour: u32) -> bool {
    !(NIGHT_END..NIGHT_START).contains(&hour)
}

/// Choisit la tâche à rappeler maintenant, s'il y en a une.
/// Les rappels sont espacés : un délai global, puis un délai plus long pour une même tâche.
fn pick<'a>(
    ranked: &'a [RankedTask],
    settings: &Settings,
    last_sent: Option<DateTime<Utc>>,
    last_per_task: &HashMap<i64, DateTime<Utc>>,
    now: DateTime<Utc>,
    local_hour: u32,
) -> Option<&'a RankedTask> {
    if !settings.night_notifications_enabled && is_night(local_hour) {
        return None;
    }
    let interval = chrono::Duration::minutes(i64::from(settings.min_interval_minutes));
    if last_sent.is_some_and(|sent| now - sent < interval) {
        return None;
    }
    let cooldown = (interval * 3).max(chrono::Duration::hours(3));
    ranked.iter().find(|entry| {
        !entry.reasons.is_empty()
            && last_per_task
                .get(&entry.task.id)
                .is_none_or(|sent| now - *sent >= cooldown)
    })
}

fn notify(message: &str) {
    match Command::new("notify-send")
        .args(["--app-name=Majordome", "Majordome", message])
        .status()
    {
        Ok(status) if status.success() => {}
        Ok(status) => eprintln!("notify-send a échoué ({status})."),
        Err(error) => eprintln!("notify-send est introuvable ou inutilisable : {error}"),
    }
}

fn tick(pool: &DbPool) -> Result<(), ApiError> {
    let mut conn = pool.get().map_err(|_| ApiError::Internal)?;
    let conn = &mut conn;
    let settings = load_settings(conn)?;
    let now = Utc::now();
    let sent: Vec<(Option<i64>, Option<DateTime<Utc>>)> = reminders::table
        .filter(reminders::sent_at.is_not_null())
        .group_by(reminders::task_id)
        .select((reminders::task_id, diesel::dsl::max(reminders::sent_at)))
        .load(conn)?;
    let last_sent = sent.iter().filter_map(|(_, at)| *at).max();
    let last_per_task: HashMap<i64, DateTime<Utc>> = sent
        .into_iter()
        .filter_map(|(task, at)| Some((task?, at?)))
        .collect();
    let ranked = load_ranked(conn)?;
    let Some(entry) = pick(
        &ranked,
        &settings,
        last_sent,
        &last_per_task,
        now,
        Local::now().hour(),
    ) else {
        return Ok(());
    };
    let message = reminder_message(entry);
    notify(&message);
    diesel::insert_into(reminders::table)
        .values((
            reminders::task_id.eq(entry.task.id),
            reminders::message.eq(&message),
            reminders::scheduled_at.eq(now),
            reminders::sent_at.eq(now),
        ))
        .execute(conn)?;
    Ok(())
}

/// Lance la boucle de rappels, sauf si INTENDANT_NO_REMINDERS est définie.
pub fn spawn(pool: DbPool) {
    if env::var_os("INTENDANT_NO_REMINDERS").is_some() {
        println!("Rappels désactivés (INTENDANT_NO_REMINDERS).");
        return;
    }
    tokio::spawn(async move {
        loop {
            let pool = pool.clone();
            match tokio::task::spawn_blocking(move || tick(&pool)).await {
                Ok(Ok(())) => {}
                Ok(Err(_)) | Err(_) => eprintln!("Les rappels n'ont pu être préparés."),
            }
            tokio::time::sleep(TICK).await;
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::priority::{Reason, TaskInfo, TaskStatus};

    fn entry(id: i64, with_reason: bool) -> RankedTask {
        RankedTask {
            task: TaskInfo {
                id,
                title: format!("tâche {id}"),
                project: None,
                status: TaskStatus::Todo,
                priority: 1,
                due_at: None,
                updated_at: Utc::now(),
                is_private: false,
            },
            score: 100,
            reasons: if with_reason {
                vec![Reason::HighPriority]
            } else {
                vec![]
            },
        }
    }

    fn settings(night: bool) -> Settings {
        Settings {
            night_notifications_enabled: night,
            min_interval_minutes: 60,
        }
    }

    #[test]
    fn respects_night_interval_and_cooldown() {
        let now = Utc::now();
        let ranked = vec![entry(1, false), entry(2, true), entry(3, true)];
        let none = HashMap::new();

        // La première tâche à raison valable est choisie.
        assert_eq!(
            pick(&ranked, &settings(true), None, &none, now, 12)
                .unwrap()
                .task
                .id,
            2
        );
        // Nuit désactivée : silence de 22 h à 7 h, mais pas en journée.
        assert!(pick(&ranked, &settings(false), None, &none, now, 23).is_none());
        assert!(pick(&ranked, &settings(false), None, &none, now, 3).is_none());
        assert!(pick(&ranked, &settings(false), None, &none, now, 7).is_some());
        assert!(pick(&ranked, &settings(true), None, &none, now, 23).is_some());
        // Délai minimal entre deux rappels.
        let recent = Some(now - chrono::Duration::minutes(30));
        assert!(pick(&ranked, &settings(true), recent, &none, now, 12).is_none());
        // Une tâche déjà rappelée récemment laisse la place à la suivante.
        let per_task = HashMap::from([(2, now - chrono::Duration::minutes(90))]);
        let old = Some(now - chrono::Duration::minutes(90));
        assert_eq!(
            pick(&ranked, &settings(true), old, &per_task, now, 12)
                .unwrap()
                .task
                .id,
            3
        );
    }
}
