use std::{env, io};

use axum::{Json, Router, routing::get};
use serde_json::{Value, json};
use tokio::net::TcpListener;

mod advice;
mod api;
mod priority;
mod schema;

const ADDRESS: &str = "127.0.0.1:1914";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum AssistantMode {
    /// Organisation et conseils calculés localement, sans service externe.
    Local,
    /// Une clé Gemini est fournie ; elle sera lue lors des futurs appels à Gemini.
    Gemini,
}

impl AssistantMode {
    fn as_str(self) -> &'static str {
        match self {
            Self::Local => "local",
            Self::Gemini => "gemini",
        }
    }
}

fn assistant_mode(key: Result<String, env::VarError>) -> Result<AssistantMode, &'static str> {
    match key {
        Err(env::VarError::NotPresent) => Ok(AssistantMode::Local),
        Ok(key) if !key.trim().is_empty() => Ok(AssistantMode::Gemini),
        Ok(_) => Err("GEMINI_API_KEY est définie mais vide : supprimez-la ou renseignez la clé."),
        Err(env::VarError::NotUnicode(_)) => Err("GEMINI_API_KEY doit être en UTF-8."),
    }
}

fn app(mode: AssistantMode, pool: api::DbPool) -> Router {
    Router::new()
        .route("/api/health", get(|| async { "Intendant est prêt." }))
        .route(
            "/api/assistant",
            get(move || async move { Json::<Value>(json!({ "mode": mode.as_str() })) }),
        )
        .merge(api::routes().with_state(pool))
}

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    // Le fichier .env est facultatif ; l'environnement a priorité.
    let _ = dotenvy::dotenv();
    let database_url = env::var("DATABASE_URL")
        .map_err(|_| io::Error::other("DATABASE_URL doit être définie (voir le README)."))?;
    let pool = api::pool(&database_url)?;
    let mode = assistant_mode(env::var("GEMINI_API_KEY")).map_err(io::Error::other)?;
    let listener = TcpListener::bind(ADDRESS).await?;
    println!(
        "Intendant écoute sur http://{ADDRESS} (assistant : {})",
        mode.as_str()
    );
    axum::serve(listener, app(mode, pool)).await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn gemini_key_is_optional_but_must_not_be_blank() {
        assert_eq!(
            assistant_mode(Err(env::VarError::NotPresent)),
            Ok(AssistantMode::Local)
        );
        assert_eq!(
            assistant_mode(Ok("example-key".to_owned())),
            Ok(AssistantMode::Gemini)
        );
        assert!(assistant_mode(Ok(String::new())).is_err());
        assert!(assistant_mode(Ok(" \t".to_owned())).is_err());
    }
}
