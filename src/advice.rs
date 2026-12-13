use crate::priority::{RankedTask, Reason};

const MAX_SUGGESTIONS: usize = 3;

fn reason_text(reason: &Reason) -> String {
    match reason {
        Reason::Overdue { days: 0 } => "son terme est passé depuis quelques heures".to_owned(),
        Reason::Overdue { days: 1 } => "son terme est passé depuis hier".to_owned(),
        Reason::Overdue { days } => format!("son terme est passé depuis {days} jours"),
        Reason::DueWithin { hours } if *hours < 24 => "son terme approche en ce jour".to_owned(),
        Reason::DueWithin { hours } => format!("son terme approche dans {} jours", hours / 24),
        Reason::Neglected { days } => format!("elle n'a point été touchée depuis {days} jours"),
        Reason::HighPriority => "vous l'avez jugée de haute importance".to_owned(),
    }
}

/// Courte phrase pour une notification. Une tâche privée n'affiche jamais son titre.
pub fn reminder_message(entry: &RankedTask) -> String {
    let name = if entry.task.is_private {
        "un ouvrage que vous avez voulu discret".to_owned()
    } else {
        format!("« {} »", entry.task.title)
    };
    // L'échéance et la négligence parlent plus que la simple importance.
    let reason = entry
        .reasons
        .iter()
        .find(|reason| !matches!(reason, Reason::HighPriority))
        .or(entry.reasons.first())
        .map(reason_text)
        .unwrap_or_else(|| "il mérite votre attention".to_owned());
    format!("Messire, {name} : {reason}. Si cela vous agrée, jetez-y un œil.")
}

/// Rédige le conseil du jour. Les titres privés ne sont jamais envoyés à un
/// service externe : ce texte est produit uniquement en local.
pub fn daily_briefing(ranked: &[RankedTask]) -> String {
    if ranked.is_empty() {
        return "Bien le bonjour, messire. Nul ouvrage ne vous attend ce jour : \
                profitez de ce répit, et dites-moi si une nouvelle entreprise vous vient à l'esprit."
            .to_owned();
    }
    let mut text = String::from(
        "Bien le bonjour, messire. Si cela vous agrée, voici ce qui me semble mériter votre attention :",
    );
    for (index, entry) in ranked.iter().take(MAX_SUGGESTIONS).enumerate() {
        text.push_str(&format!("\n{}. {}", index + 1, entry.task.title));
        if let Some(project) = &entry.task.project {
            text.push_str(&format!(" (projet {project})"));
        }
        if !entry.reasons.is_empty() {
            let reasons: Vec<String> = entry.reasons.iter().map(reason_text).collect();
            text.push_str(&format!(" — {}", reasons.join(", ")));
        }
    }
    if ranked.len() > MAX_SUGGESTIONS {
        text.push_str(&format!(
            "\nD'autres ouvrages patientent encore, au nombre de {}.",
            ranked.len() - MAX_SUGGESTIONS
        ));
    }
    text.push_str("\nLibre à vous d'en décider autrement ; je demeure à votre service.");
    text
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::priority::{TaskInfo, TaskStatus};
    use chrono::Utc;

    fn ranked(title: &str, reasons: Vec<Reason>) -> RankedTask {
        RankedTask {
            task: TaskInfo {
                id: 1,
                title: title.to_owned(),
                project: Some("Site".to_owned()),
                status: TaskStatus::Todo,
                priority: 1,
                due_at: None,
                updated_at: Utc::now(),
                is_private: false,
            },
            score: 10,
            reasons,
        }
    }

    #[test]
    fn empty_list_gets_a_calm_message() {
        assert!(daily_briefing(&[]).contains("Nul ouvrage"));
    }

    #[test]
    fn briefing_suggests_without_commanding_and_limits_the_list() {
        let list: Vec<RankedTask> = (0..5)
            .map(|i| ranked(&format!("Ouvrage {i}"), vec![Reason::Overdue { days: 2 }]))
            .collect();
        let text = daily_briefing(&list);
        assert!(text.contains("Si cela vous agrée"));
        assert!(text.contains("3. Ouvrage 2"));
        assert!(!text.contains("Ouvrage 3"));
        assert!(text.contains("au nombre de 2"));
        assert!(text.contains("projet Site"));
    }
}
