# Intendant

API locale du majordome personnel.

## Démarrage

Installez Rust, puis lancez le serveur avec `cargo run`. Sans clé, il démarre en
mode `local` : les priorités et les conseils sont calculés sur votre machine.

Une clé API Gemini ([Google AI Studio](https://aistudio.google.com/apikey)) est
**facultative**. Si la variable d'environnement `GEMINI_API_KEY` est définie, le
mode devient `gemini` ; si elle est définie mais vide, le serveur refuse de
démarrer. Ne placez pas la clé dans le code ni dans un fichier versionné.
Le mode actif est visible sur `/api/assistant`.

Dans Bash, pour saisir la clé sans l'afficher :

```bash
read -rs -p 'Clé API Gemini : ' GEMINI_API_KEY
echo
export GEMINI_API_KEY
cargo run
unset GEMINI_API_KEY
```

Dans Fish :

```fish
read --silent --prompt-str 'Clé API Gemini : ' gemini_key
set -gx GEMINI_API_KEY $gemini_key
set -e gemini_key
cargo run
set -e GEMINI_API_KEY
```

Le serveur écoute uniquement sur `127.0.0.1:1914`. Pour vérifier qu'il
fonctionne, dans un autre terminal :

```bash
curl http://127.0.0.1:1914/api/health
```

Le serveur ne valide pas la clé auprès de Gemini et n'appelle pas encore son
API. Il exige `DATABASE_URL` (variable d'environnement ou fichier `.env`,
ignoré par Git) et la migration appliquée. Sans mot de passe dans l'URL,
PostgreSQL utilise `PGPASSWORD` (voir plus bas).

Routes disponibles :

- `GET/POST /api/projects` : lister ou créer un projet (`name`, `description`, `due_at`, `is_private`) ;
- `GET/POST /api/tasks` : lister ou créer une tâche (`title`, `project_id`, `priority` 0-3, `due_at`, `is_private`) ;
- `PATCH /api/tasks/{id}` : modifier `title`, `status` (`todo`, `in_progress`, `done`, `cancelled`) ou `priority` ;
- `GET /api/briefing` : conseil du jour, calculé localement à partir des priorités.

## Base de données

Les migrations Diesel créent les tables `projects`, `tasks`, `conversations`,
`messages`, `memories`, `reminders` et `notification_settings`. Les tâches
peuvent exister sans projet. Les rappels concernent un projet ou une tâche.
Les rappels nocturnes sont activés par défaut et l'intervalle minimal entre
notifications est initialisé à 60 minutes ; ces réglages pourront être modifiés.

Le marqueur `is_private` prépare le mode privé : il ne chiffre pas les données
et n'empêche pas à lui seul un envoi à Gemini. L'API devra exclure les projets
privés et leurs données associées avant tout appel à un service externe.
Les dates `updated_at` sont mises à jour par l'API lors des modifications.
La suppression d'un projet est bloquée tant que des tâches ou souvenirs y sont
liés ; supprimer une tâche ou un projet supprime ses rappels associés.

Installez le CLI Diesel avec le support PostgreSQL uniquement :

```bash
cargo install diesel_cli --no-default-features --features postgres --locked
```

La base PostgreSQL `intendant` et son utilisateur doivent déjà exister. Pour
éviter de mettre leur mot de passe dans l'historique du shell, voici un exemple
pour Fish :

```fish
read --silent --prompt-str 'Mot de passe PostgreSQL : ' pg_password
set -lx PGPASSWORD $pg_password
set -e pg_password
env DATABASE_URL=postgresql://intendant@127.0.0.1:5432/intendant diesel migration run
set -e PGPASSWORD
```

Exécutez ces commandes depuis le dossier du projet. Pour annuler la dernière
migration, utilisez `diesel migration revert` avec la même configuration.
Attention : cette opération supprime les tables et leurs données.
