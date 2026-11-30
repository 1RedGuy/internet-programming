use anyhow::{Context as _, Result, ensure};
use axum::{
    http::StatusCode,
    response::{Html, IntoResponse, Redirect, Response},
};
use maud::{Markup, html};
use rusqlite::{Connection, OptionalExtension, params, types::ValueRef};

use crate::{
    accounts::{self, Fields},
    games, pages, questions,
    web::Context,
};

const ROUND_TYPES: &[&str] = &["city_capture", "battle", "capital_attack", "bonus"];
const COLORS: &[&str] = &["red", "green", "blue"];
const BOOLEAN: &[&str] = &["0", "1"];

#[derive(Clone, Copy)]
enum Input {
    Text,
    Area,
    Number,
    Select(&'static [&'static str]),
    Readonly,
}

use Input::*;

struct Field {
    key: &'static str,
    label: &'static str,
    input: Input,
}

const fn field(key: &'static str, label: &'static str, input: Input) -> Field {
    Field { key, label, input }
}

struct Section {
    slug: &'static str,
    title: &'static str,
    table: &'static str,
    query: &'static str,
    fields: &'static [Field],
    filters: &'static [&'static str],
    create: bool,
    delete: bool,
}

const SECTIONS: &[Section] = &[
    Section {
        slug: "games", title: "Games", table: "games", create: true, delete: true,
        query: "SELECT g.id, g.status, g.created_at, (SELECT count(*) FROM players WHERE game_id=g.id) AS player_count FROM games g",
        fields: &[field("status", "Status", Readonly), field("created_at", "Created", Readonly),
            field("player_count", "Players", Readonly)],
        filters: &["status"],
    },
    Section {
        slug: "players", title: "Players", table: "players", create: true, delete: true,
        query: "SELECT p.id, p.game_id, p.user_id, p.color, p.score, u.username FROM players p JOIN users u ON u.id=p.user_id",
        fields: &[field("game_id", "Game ID", Number), field("user_id", "User ID", Number),
            field("color", "Color", Select(COLORS)), field("score", "Score", Number),
            field("username", "Username", Readonly)],
        filters: &["game_id", "color"],
    },
    Section {
        slug: "rounds", title: "Rounds", table: "rounds", create: true, delete: true,
        query: "SELECT id, game_id, type, number, status, winner_id, created_at, completed_at FROM rounds",
        fields: &[field("game_id", "Game ID", Number), field("type", "Type", Select(ROUND_TYPES)),
            field("number", "Number", Readonly), field("status", "Status", Readonly),
            field("winner_id", "Winner ID", Readonly), field("created_at", "Created", Readonly),
            field("completed_at", "Completed", Readonly)],
        filters: &["game_id", "type", "status"],
    },
    Section {
        slug: "territories", title: "Territories", table: "territories", create: false, delete: false,
        query: "SELECT t.id, t.game_id, t.name, t.slug, t.owner_id, t.score,
            (SELECT group_concat(n.name, ', ') FROM neighbors e JOIN territories n ON n.id=e.neighbor_id
                WHERE e.territory_id=t.id) AS neighbors FROM territories t",
        fields: &[field("game_id", "Game ID", Readonly), field("name", "Name", Readonly),
            field("slug", "Slug", Readonly), field("owner_id", "Owner ID", Readonly),
            field("score", "Score", Number), field("neighbors", "Neighbors", Readonly)],
        filters: &["game_id", "owner_id"],
    },
    Section {
        slug: "capitals", title: "Capitals", table: "capitals", create: false, delete: false,
        query: "SELECT c.id, c.player_id, c.territory_id, c.health, t.game_id, t.name, u.username
            FROM capitals c JOIN territories t ON t.id=c.territory_id JOIN players p ON p.id=c.player_id
            JOIN users u ON u.id=p.user_id",
        fields: &[field("player_id", "Player ID", Readonly), field("territory_id", "Territory ID", Readonly),
            field("health", "Health", Number), field("game_id", "Game ID", Readonly),
            field("name", "Territory", Readonly), field("username", "Username", Readonly)],
        filters: &["game_id"],
    },
    Section {
        slug: "categories", title: "Categories", table: "categories", create: true, delete: true,
        query: "SELECT id, name FROM categories",
        fields: &[field("name", "Name", Text)], filters: &[],
    },
    Section {
        slug: "choice-questions", title: "Choice questions", table: "choice_questions", create: true, delete: true,
        query: "SELECT q.id, q.category_id, q.text, c.name AS category FROM choice_questions q JOIN categories c ON c.id=q.category_id",
        fields: &[field("category_id", "Category ID", Number), field("text", "Question", Area),
            field("category", "Category", Readonly)],
        filters: &["category_id"],
    },
    Section {
        slug: "numeric-questions", title: "Numeric questions", table: "numeric_questions", create: true, delete: true,
        query: "SELECT q.id, q.category_id, q.text, q.correct_answer, c.name AS category
            FROM numeric_questions q JOIN categories c ON c.id=q.category_id",
        fields: &[field("category_id", "Category ID", Number), field("text", "Question", Area),
            field("correct_answer", "Correct answer", Number), field("category", "Category", Readonly)],
        filters: &["category_id"],
    },
    Section {
        slug: "users", title: "Users", table: "users", create: true, delete: true,
        query: "SELECT u.id, u.username, u.email, u.first_name, u.last_name, u.is_active, u.is_admin,
            u.date_joined, u.last_login FROM users u",
        fields: &[field("username", "Username", Text), field("email", "Email", Text),
            field("first_name", "First name", Text), field("last_name", "Last name", Text),
            field("is_active", "Active (0 or 1)", Select(BOOLEAN)), field("is_admin", "Administrator (0 or 1)", Select(BOOLEAN)),
            field("date_joined", "Joined", Readonly), field("last_login", "Last login", Readonly)],
        filters: &["is_active", "is_admin"],
    },
    Section {
        slug: "profiles", title: "Profiles", table: "profiles", create: true, delete: true,
        query: "SELECT p.id, p.user_id, p.nickname, p.avatar_key, u.username FROM profiles p JOIN users u ON u.id=p.user_id",
        fields: &[field("user_id", "User ID", Number), field("nickname", "Nickname", Text),
            field("avatar_key", "Avatar", Select(&accounts::AVATARS)), field("username", "Username", Readonly)],
        filters: &[],
    },
];

