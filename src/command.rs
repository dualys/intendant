use chrono::{Datelike, Duration, NaiveDate};

#[derive(Debug, PartialEq, Eq)]
pub enum Command {
    AddTask {
        title: String,
        due: Option<NaiveDate>,
        /// De 0 à 3 ; absente si l'utilisateur n'en a rien dit.
        priority: Option<i16>,
        project: Option<String>,
    },
    CompleteTask {
        title: String,
    },
    Briefing,
    Remember {
        text: String,
    },
    ListMemories,
    NightReminders {
        enabled: bool,
    },
    Unknown,
}

/// Minuscules sans accents, caractère pour caractère, pour comparer sans se soucier de l'orthographe.
pub fn fold(text: &str) -> String {
    text.chars()
        .flat_map(char::to_lowercase)
        .map(|c| match c {
            'à' | 'â' | 'ä' => 'a',
            'é' | 'è' | 'ê' | 'ë' => 'e',
            'î' | 'ï' => 'i',
            'ô' | 'ö' => 'o',
            'ù' | 'û' | 'ü' => 'u',
            'ç' => 'c',
            '’' => '\'',
            other => other,
        })
        .collect()
}

const WEEKDAYS: [&str; 7] = [
    "lundi", "mardi", "mercredi", "jeudi", "vendredi", "samedi", "dimanche",
];

pub fn weekday_name(date: NaiveDate) -> &'static str {
    WEEKDAYS[date.weekday().num_days_from_monday() as usize]
}

const MONTHS: [&str; 12] = [
    "janvier",
    "février",
    "mars",
    "avril",
    "mai",
    "juin",
    "juillet",
    "août",
    "septembre",
    "octobre",
    "novembre",
    "décembre",
];

pub fn describe_date(date: NaiveDate) -> String {
    format!(
        "{} {} {}",
        weekday_name(date),
        date.day(),
        MONTHS[date.month0() as usize]
    )
}

fn clean(word: &str) -> String {
    fold(word)
        .trim_matches(|c: char| ",.;:!?«»\"".contains(c))
        .to_owned()
}

const ADD_VERBS: [&str; 10] = [
    "ajoute",
    "ajouter",
    "note",
    "noter",
    "cree",
    "creer",
    "inscris",
    "prevois",
    "consigne",
    "rappelle-moi",
];
const COMPLETE_VERBS: [&str; 7] = [
    "termine", "termines", "fini", "finis", "acheve", "accompli", "cloture",
];
const FILLERS: [&str; 12] = [
    "de", "d'", "que", "qu'", "une", "la", "tache", "le", "l'", "mon", "ma", "les",
];
const REMEMBER_VERBS: [&str; 5] = [
    "retiens",
    "souviens-toi",
    "memorise",
    "n'oublie",
    "souviens",
];

const BRIEFING_PHRASES: [&str; 8] = [
    "a jour",
    "que dois",
    "quoi faire",
    "conseil",
    "priorite",
    "bonjour",
    "salut",
    "quoi de neuf",
];

fn weekday_index(word: &str) -> Option<usize> {
    WEEKDAYS.iter().position(|day| *day == word)
}

fn next_weekday(today: NaiveDate, index: usize) -> NaiveDate {
    let today_index = today.weekday().num_days_from_monday() as i64;
    let delta = (index as i64 - today_index - 1).rem_euclid(7) + 1;
    today + Duration::days(delta)
}

/// Cherche une date dans les mots et renvoie la date avec l'intervalle de mots à retirer.
fn find_date(words: &[String], today: NaiveDate) -> Option<(NaiveDate, usize, usize)> {
    for (i, word) in words.iter().enumerate() {
        let single = match word.as_str() {
            "aujourd'hui" => Some(today),
            "demain" => Some(today + Duration::days(1)),
            "apres-demain" => Some(today + Duration::days(2)),
            other => weekday_index(other).map(|day| next_weekday(today, day)),
        };
        if let Some(date) = single {
            let mut start = i;
            while start > 0
                && ["pour", "avant", "d'ici", "le", "ce", "pour le"]
                    .contains(&words[start - 1].as_str())
            {
                start -= 1;
            }
            let mut end = i + 1;
            if words.get(end).is_some_and(|w| w == "prochain") {
                end += 1;
            }
            return Some((date, start, end));
        }
        if word == "dans"
            && let (Some(count), Some(unit)) = (
                words.get(i + 1).and_then(|w| w.parse::<i64>().ok()),
                words.get(i + 2),
            )
        {
            let days = match unit.trim_end_matches('s') {
                "jour" => count,
                "semaine" => count * 7,
                _ => continue,
            };
            return Some((today + Duration::days(days), i, i + 3));
        }
        if let Some((day, month)) = word.split_once('/')
            && let (Ok(day), Ok(month)) = (day.parse::<u32>(), month.parse::<u32>())
        {
            let mut date = NaiveDate::from_ymd_opt(today.year(), month, day)?;
            if date < today {
                date = NaiveDate::from_ymd_opt(today.year() + 1, month, day)?;
            }
            let mut start = i;
            if start > 0 && ["pour", "avant", "le"].contains(&words[start - 1].as_str()) {
                start -= 1;
            }
            return Some((date, start, i + 1));
        }
    }
    None
}

