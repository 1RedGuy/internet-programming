CREATE TABLE IF NOT EXISTS users (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    username TEXT NOT NULL UNIQUE,
    email TEXT NOT NULL UNIQUE,
    password TEXT NOT NULL,
    is_admin INTEGER NOT NULL DEFAULT 0,
    is_active INTEGER NOT NULL DEFAULT 1,
    first_name TEXT NOT NULL DEFAULT '',
    last_name TEXT NOT NULL DEFAULT '',
    date_joined TEXT NOT NULL DEFAULT CURRENT_TIMESTAMP,
    last_login TEXT
);
CREATE TABLE IF NOT EXISTS profiles (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    user_id INTEGER NOT NULL UNIQUE REFERENCES users ON DELETE CASCADE,
    nickname TEXT NOT NULL UNIQUE CHECK (length(nickname) BETWEEN 1 AND 30),
    avatar_key TEXT NOT NULL DEFAULT 'knight-1'
        CHECK (avatar_key IN ('knight-1', 'knight-2', 'knight-3', 'knight-4'))
);
CREATE TABLE IF NOT EXISTS sessions (
    token TEXT PRIMARY KEY,
    user_id INTEGER NOT NULL REFERENCES users ON DELETE CASCADE,
    expires_at INTEGER NOT NULL
);
CREATE TABLE IF NOT EXISTS games (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    created_at TEXT NOT NULL DEFAULT CURRENT_TIMESTAMP,
    status TEXT NOT NULL DEFAULT 'waiting' CHECK (status IN ('waiting', 'active', 'completed'))
);
CREATE TABLE IF NOT EXISTS players (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    user_id INTEGER NOT NULL REFERENCES users ON DELETE CASCADE,
    game_id INTEGER NOT NULL REFERENCES games ON DELETE CASCADE,
    score INTEGER NOT NULL DEFAULT 0 CHECK (score >= 0),
    color TEXT NOT NULL CHECK (color IN ('red', 'green', 'blue')),
    UNIQUE (game_id, user_id),
    UNIQUE (game_id, color)
);
CREATE TABLE IF NOT EXISTS rounds (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    game_id INTEGER NOT NULL REFERENCES games ON DELETE CASCADE,
    number INTEGER NOT NULL CHECK (number >= 0),
    type TEXT NOT NULL CHECK (type IN ('city_capture', 'battle', 'capital_attack', 'bonus')),
    status TEXT NOT NULL DEFAULT 'pending' CHECK (status IN ('pending', 'active', 'completed')),
    winner_id INTEGER REFERENCES players ON DELETE SET NULL,
    created_at TEXT NOT NULL DEFAULT CURRENT_TIMESTAMP,
    completed_at TEXT,
    UNIQUE (game_id, number)
);
CREATE UNIQUE INDEX IF NOT EXISTS one_active_round ON rounds (game_id) WHERE status = 'active';
CREATE TABLE IF NOT EXISTS territories (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    game_id INTEGER NOT NULL REFERENCES games ON DELETE CASCADE,
    name TEXT NOT NULL,
    slug TEXT NOT NULL,
    owner_id INTEGER REFERENCES players ON DELETE SET NULL,
    score INTEGER NOT NULL DEFAULT 0 CHECK (score >= 0),
    UNIQUE (game_id, name),
    UNIQUE (game_id, slug)
);
CREATE TABLE IF NOT EXISTS neighbors (
    territory_id INTEGER NOT NULL REFERENCES territories ON DELETE CASCADE,
    neighbor_id INTEGER NOT NULL REFERENCES territories ON DELETE CASCADE,
    PRIMARY KEY (territory_id, neighbor_id),
    CHECK (territory_id <> neighbor_id)
);
CREATE TABLE IF NOT EXISTS capitals (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    territory_id INTEGER NOT NULL UNIQUE REFERENCES territories ON DELETE CASCADE,
    player_id INTEGER NOT NULL UNIQUE REFERENCES players ON DELETE CASCADE,
    health INTEGER NOT NULL DEFAULT 3 CHECK (health BETWEEN 0 AND 3)
);
CREATE TABLE IF NOT EXISTS categories (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    name TEXT NOT NULL UNIQUE CHECK (length(name) BETWEEN 1 AND 100)
);
CREATE TABLE IF NOT EXISTS choice_questions (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    category_id INTEGER NOT NULL REFERENCES categories ON DELETE RESTRICT,
    text TEXT NOT NULL CHECK (length(text) > 0)
);
CREATE TABLE IF NOT EXISTS answer_options (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    question_id INTEGER NOT NULL REFERENCES choice_questions ON DELETE CASCADE,
    text TEXT NOT NULL CHECK (length(text) BETWEEN 1 AND 255),
    is_correct INTEGER NOT NULL DEFAULT 0 CHECK (is_correct IN (0, 1))
);
CREATE UNIQUE INDEX IF NOT EXISTS one_correct_option ON answer_options(question_id) WHERE is_correct = 1;
CREATE TABLE IF NOT EXISTS numeric_questions (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    category_id INTEGER NOT NULL REFERENCES categories ON DELETE RESTRICT,
    text TEXT NOT NULL CHECK (length(text) > 0),
    correct_answer INTEGER NOT NULL CHECK (correct_answer BETWEEN -2147483648 AND 2147483647)
);