fn url(section: &Section) -> String {
    format!("/admin/{}/", section.slug)
}

fn record_url(section: &Section, id: i64) -> String {
    format!("{}{id}/", url(section))
}

fn authorize(ctx: &Context) -> Option<Response> {
    match &ctx.user {
        None => Some(Redirect::to("/login?next=%2Fadmin%2F").into_response()),
        Some(user) if !user.is_admin => Some(
            (
                StatusCode::FORBIDDEN,
                Html(pages::problem(ctx, "Administrator access is required.").into_string()),
            )
                .into_response(),
        ),
        _ => None,
    }
}

fn view(ctx: &Context, status: StatusCode, content: Markup) -> Response {
    let page = pages::layout(
        ctx,
        "/admin/",
        html! {
            section.admin {
                h2 { "Administration" }
                nav aria-label="Administration" {
                    @for section in SECTIONS {
                        a href=(url(section)) { (section.title) }
                    }
                }
                (content)
            }
        },
    );
    (status, Html(page.into_string())).into_response()
}

fn route(path: &str) -> Option<(&'static Section, Option<&str>)> {
    let mut parts = path
        .strip_prefix("/admin/")?
        .trim_end_matches('/')
        .split('/');
    let slug = parts.next()?;
    let section = SECTIONS.iter().find(|section| section.slug == slug)?;
    let action = parts.next();
    if parts.next().is_some() {
        None
    } else {
        Some((section, action))
    }
}

fn row_values(row: &rusqlite::Row<'_>) -> rusqlite::Result<Fields> {
    let mut values = Fields::new();
    for (index, name) in row.as_ref().column_names().into_iter().enumerate() {
        let value = match row.get_ref(index)? {
            ValueRef::Integer(n) => n.to_string(),
            ValueRef::Text(t) => String::from_utf8_lossy(t).into_owned(),
            _ => String::new(),
        };
        values.insert(name.to_owned(), value);
    }
    Ok(values)
}

