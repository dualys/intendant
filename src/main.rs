use std::{env, io};

use axum::{Json, Router, routing::get};
use serde_json::{Value, json};
use tokio::net::TcpListener;

mod advice;
mod api;
mod command;
mod mind;
mod priority;
mod reminders;
mod schema;

const DEFAULT_PORT: u16 = 1914;

fn app(pool: api::DbPool) -> Router {
    Router::new()
        .route("/api/health", get(|| async { "Intendant est prêt." }))
        .route(
            "/api/assistant",
            get(|| async { Json::<Value>(json!({ "mode": "klm" })) }),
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
    api::spawn_quarter_rollover(pool.clone());
    reminders::spawn(pool.clone());
    // Seul le port est configurable : le serveur reste local.
    let port = match env::var("INTENDANT_PORT") {
        Ok(value) => value
            .parse::<u16>()
            .map_err(|_| io::Error::other("INTENDANT_PORT doit être un numéro de port valide."))?,
        Err(_) => DEFAULT_PORT,
    };
    let address = format!("127.0.0.1:{port}");
    let listener = TcpListener::bind(&address).await?;
    println!("Intendant écoute sur http://{address} (mémoire : Kōgnitara)");
    axum::serve(listener, app(pool)).await?;
    Ok(())
}