fn strip_fillers(words: &mut Vec<String>, originals: &mut Vec<String>) {
    while words.first().is_some_and(|w| FILLERS.contains(&w.as_str())) {
        words.remove(0);
        originals.remove(0);
    }
}

pub fn parse(text: &str, today: NaiveDate) -> Command {
    let mut originals: Vec<String> = text.split_whitespace().map(str::to_owned).collect();
    let mut words: Vec<String> = originals.iter().map(|w| clean(w)).collect();
    if words.is_empty() {
        return Command::Unknown;
    }
    // « rappelle moi » s'écrit parfois sans trait d'union.
    if words.len() > 1 && words[0] == "rappelle" && words[1] == "moi" {
        words.splice(0..2, ["rappelle-moi".to_owned()]);
        originals.splice(0..2, ["rappelle-moi".to_owned()]);
    }
    if words.len() > 1
        && words[0] == "j'ai"
        && matches!(words[1].as_str(), "termine" | "fini" | "acheve" | "fait")
    {
        words.drain(..2);
        originals.drain(..2);
        strip_fillers(&mut words, &mut originals);
        return complete(originals);
    }

    let folded = words.join(" ");
    if folded.contains("rappel") && folded.contains("nuit") {
        let off = [
            "desactive",
            "coupe",
            "arrete",
            "stop",
            "pas de",
            "plus de",
            "sans",
        ];
        let on = ["active", "autorise", "reactive", "remets", "permets"];
        if off.iter().any(|w| folded.contains(w)) && !folded.contains("reactive") {
            return Command::NightReminders { enabled: false };
        }
        if on.iter().any(|w| folded.contains(w)) {
            return Command::NightReminders { enabled: true };
        }
    }
    if [
        "qu'as-tu retenu",
        "que sais-tu",
        "mes souvenirs",
        "te souviens-tu",
        "de quoi te souviens",
    ]
    .iter()
    .any(|p| folded.contains(p))
    {
        return Command::ListMemories;
    }

    let first = words[0].as_str();
    if REMEMBER_VERBS.contains(&first) {
        words.remove(0);
        originals.remove(0);
        while words
            .first()
            .is_some_and(|w| ["pas", "toi", "que", "qu'"].contains(&w.as_str()))
        {
            words.remove(0);
            originals.remove(0);
        }
        let text = originals.join(" ");
        let text = text.trim_matches(|c: char| ".!?«» ".contains(c)).to_owned();
        return if text.is_empty() {
            Command::Unknown
        } else {
            Command::Remember { text }
        };
    }
    if COMPLETE_VERBS.contains(&first) {
        words.remove(0);
        originals.remove(0);
        strip_fillers(&mut words, &mut originals);
        return complete(originals);
    }
    if ADD_VERBS.contains(&first) {
        words.remove(0);
        originals.remove(0);
        strip_fillers(&mut words, &mut originals);
        return add_task(words, originals, today);
    }

    if BRIEFING_PHRASES
        .iter()
        .any(|phrase| folded.contains(phrase))
    {
        return Command::Briefing;
    }
    Command::Unknown
}

fn complete(originals: Vec<String>) -> Command {
    let title = originals.join(" ");
    let title = title
        .trim_matches(|c: char| ".!?«» ".contains(c))
        .to_owned();
    if title.is_empty() {
        Command::Unknown
    } else {
        Command::CompleteTask { title }
    }
}