fn load_record(db: &Connection, section: &Section, id: i64) -> Result<Option<Fields>> {
    let query = format!("SELECT * FROM ({}) WHERE id=?1", section.query);
    let Some(mut values) = db.query_row(&query, [id], row_values).optional()? else {
        return Ok(None);
    };
    if section.slug == "choice-questions" {
        let mut stmt = db.prepare(
            "SELECT text, is_correct FROM answer_options WHERE question_id=?1 ORDER BY id LIMIT 4",
        )?;
        let options = stmt.query_map([id], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, bool>(1)?))
        })?;
        for (i, option) in options.enumerate() {
            let (text, correct) = option?;
            values.insert(format!("answer{}", i + 1), text);
            if correct {
                values.insert("correct".into(), (i + 1).to_string());
            }
        }
    }
    Ok(Some(values))
}

fn not_found(ctx: &Context) -> Response {
    view(
        ctx,
        StatusCode::NOT_FOUND,
        html! { p { "This admin page was not found." } },
    )
}

pub fn get(ctx: &Context, path: &str, query: &str) -> Result<Response> {
    if let Some(response) = authorize(ctx) {
        return Ok(response);
    }
    if path == "/admin/" {
        return Ok(view(ctx, StatusCode::OK, html! {}));
    }
    let Some((section, action)) = route(path) else {
        return Ok(not_found(ctx));
    };
    let search: Fields = serde_urlencoded::from_str(query).unwrap_or_default();
    match action {
        None => list(ctx, section, &search),
        Some("new") if section.create => Ok(view(
            ctx,
            StatusCode::OK,
            edit(ctx, section, None, &Fields::new(), false),
        )),
        Some(record) => {
            let Ok(id) = record.parse() else {
                return Ok(not_found(ctx));
            };
            let Some(values) = load_record(&ctx.db, section, id)? else {
                return Ok(not_found(ctx));
            };
            Ok(view(
                ctx,
                StatusCode::OK,
                edit(
                    ctx,
                    section,
                    Some(id),
                    &values,
                    search.get("confirm").is_some_and(|value| value == "delete"),
                ),
            ))
        }
    }
}

fn value<'a>(values: &'a Fields, key: &str) -> &'a str {
    pages::value(values, key)
}

fn list(ctx: &Context, section: &Section, search: &Fields) -> Result<Response> {
    let q = value(search, "q").trim().to_lowercase();
    let filters: Vec<_> = section
        .filters
        .iter()
        .map(|key| (*key, value(search, key).trim()))
        .filter(|(_, input)| !input.is_empty())
        .collect();
    let mut stmt = ctx
        .db
        .prepare(&format!("SELECT * FROM ({}) ORDER BY id", section.query))?;
    let rows = stmt.query_map([], row_values)?;
    let mut matching = Vec::new();
    for row in rows {
        let row = row?;
        if filters
            .iter()
            .all(|(key, input)| value(&row, key) == *input)
            && (q.is_empty() || row.values().any(|item| item.to_lowercase().contains(&q)))
        {
            matching.push(row);
        }
    }
    let games = section.slug == "games";
    Ok(view(
        ctx,
        StatusCode::OK,
        html! {
            h3 { (section.title) }
            form.admin-search method="get" action=(url(section)) {
                label { "Search" input type="search" name="q" value=(value(search, "q")); }
                @for key in section.filters {
                    @if let Some(item) = section.fields.iter().find(|item| item.key == *key) {
                        label { (item.label) input name=(key) value=(value(search, key)); }
                    }
                }
                button type="submit" { "Filter" }
                @if section.create {
                    a.button href=(format!("{}new/", url(section))) { "Add" }
                }
            }
            @if let Some(message) = search.get("message") { p role="status" { (message) } }
            @if matching.is_empty() { p { "No matching records." } }
            @else {
                form method="post" action=(url(section)) {
                    (pages::csrf(ctx))
                    div.table-scroll {
                        table {
                            thead { tr {
                                @if games { th scope="col" { "Select" } }
                                th scope="col" { "ID" }
                                @for field in section.fields { th scope="col" { (field.label) } }
                            } }
                            tbody {
                                @for row in matching {
                                    @let id = value(&row, "id");
                                    tr {
                                        @if games {
                                            td {
                                                input type="checkbox" name=(format!("selected-{id}")) value="1"
                                                    aria-label=(format!("Select game {id}"));
                                            }
                                        }
                                        th scope="row" { a href=(format!("{}{id}/", url(section))) { (id) } }
                                        @for field in section.fields { td { (value(&row, field.key)) } }
                                    }
                                }
                            }
                        }
                    }
                    @if games {
                        button type="submit" name="action" value="initialize-selected" { "Initialize selected games" }
                    }
                }
            }
        },
    ))
}

