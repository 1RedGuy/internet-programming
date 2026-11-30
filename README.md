# Quiz Conquest

A Rust trivia game foundation with a server-rendered account UI, JSON authentication API, SQLite storage, and browser administration. The source project implements account management and game setup. Its gameplay features are available through the admin, including map initialization and manually starting and completing rounds.

## Run locally

Install a Rust toolchain and a C compiler for bundled SQLite. This project was tested with Rust 1.96. From the repository root:

```sh
cargo run --locked
```

Open [Quiz Conquest](http://127.0.0.1:8000). The server creates `quiz-conquest.sqlite3` on first run. Use the global `--db PATH` option to choose another file. To change the listening address, run `cargo run --locked -- serve --bind 127.0.0.1:8080`. Set `serve --secure-cookies` when serving through HTTPS.

Load the Bulgarian question bank into an empty database and create an administrator:

```sh
cargo run --locked -- seed-questions
cargo run --locked -- create-admin --username admin --email admin@example.com --nickname Admin
```

The password prompt hides input on interactive terminals. The seed command loads 6 categories, 12 choice questions with 4 answers each, and 12 numeric questions. The fixture and territory definitions are in `data/`.

## Administration

Sign in with an administrator account and follow **Admin** to manage users, profiles, games, players, rounds, territories, capitals, and questions.

1. Add a game in **Games**. It starts in `waiting` with no territories.
2. In **Players**, assign three existing users to the game using its ID. Each player needs a different color.
3. Open the game and choose **Initialize game**, or select one or more games in **Games** and choose **Initialize selected games**.

Initialization checks the map, creates all 12 territories and their connections, then assigns three mutually nonadjacent capitals at health 3. The nine other territories are unowned. Territory scores start at zero. The game becomes active in the same transaction. Players can join or leave only while the game is waiting.

An active game can have rounds of type `city_capture`, `battle`, `capital_attack`, or `bonus`. Start a pending round, then complete it by entering the winning player ID from the same game. The current round must be completed before you can add the next one. In the map admin, territory scores and capital health are editable.

## JSON authentication API

| Method | Endpoint | Access |
|---|---|---|
| GET | `/api/auth/csrf/` | Public |
| POST | `/api/auth/register/` | Public |
| POST | `/api/auth/login/` | Public |
| POST | `/api/auth/logout/` | Logged in |
| GET | `/api/auth/me/` | Logged in |
| PATCH | `/api/auth/me/` | Logged in |

Registration takes `username`, `email`, `nickname`, `password`, and `password_confirm`. Login takes `username` and `password`. Both issue a session cookie. Send the `csrftoken` cookie value as `X-CSRFToken` on signed-in writes. Login and logout rotate that token. A profile patch can include `nickname` and `avatar_key` (`knight-1` through `knight-4`). API validation failures use the `{"errors": {...}}` response envelope.

## Import from Django

Before seeding questions or creating users, import an existing copy of the old project's SQLite file:

```sh
cargo run --locked -- --db quiz-conquest.sqlite3 import-django /path/to/django/db.sqlite3
```

The importer reads the SQLite file without modifying it and retains project record IDs, accounts and profiles, game state, and questions. Django superusers marked as staff become administrators. Imported users sign in again. The Rust admin uses a single administrator role. Django groups and per-model permissions are omitted from the import. Passwords using the original project's default Django hasher are upgraded to Argon2id on successful login.

## Verify

```sh
cargo fmt --check
cargo clippy --locked --all-targets -- -D warnings
cargo test --locked
```

The bundled common-password list comes from Django 5.2.19. Its license is in `data/DJANGO-LICENSE`.
