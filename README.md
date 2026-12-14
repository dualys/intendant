# Intendant

API locale du majordome personnel.

## Démarrage

Installez Rust, puis lancez le serveur avec `cargo run`. Tout est calculé sur
votre machine : priorités, conseils et mémoire associative.

La mémoire repose sur [Kōgnitara](../klm) (dépôt voisin `klm`, aucun appel
réseau). Projets, ouvrages et souvenirs lui sont enseignés ; quand une phrase
n'est pas une commande connue, le majordome répond « Cela me rappelle… » avec
les éléments évoqués. L'état est conservé dans
`~/.local/share/intendant/kognitara.json` (ou `$XDG_DATA_HOME/intendant/`,
ou `INTENDANT_MIND_FILE`). Le mode actif, `klm`, est visible sur `/api/assistant`.

Le serveur écoute uniquement sur `127.0.0.1:1914`. Pour vérifier qu'il
fonctionne, dans un autre terminal :

```bash
curl http://127.0.0.1:1914/api/health
```

Le serveur exige `DATABASE_URL` (variable d'environnement ou fichier `.env`,
ignoré par Git) et la migration appliquée. Sans mot de passe dans l'URL,
PostgreSQL utilise `PGPASSWORD` (voir plus bas).

Routes disponibles :

- `GET/POST /api/projects` : lister ou créer un projet (`name`, `description`, `due_at`, `is_private`) ;
- `PATCH /api/projects/{id}` : modifier ou effacer la `description` d'un projet ;
- `GET /api/project-goals` : objectifs des quatre trimestres de l'année civile courante et période actuelle ;
- `GET /api/projects/{id}/quarter-goals` : historique des objectifs d'un projet ;
- `PUT /api/projects/{id}/quarter-goal` : enregistrer les objectifs (`year`, `quarter`, `content`) d'un trimestre de l'année courante ;
- `GET/POST /api/tasks` : lister ou créer une tâche (`title`, `project_id`, `priority` 0-3, `due_at`, `is_private`) ;
- `PATCH /api/tasks/{id}` : modifier `title`, `status` (`todo`, `in_progress`, `done`, `cancelled`), `priority`, `project_id` ou `due_at` ;
- `DELETE /api/tasks/{id}` : supprimer une tâche et ses rappels associés ;
- `GET /api/briefing` : conseil du jour, calculé localement à partir des priorités ;
- `POST /api/assistant/message` (`{"message": "..."}`) : comprend le français courant, sans IA externe.
  Exemples : « ajoute écrire l'article pour vendredi, urgent dans le projet Blog »,
  « rappelle-moi de payer le loyer dans 3 jours », « j'ai terminé l'article »,
  « suis-je à jour ? ». Dates reconnues : aujourd'hui, demain, après-demain, un jour de
  la semaine, « dans N jours/semaines », `jj/mm`.

- `GET /api/memories` : souvenirs enregistrés (« souviens-toi que… », « que sais-tu de moi ? ») ;
- `GET/PATCH /api/settings` : rappels de nuit (`night_notifications_enabled`) et délai minimal
  entre deux rappels (`min_interval_minutes`). On peut aussi dire « désactive les rappels de nuit ».

Les échanges du dialogue sont conservés dans les tables `conversations` et `messages`.
Une nouvelle tâche doit avoir une échéance dans le trimestre civil courant ou un
trimestre suivant de l'année civile, selon le fuseau local du serveur. Cette
règle s'applique aussi à l'assistant. Les anciennes tâches sans échéance restent
inchangées. Au début d'un trimestre, les tâches datées non terminées sont
reportées au trimestre courant, à la même position en jours dans le trimestre,
limitée au dernier jour s'il est plus court. Le report est exécuté au démarrage
et chaque minute, même si les notifications sont désactivées. Les objectifs
précédents restent enregistrés.

## Rappels

Toutes les minutes, le serveur choisit s'il doit rappeler une tâche (en retard, échéance proche,
délaissée ou très importante) et envoie une notification bureau avec `notify-send`
(paquet `libnotify`). Les rappels respectent le délai minimal, un délai plus long pour une même
tâche (au moins 3 h) et le silence de 22 h à 7 h si les rappels de nuit sont désactivés. Une
tâche privée n'affiche pas son titre. `INTENDANT_NO_REMINDERS=1` coupe cette boucle.

Le port se change avec `INTENDANT_PORT` (le serveur reste local).

## Base de données

Les migrations Diesel créent les tables `projects`, `tasks`, `conversations`,
`messages`, `memories`, `reminders`, `notification_settings` et
`quarterly_goals`. Les tâches
peuvent exister sans projet. Les rappels concernent un projet ou une tâche.
Les rappels nocturnes sont activés par défaut et l'intervalle minimal entre
notifications est initialisé à 60 minutes ; ces réglages pourront être modifiés.

Le marqueur `is_private` prépare le mode privé : il ne chiffre pas les données
et ne sert qu'à masquer le titre dans les notifications. Rien ne quitte la
machine.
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