fn input(key: &str, label: &str, input: Input, value: &str) -> Markup {
    html! {
        label {
            (label)
            @match input {
                Text => { input name=(key) value=(value) required; }
                Area => { textarea name=(key) rows="3" required { (value) } }
                Number => { input type="number" name=(key) value=(value) required; }
                Select(choices) => {
                    select name=(key) {
                        @for choice in choices {
                            option value=(choice) selected[*choice == value] { (choice) }
                        }
                    }
                }
                Readonly => { output { (value) } }
            }
        }
    }
}

fn edit(
    ctx: &Context,
    section: &Section,
    id: Option<i64>,
    values: &Fields,
    confirm_delete: bool,
) -> Markup {
    let action = id.map_or_else(|| url(section), |id| record_url(section, id));
    let editing = id.is_some();
    let existing = |key| value(values, key);
    html! {
        h3 { (section.title) @if let Some(id) = id { " #" (id) } @else { " · Add" } }
        p { a href=(url(section)) { "Back to list" } }
        @if confirm_delete && section.delete && editing {
            form method="post" action=(action) {
                (pages::csrf(ctx))
                p { "Delete this record and any dependent records?" }
                button type="submit" name="action" value="delete" { "Confirm deletion" }
                " "
                a.button href=(action) { "Cancel" }
            }
        } @else {
            form.admin-edit method="post" action=(action) {
                (pages::csrf(ctx))
                @if !editing && section.slug == "users" {
                    (input("username", "Username", Text, existing("username")))
                    (input("email", "Email", Text, existing("email")))
                    (input("nickname", "Nickname", Text, ""))
                    label { "Password" input type="password" name="password" autocomplete="new-password" required; }
                    label { "Confirm password" input type="password" name="password_confirm" autocomplete="new-password" required; }
                    (input("is_admin", "Administrator (0 or 1)", Select(BOOLEAN), "0"))
                } @else {
                    @for field in section.fields {
                        @let readonly = matches!(field.input, Readonly);
                        @if editing || !readonly {
                            @if matches!((section.slug, field.key), ("users", "first_name" | "last_name")) {
                                label { (field.label) input name=(field.key) maxlength="150" value=(existing(field.key)); }
                            } @else {
                                @let kind = if editing && matches!(
                                    (section.slug, field.key),
                                    ("players", "game_id" | "user_id") | ("rounds", "game_id") | ("profiles", "user_id")
                                ) { Readonly } else { field.input };
                                @let entry = if !editing && field.key == "score" { "0" } else { existing(field.key) };
                                (input(field.key, field.label, kind, entry))
                            }
                        }
                    }
                }
                @if editing && section.slug == "users" {
                    label { "New password" input type="password" name="password" autocomplete="new-password"; }
                    label { "Confirm new password" input type="password" name="password_confirm" autocomplete="new-password"; }
                }
                @if section.slug == "choice-questions" {
                    @for i in 1..=4 {
                        @let key = format!("answer{i}");
                        (input(&key, &format!("Answer {i}"), Text, value(values, &key)))
                    }
                    (input("correct", "Correct answer", Select(&["1", "2", "3", "4"]), existing("correct")))
                }
                @if !editing || section.slug != "games" {
                    button type="submit" name="action" value="save" { "Save" }
                }
            }
            @if editing && section.slug == "games" && existing("status") != "completed" {
                form.admin-edit method="post" action=(action) {
                    (pages::csrf(ctx))
                    @if existing("status") == "waiting" {
                        button type="submit" name="action" value="initialize" { "Initialize game" }
                    } @else {
                        button type="submit" name="action" value="complete" { "Complete game" }
                    }
                }
            }
            @if editing && section.slug == "rounds" && existing("status") != "completed" {
                form.admin-edit method="post" action=(action) {
                    (pages::csrf(ctx))
                    @if existing("status") == "pending" {
                        button type="submit" name="action" value="start" { "Start round" }
                    } @else {
                        (input("winner_id", "Winner player ID", Number, ""))
                        button type="submit" name="action" value="complete" { "Complete round" }
                    }
                }
            }
            @if section.delete && editing {
                p { a href=(format!("{action}?confirm=delete")) { "Delete" } }
            }
        }
    }
}

