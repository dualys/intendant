use chrono::{DateTime, Duration, Utc};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TaskStatus {
    Todo,
    InProgress,
    Done,
    Cancelled,
}

#[derive(Debug, Clone)]
pub struct TaskInfo {
    pub id: i64,
    pub title: String,
    pub project: Option<String>,
    pub status: TaskStatus,
    /// De 0 (basse) à 3 (haute), comme dans la base de données.
    pub priority: i16,
    pub due_at: Option<DateTime<Utc>>,
    pub updated_at: DateTime<Utc>,
    /// Servira à exclure la tâche de tout envoi à un service externe (Gemini).
    #[allow(dead_code)]
    pub is_private: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Reason {
    Overdue { days: i64 },
    DueWithin { hours: i64 },
    Neglected { days: i64 },
    HighPriority,
}

#[derive(Debug, Clone)]
pub struct RankedTask {
    pub task: TaskInfo,
    pub score: i32,
    pub reasons: Vec<Reason>,
}

fn urgency(task: &TaskInfo, now: DateTime<Utc>, reasons: &mut Vec<Reason>) -> i32 {
    let Some(due_at) = task.due_at else {
        return 0;
    };
    let remaining = due_at - now;
    if remaining < Duration::zero() {
        let days = (-remaining).num_days();
        reasons.push(Reason::Overdue { days });
        return 100 + days.min(30) as i32;
    }
    let hours = remaining.num_hours();
    let (score, notable) = match hours {
        0..=23 => (80, true),
        24..=71 => (60, true),
        72..=167 => (40, true),
        168..=335 => (20, false),
        _ => (5, false),
    };
    if notable {
        reasons.push(Reason::DueWithin { hours });
    }
    score
}

fn neglect(task: &TaskInfo, now: DateTime<Utc>, reasons: &mut Vec<Reason>) -> i32 {
    let days = (now - task.updated_at).num_days();
    let score = match days {
        14.. => 20,
        7..=13 => 12,
        3..=6 => 5,
        _ => 0,
    };
    if score >= 12 {
        reasons.push(Reason::Neglected { days });
    }
    score
}

/// Classe les tâches actives de la plus à la moins pertinente pour aujourd'hui.
pub fn rank_tasks(tasks: &[TaskInfo], now: DateTime<Utc>) -> Vec<RankedTask> {
    let mut ranked: Vec<RankedTask> = tasks
        .iter()
        .filter(|task| matches!(task.status, TaskStatus::Todo | TaskStatus::InProgress))
        .map(|task| {
            let mut reasons = Vec::new();
            let priority = i32::from(task.priority.clamp(0, 3));
            if priority == 3 {
                reasons.push(Reason::HighPriority);
            }
            let score =
                urgency(task, now, &mut reasons) + neglect(task, now, &mut reasons) + priority * 10;
            RankedTask {
                task: task.clone(),
                score,
                reasons,
            }
        })
        .collect();
    ranked.sort_by(|a, b| {
        b.score
            .cmp(&a.score)
            .then_with(|| a.task.due_at.cmp(&b.task.due_at))
            .then_with(|| a.task.id.cmp(&b.task.id))
    });
    ranked
}

#[cfg(test)]
mod tests {
    use super::*;

    fn now() -> DateTime<Utc> {
        DateTime::parse_from_rfc3339("2026-12-13T12:00:00Z")
            .unwrap()
            .with_timezone(&Utc)
    }

    fn task(id: i64, priority: i16, due_in: Option<Duration>, idle: Duration) -> TaskInfo {
        TaskInfo {
            id,
            title: format!("Tâche {id}"),
            project: None,
            status: TaskStatus::Todo,
            priority,
            due_at: due_in.map(|delta| now() + delta),
            updated_at: now() - idle,
            is_private: false,
        }
    }

    #[test]
    fn overdue_comes_before_everything_else() {
        let tasks = [
            task(1, 3, Some(Duration::days(2)), Duration::zero()),
            task(2, 0, Some(-Duration::days(1)), Duration::zero()),
        ];
        let ranked = rank_tasks(&tasks, now());
        assert_eq!(ranked[0].task.id, 2);
        assert_eq!(ranked[0].reasons, vec![Reason::Overdue { days: 1 }]);
    }

    #[test]
    fn neglected_task_outranks_fresh_one_with_same_deadline() {
        let tasks = [
            task(1, 1, Some(Duration::days(5)), Duration::days(1)),
            task(2, 1, Some(Duration::days(5)), Duration::days(15)),
        ];
        let ranked = rank_tasks(&tasks, now());
        assert_eq!(ranked[0].task.id, 2);
        assert!(ranked[0].reasons.contains(&Reason::Neglected { days: 15 }));
    }

    #[test]
    fn finished_tasks_are_ignored_and_ties_are_stable() {
        let mut done = task(1, 3, Some(-Duration::days(1)), Duration::zero());
        done.status = TaskStatus::Done;
        let tasks = [
            done,
            task(3, 1, None, Duration::zero()),
            task(2, 1, None, Duration::zero()),
        ];
        let ranked = rank_tasks(&tasks, now());
        let ids: Vec<i64> = ranked.iter().map(|r| r.task.id).collect();
        assert_eq!(ids, vec![2, 3]);
    }

    #[test]
    fn out_of_range_priority_is_clamped() {
        let ranked = rank_tasks(&[task(1, 9, None, Duration::zero())], now());
        assert_eq!(ranked[0].score, 30);
    }
}