fn add_task(mut words: Vec<String>, mut originals: Vec<String>, today: NaiveDate) -> Command {
    let due = find_date(&words, today).map(|(date, start, end)| {
        words.drain(start..end);
        originals.drain(start..end);
        date
    });

    let mut priority = None;
    let mut i = 0;
    while i < words.len() {
        let level = match words[i].as_str() {
            "urgent" | "urgente" | "urgemment" => Some(3),
            "important" | "importante" => Some(2),
            _ => None,
        };
        if let Some(level) = level {
            priority = Some(priority.map_or(level, |p: i16| p.max(level)));
            words.remove(i);
            originals.remove(i);
        } else {
            i += 1;
        }
    }

    let mut project = None;
    if let Some(position) = words.iter().position(|w| w == "projet") {
        let name = originals[position + 1..].join(" ");
        let name = name.trim_matches(|c: char| ".!?«» ".contains(c)).to_owned();
        if !name.is_empty() {
            project = Some(name);
            let mut start = position;
            while start > 0
                && ["dans", "pour", "du", "le", "au", "sur"].contains(&words[start - 1].as_str())
            {
                start -= 1;
            }
            words.truncate(start);
            originals.truncate(start);
        }
    }

    // Retire les mots de liaison laissés en fin de phrase par les retraits précédents.
    while words
        .last()
        .is_some_and(|w| ["pour", "avant", "de", "a", "et"].contains(&w.as_str()))
    {
        words.pop();
        originals.pop();
    }
    let title = originals.join(" ");
    let title = title
        .trim_matches(|c: char| ".!?«»:, ".contains(c))
        .to_owned();
    if title.is_empty() {
        Command::Unknown
    } else {
        Command::AddTask {
            title,
            due,
            priority,
            project,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // Dimanche 13 décembre 2026.
    fn today() -> NaiveDate {
        NaiveDate::from_ymd_opt(2026, 12, 13).unwrap()
    }

    fn day(d: u32) -> Option<NaiveDate> {
        NaiveDate::from_ymd_opt(2026, 12, d)
    }

    #[test]
    fn adds_a_task_with_weekday_priority_and_project() {
        assert_eq!(
            parse(
                "Ajoute une tâche : écrire l'article pour vendredi, urgent dans le projet Blog",
                today()
            ),
            Command::AddTask {
                title: "écrire l'article".into(),
                due: day(18),
                priority: Some(3),
                project: Some("Blog".into()),
            }
        );
    }

    #[test]
    fn understands_relative_dates() {
        let due = |text| match parse(text, today()) {
            Command::AddTask { due, .. } => due,
            other => panic!("{other:?}"),
        };
        assert_eq!(due("note appeler Paul demain"), day(14));
        assert_eq!(due("rappelle-moi de payer le loyer dans 3 jours"), day(16));
        assert_eq!(due("rappelle moi de payer après-demain"), day(15));
        assert_eq!(due("ajoute réviser pour le 20/12"), day(20));
        assert_eq!(due("ajoute réviser dimanche"), day(20));
        assert_eq!(due("ajoute réviser"), None);
    }

    #[test]
    fn completes_a_task() {
        for text in [
            "j'ai terminé l'article",
            "Termine l'article !",
            "j'ai fini l'article",
        ] {
            assert_eq!(
                parse(text, today()),
                Command::CompleteTask {
                    title: "l'article".into()
                }
            );
        }
    }

    #[test]
    fn remembers_lists_and_toggles_night() {
        assert_eq!(
            parse("Souviens-toi que je travaille mieux le matin", today()),
            Command::Remember {
                text: "je travaille mieux le matin".into()
            }
        );
        assert_eq!(
            parse("n'oublie pas que Paul est en vacances", today()),
            Command::Remember {
                text: "Paul est en vacances".into()
            }
        );
        assert_eq!(
            parse("Que sais-tu de moi ?", today()),
            Command::ListMemories
        );
        assert_eq!(
            parse("désactive les rappels de nuit", today()),
            Command::NightReminders { enabled: false }
        );
        assert_eq!(
            parse("active les rappels de nuit", today()),
            Command::NightReminders { enabled: true }
        );
    }

    #[test]
    fn asks_for_the_briefing_or_gives_up_politely() {
        assert_eq!(parse("Suis-je à jour ?", today()), Command::Briefing);
        assert_eq!(parse("que dois-je faire", today()), Command::Briefing);
        assert_eq!(parse("blabla", today()), Command::Unknown);
        assert_eq!(parse("ajoute", today()), Command::Unknown);
    }
}