fn integer(values: &Fields, key: &str) -> Result<i64> {
    value(values, key)
        .trim()
        .parse()
        .with_context(|| format!("{key} must be a whole number."))
}

fn text<'a>(values: &'a Fields, key: &str) -> &'a str {
    value(values, key).trim()
}

fn set<T: rusqlite::Params>(db: &Connection, query: &str, params: T) -> Result<()> {
    ensure!(db.execute(query, params)? == 1, "Record was not found.");
    Ok(())
}

fn save(ctx: &mut Context, section: &Section, id: Option<i64>, values: &Fields) -> Result<()> {
    let actor = ctx.user.as_ref().expect("authorized administrator").id;
    let db = &mut ctx.db;
    let category = || integer(values, "category_id");
    let question = || text(values, "text");
    let score = || integer(values, "score");
    let game = || integer(values, "game_id");
    let user = || integer(values, "user_id");
    let color = || text(values, "color");
    let kind = || text(values, "type");
    let nickname = || text(values, "nickname");
    let avatar = || text(values, "avatar_key");

    match (section.slug, id) {
        ("games", None) => set(db, "INSERT INTO games DEFAULT VALUES", []),
        ("players", None) => games::add_player(db, game()?, user()?, color(), score()?),
        ("players", Some(id)) => set(
            db,
            "UPDATE players SET color=?1, score=?2 WHERE id=?3",
            params![color(), score()?, id],
        ),
        ("rounds", None) => games::create_round(db, game()?, kind()),
        ("rounds", Some(id)) => set(
            db,
            "UPDATE rounds SET type=?1 WHERE id=?2",
            params![kind(), id],
        ),
        ("territories", Some(id)) => set(
            db,
            "UPDATE territories SET score=?1 WHERE id=?2",
            params![score()?, id],
        ),
        ("capitals", Some(id)) => set(
            db,
            "UPDATE capitals SET health=?1 WHERE id=?2",
            params![integer(values, "health")?, id],
        ),
        ("categories", None) => set(
            db,
            "INSERT INTO categories (name) VALUES (?1)",
            [text(values, "name")],
        ),
        ("categories", Some(id)) => set(
            db,
            "UPDATE categories SET name=?1 WHERE id=?2",
            params![text(values, "name"), id],
        ),
        ("choice-questions", id) => {
            let options = ["answer1", "answer2", "answer3", "answer4"].map(|key| text(values, key));
            let correct = usize::try_from(integer(values, "correct")?)?;
            questions::save_choice(db, id, category()?, question(), options, correct)
        }
        ("numeric-questions", None) => set(
            db,
            "INSERT INTO numeric_questions (category_id, text, correct_answer) VALUES (?1, ?2, ?3)",
            params![category()?, question(), integer(values, "correct_answer")?],
        ),
        ("numeric-questions", Some(id)) => set(
            db,
            "UPDATE numeric_questions SET category_id=?1, text=?2, correct_answer=?3 WHERE id=?4",
            params![
                category()?,
                question(),
                integer(values, "correct_answer")?,
                id
            ],
        ),
        ("users", None) => {
            accounts::register(db, values, text(values, "is_admin") == "1")?;
            Ok(())
        }
        ("users", Some(id)) => accounts::edit_user(db, id, actor, values),
        ("profiles", None) => set(
            db,
            "INSERT INTO profiles (user_id, nickname, avatar_key) VALUES (?1, ?2, ?3)",
            params![user()?, nickname(), avatar()],
        ),
        ("profiles", Some(id)) => set(
            db,
            "UPDATE profiles SET nickname=?1, avatar_key=?2 WHERE id=?3",
            params![nickname(), avatar(), id],
        ),
        _ => anyhow::bail!("This record cannot be saved here."),
    }
}

