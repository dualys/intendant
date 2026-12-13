//! Mémoire associative locale, propulsée par Kōgnitara (KLM).
//! Tout reste sur la machine : aucun appel réseau.

use klm::{FamilyMember, FamilyRole, Kognitara, MemberId};
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};

const MEMBER: &str = "maitre";

#[derive(Debug, PartialEq, Eq, Clone, Copy)]
pub enum Kind {
    Project,
    Task,
    Memory,
}

impl Kind {
    fn prefix(self) -> &'static str {
        match self {
            Kind::Project => "projet",
            Kind::Task => "tache",
            Kind::Memory => "souvenir",
        }
    }
}

#[derive(Serialize, Deserialize)]
struct Saved {
    klm: Kognitara,
    known: BTreeSet<String>,
}

pub struct Mind {
    klm: Kognitara,
    known: BTreeSet<String>,
    member: MemberId,
    path: Option<PathBuf>,
}

impl Mind {
    pub fn new(path: Option<PathBuf>) -> Self {
        let saved = path
            .as_deref()
            .and_then(|p| std::fs::read(p).ok())
            .and_then(|bytes| serde_json::from_slice::<Saved>(&bytes).ok());
        let (mut klm, known) = match saved {
            Some(s) => (s.klm, s.known),
            None => (Kognitara::new("Intendant"), BTreeSet::new()),
        };
        let member = MemberId::from(MEMBER);
        if !klm.sanctuary.is_family(&member) {
            klm.sanctuary
                .register_member(FamilyMember::new(MEMBER, "Messire", FamilyRole::Parent));
        }
        Self {
            klm,
            known,
            member,
            path,
        }
    }

    pub fn default_path() -> Option<PathBuf> {
        let base = std::env::var_os("XDG_DATA_HOME")
            .map(PathBuf::from)
            .or_else(|| std::env::var_os("HOME").map(|h| Path::new(&h).join(".local/share")))?;
        Some(base.join("intendant/kognitara.json"))
    }

    /// Enseigne un élément une seule fois (un même élément n'est jamais re-enseigné).
    pub fn teach(&mut self, kind: Kind, id: i64, label: &str, description: &str) {
        let concept = format!("{}-{id}", kind.prefix());
        if !self.known.insert(concept.clone()) {
            return;
        }
        let tags: Vec<String> = words(&format!("{label} {description}"));
        let tags: Vec<&str> = tags.iter().map(String::as_str).collect();
        let _ = self
            .klm
            .teach_concept(&self.member, &concept, label, description, &tags);
    }

    /// Renvoie les éléments que la phrase évoque, sans doublon.
    pub fn recall(&mut self, utterance: &str) -> Vec<(Kind, i64)> {
        let (_, activated) = self.klm.converse(&self.member, utterance);
        let mut found = Vec::new();
        for concept in activated {
            if let Some(item) = parse_id(&concept.0)
                && !found.contains(&item)
            {
                found.push(item);
            }
        }
        found
    }

    pub fn save(&self) {
        let Some(path) = &self.path else { return };
        if let Some(dir) = path.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        let saved = serde_json::json!({ "klm": self.klm, "known": self.known });
        if let Ok(json) = serde_json::to_vec(&saved) {
            let _ = std::fs::write(path, json);
        }
    }
}

static MIND: OnceLock<Mutex<Mind>> = OnceLock::new();

/// La mémoire unique du processus ; le chemin vient de `INTENDANT_MIND_FILE` ou du dossier de données.
pub fn global() -> &'static Mutex<Mind> {
    MIND.get_or_init(|| {
        let path = std::env::var_os("INTENDANT_MIND_FILE")
            .map(PathBuf::from)
            .or_else(Mind::default_path);
        Mutex::new(Mind::new(path))
    })
}

fn parse_id(concept: &str) -> Option<(Kind, i64)> {
    let (prefix, n) = concept.rsplit_once('-')?;
    let kind = match prefix {
        "projet" => Kind::Project,
        "tache" => Kind::Task,
        "souvenir" => Kind::Memory,
        _ => return None,
    };
    Some((kind, n.parse().ok()?))
}

fn words(text: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for w in text
        .to_lowercase()
        .split(|c: char| !c.is_alphanumeric())
        .filter(|w| w.chars().count() > 3)
    {
        if !out.iter().any(|o| o == w) {
            out.push(w.to_string());
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recalls_taught_items() {
        let mut mind = Mind::new(None);
        mind.teach(Kind::Task, 7, "Réviser le contrat du notaire", "");
        mind.teach(Kind::Task, 8, "Acheter du pain", "boulangerie");
        let found = mind.recall("où en est le contrat du notaire ?");
        println!("{found:?}");
        assert!(found.contains(&(Kind::Task, 7)));
    }
}