fn action(ctx: &mut Context, section: &Section, id: Option<i64>, fields: &Fields) -> Result<()> {
    let command = value(fields, "action");
    match (section.slug, command, id) {
        (_, "save", id) if id.is_some() || section.create => save(ctx, section, id, fields),
        ("games", "initialize", Some(id)) => {
            games::initialize(&mut ctx.db, id, &mut rand::thread_rng())
        }
        ("games", "complete", Some(id)) => games::complete_game(&ctx.db, id),
        ("rounds", "start", Some(id)) => games::start_round(&ctx.db, id),
        ("rounds", "complete", Some(id)) => {
            games::complete_round(&mut ctx.db, id, integer(fields, "winner_id")?)
        }
        ("players", "delete", Some(id)) => games::remove_player(&mut ctx.db, id),
        (_, "delete", Some(id)) if section.delete => {
            ensure!(
                section.slug != "users" || ctx.user.as_ref().is_none_or(|user| user.id != id),
                "You cannot delete your own account."
            );
            set(
                &ctx.db,
                &format!("DELETE FROM {} WHERE id=?1", section.table),
                [id],
            )
        }
        _ => anyhow::bail!("This action is unavailable."),
    }
}

fn action_error(error: &anyhow::Error) -> String {
    if let Some(db) = error.downcast_ref::<rusqlite::Error>() {
        match db {
            rusqlite::Error::QueryReturnedNoRows => "Record was not found.".into(),
            rusqlite::Error::SqliteFailure(code, detail)
                if code.code == rusqlite::ErrorCode::ConstraintViolation =>
            {
                format!(
                    "Invalid record. {}",
                    detail.as_deref().unwrap_or("A database constraint failed.")
                )
            }
            _ => {
                eprintln!("{error:#}");
                "The database could not save the change.".into()
            }
        }
    } else {
        error.to_string()
    }
}

pub fn post(ctx: &mut Context, path: &str, fields: &Fields) -> Result<Response> {
    if let Some(response) = authorize(ctx) {
        return Ok(response);
    }
    let Some((section, record)) = route(path) else {
        return Ok(not_found(ctx));
    };
    let id = match record {
        Some(record) => match record.parse() {
            Ok(id) => Some(id),
            Err(_) => return Ok(not_found(ctx)),
        },
        None => None,
    };
    if section.slug == "games" && id.is_none() && value(fields, "action") == "initialize-selected" {
        let mut results = Vec::new();
        for key in fields.keys() {
            if let Some(id) = key
                .strip_prefix("selected-")
                .and_then(|value| value.parse::<i64>().ok())
            {
                let message = games::initialize(&mut ctx.db, id, &mut rand::thread_rng())
                    .map_or_else(|error| action_error(&error), |()| "Initialized.".into());
                results.push(format!("Game #{id} · {message}"));
            }
        }
        return Ok(view(
            ctx,
            StatusCode::OK,
            html! {
                h3 { "Initialize games" }
                @if results.is_empty() { p { "Select at least one game." } }
                @else { ul { @for message in results { li { (message) } } } }
                a href=(url(section)) { "Back to games" }
            },
        ));
    }
    match action(ctx, section, id, fields) {
        Ok(()) => Ok(Redirect::to(&url(section)).into_response()),
        Err(error) => {
            let mut values = match id {
                Some(id) => load_record(&ctx.db, section, id)?.unwrap_or_default(),
                None => Fields::new(),
            };
            if value(fields, "action") == "save" {
                values.extend(
                    fields
                        .iter()
                        .filter(|(key, _)| !key.starts_with("password"))
                        .map(|(key, value)| (key.clone(), value.clone())),
                );
            }
            Ok(view(
                ctx,
                StatusCode::BAD_REQUEST,
                html! {
                    p.error role="alert" { (action_error(&error)) }
                    (edit(ctx, section, id, &values, false))
                },
            ))
        }
    }
}
