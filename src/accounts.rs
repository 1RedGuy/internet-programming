use std::{
    collections::{BTreeMap, HashSet},
    io::Read,
    sync::LazyLock,
};

use anyhow::Result;
use argon2::{Argon2, PasswordHash, PasswordHasher, PasswordVerifier, password_hash::SaltString};
use base64::{Engine, engine::general_purpose::STANDARD};
use flate2::read::GzDecoder;
use rand::{RngCore, rngs::OsRng};
use rusqlite::{Connection, OptionalExtension, TransactionBehavior::Immediate, params};
use serde::Serialize;
use sha2::{Digest, Sha256};
use subtle::ConstantTimeEq;

pub const AVATARS: [&str; 4] = ["knight-1", "knight-2", "knight-3", "knight-4"];
pub const SESSION_AGE: u32 = 14 * 24 * 60 * 60;
pub type Fields = BTreeMap<String, String>;
pub type Errors = BTreeMap<String, Vec<String>>;

#[derive(Debug, Default)]
pub struct Invalid(pub Errors);

impl std::fmt::Display for Invalid {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        for message in self.0.values().flatten() {
            writeln!(f, "{message}")?;
        }
        Ok(())
    }
}
impl std::error::Error for Invalid {}

impl Invalid {
    pub fn one(field: &str, message: &str) -> Self {
        let mut errors = Self::default();
        errors.add(field, message);
        errors
    }

    fn add(&mut self, field: &str, message: &str) {
        self.0
            .entry(field.to_owned())
            .or_default()
            .push(message.to_owned());
    }

    fn check(self) -> Result<()> {
        if self.0.is_empty() {
            Ok(())
        } else {
            Err(self.into())
        }
    }
}

#[derive(Serialize)]
pub struct Profile {
    pub nickname: String,
    pub avatar_key: String,
}

#[derive(Serialize)]
pub struct User {
    pub id: i64,
    pub username: String,
    pub email: String,
    pub profile: Option<Profile>,
    #[serde(skip)]
    pub is_admin: bool,
}

fn required<'a>(fields: &'a Fields, name: &str, limit: usize, errors: &mut Invalid) -> &'a str {
    let Some(value) = fields.get(name) else {
        errors.add(name, "This field is required.");
        return "";
    };
    let value = value.trim();
    if value.is_empty() {
        errors.add(name, "This field may not be blank.");
    } else if value.chars().count() > limit {
        errors.add(
            name,
            &format!("Ensure this field has no more than {limit} characters."),
        );
    }
    value
}

static COMMON_PASSWORDS: LazyLock<HashSet<String>> = LazyLock::new(|| {
    let mut list = String::new();
    GzDecoder::new(&include_bytes!("../data/common-passwords.txt.gz")[..])
        .read_to_string(&mut list)
        .expect("valid bundled password list");
    list.lines().map(|line| line.trim().to_owned()).collect()
});

fn validate_password(password: &str, errors: &mut Invalid) {
    if password.chars().count() < 8 {
        errors.add(
            "password",
            "This password is too short. It must contain at least 8 characters.",
        );
    }
    if COMMON_PASSWORDS.contains(&password.to_lowercase()) {
        errors.add("password", "This password is too common.");
    }
    if password.chars().all(char::is_numeric) {
        errors.add("password", "This password is entirely numeric.");
    }
}

fn hash_password(password: &str) -> Result<String> {
    let salt = SaltString::generate(&mut OsRng);
    Ok(Argon2::default()
        .hash_password(password.as_bytes(), &salt)
        .map_err(|error| anyhow::anyhow!("Password hashing failed: {error}"))?
        .to_string())
}

fn verify_password(encoded: &str, password: &str) -> bool {
    if let Ok(hash) = PasswordHash::new(encoded) {
        return Argon2::default()
            .verify_password(password.as_bytes(), &hash)
            .is_ok();
    }

    // The Django project's default hasher uses this format.
    let mut parts = encoded.split('$');
    if let (Some("pbkdf2_sha256"), Some(iterations), Some(salt), Some(expected), None) = (
        parts.next(),
        parts.next(),
        parts.next(),
        parts.next(),
        parts.next(),
    ) && let Ok(iterations) = iterations.parse::<u32>()
        && (1..=10_000_000).contains(&iterations)
        && let Ok(expected) = STANDARD.decode(expected)
    {
        let actual = pbkdf2::pbkdf2_hmac_array::<Sha256, 32>(
            password.as_bytes(),
            salt.as_bytes(),
            iterations,
        );
        return bool::from(actual.as_slice().ct_eq(&expected));
    }
    false
}

fn duplicate(db: &Connection, sql: &str, value: &str) -> Result<bool> {
    Ok(db.query_row(sql, [value], |row| row.get(0))?)
}

pub fn register(db: &mut Connection, fields: &Fields, admin: bool) -> Result<User> {
    let mut errors = Invalid::default();
    let username = required(fields, "username", 150, &mut errors);
    let email = required(fields, "email", 254, &mut errors);
    let nickname = required(fields, "nickname", 30, &mut errors);
    let password = required(fields, "password", 1024, &mut errors);
    let confirmation = required(fields, "password_confirm", 1024, &mut errors);
    if !username
        .chars()
        .all(|c| c.is_alphanumeric() || "@.+-_".contains(c))
    {
        errors.add(
            "username",
            "Enter a valid username. Use letters, numbers, and @/./+/-/_ only.",
        );
    }
    if !email.is_empty() && !email_address::EmailAddress::is_valid(email) {
        errors.add("email", "Enter a valid email address.");
    }
    if !password.is_empty() {
        validate_password(password, &mut errors);
    }
    if password != confirmation {
        errors.add("password_confirm", "Passwords do not match.");
    }
    errors.check()?;
    let email = email.rsplit_once('@').map_or_else(
        || email.to_owned(),
        |(local, domain)| format!("{local}@{}", domain.to_lowercase()),
    );
    let hash = hash_password(password)?;
    let tx = db.transaction_with_behavior(Immediate)?;
    let mut errors = Invalid::default();
    if duplicate(
        &tx,
        "SELECT EXISTS (SELECT 1 FROM users WHERE username=?1)",
        username,
    )? {
        errors.add("username", "A user with that username already exists.");
    }
    if duplicate(
        &tx,
        "SELECT EXISTS (SELECT 1 FROM users WHERE email=?1)",
        &email,
    )? {
        errors.add("email", "User with this email already exists.");
    }
    if duplicate(
        &tx,
        "SELECT EXISTS (SELECT 1 FROM profiles WHERE nickname=?1)",
        nickname,
    )? {
        errors.add("nickname", "Profile with this nickname already exists.");
    }
    errors.check()?;
    tx.execute(
        "INSERT INTO users (username, email, password, is_admin) VALUES (?1, ?2, ?3, ?4)",
        params![username, email, hash, admin],
    )?;
    let id = tx.last_insert_rowid();
    tx.execute(
        "INSERT INTO profiles (user_id, nickname) VALUES (?1, ?2)",
        params![id, nickname],
    )?;
    let account = user(&tx, id)?.expect("registered account exists");
    tx.commit()?;
    Ok(account)
}

pub fn user(db: &Connection, id: i64) -> Result<Option<User>> {
    Ok(db
        .query_row(
            "SELECT u.id, u.username, u.email, p.nickname, p.avatar_key, u.is_admin
        FROM users u LEFT JOIN profiles p ON p.user_id=u.id WHERE u.id=?1 AND u.is_active=1",
            [id],
            |row| {
                let nickname = row.get::<_, Option<String>>(3)?;
                let profile = nickname
                    .map(|nickname| -> rusqlite::Result<_> {
                        Ok(Profile {
                            nickname,
                            avatar_key: row.get(4)?,
                        })
                    })
                    .transpose()?;
                Ok(User {
                    id: row.get(0)?,
                    username: row.get(1)?,
                    email: row.get(2)?,
                    profile,
                    is_admin: row.get(5)?,
                })
            },
        )
        .optional()?)
}

pub fn authenticate(db: &Connection, fields: &Fields) -> Result<User> {
    let mut errors = Invalid::default();
    let username = required(fields, "username", 150, &mut errors);
    let password = required(fields, "password", 1024, &mut errors);
    errors.check()?;
    let account = db
        .query_row(
            "SELECT id, password FROM users WHERE username=?1 AND is_active=1",
            [username],
            |row| Ok((row.get::<_, i64>(0)?, row.get::<_, String>(1)?)),
        )
        .optional()?;
    if let Some((id, hash)) = account {
        if verify_password(&hash, password)
            && let Some(user) = user(db, id)?
        {
            if hash.starts_with("pbkdf2_sha256$") {
                db.execute(
                    "UPDATE users SET password=?1 WHERE id=?2 AND password=?3",
                    params![hash_password(password)?, id, hash],
                )?;
            }
            return Ok(user);
        }
    } else {
        hash_password(password)?;
    }
    Err(Invalid::one("non_field_errors", "Invalid username or password.").into())
}

pub fn update_profile(db: &mut Connection, id: i64, fields: &Fields) -> Result<User> {
    let tx = db.transaction_with_behavior(Immediate)?;
    let mut errors = Invalid::default();
    let current =
        user(&tx, id)?.ok_or_else(|| Invalid::one("detail", "Account is unavailable."))?;
    let nickname = if fields.contains_key("nickname") || current.profile.is_none() {
        required(fields, "nickname", 30, &mut errors)
    } else {
        current
            .profile
            .as_ref()
            .map_or("", |profile| profile.nickname.as_str())
    };
    let avatar = fields
        .get("avatar_key")
        .map(String::as_str)
        .unwrap_or_else(|| {
            current
                .profile
                .as_ref()
                .map_or(AVATARS[0], |profile| &profile.avatar_key)
        });
    if !AVATARS.contains(&avatar) {
        errors.add("avatar_key", "Select a valid avatar.");
    }
    let taken: bool = tx.query_row(
        "SELECT EXISTS (SELECT 1 FROM profiles WHERE nickname=?1 AND user_id<>?2)",
        params![nickname, id],
        |row| row.get(0),
    )?;
    if taken {
        errors.add("nickname", "Profile with this nickname already exists.");
    }
    errors.check()?;
    tx.execute("INSERT INTO profiles (user_id, nickname, avatar_key) VALUES (?1, ?2, ?3)
        ON CONFLICT(user_id) DO UPDATE SET nickname=excluded.nickname, avatar_key=excluded.avatar_key",
        params![id, nickname, avatar])?;
    let account = user(&tx, id)?.expect("updated account exists");
    tx.commit()?;
    Ok(account)
}

pub fn token() -> String {
    let mut bytes = [0; 32];
    OsRng.fill_bytes(&mut bytes);
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

fn session_digest(token: &str) -> String {
    format!("{:x}", Sha256::digest(token.as_bytes()))
}

pub fn session_user(db: &Connection, token: &str) -> Result<Option<User>> {
    let id: Option<i64> = db
        .query_row(
            "SELECT user_id FROM sessions WHERE token=?1 AND expires_at>unixepoch()",
            [session_digest(token)],
            |row| row.get(0),
        )
        .optional()?;
    match id {
        Some(id) => user(db, id),
        None => Ok(None),
    }
}

pub fn start_session(db: &mut Connection, id: i64, previous: Option<&str>) -> Result<String> {
    let tx = db.transaction_with_behavior(Immediate)?;
    tx.execute("DELETE FROM sessions WHERE expires_at<=unixepoch()", [])?;
    if let Some(previous) = previous {
        end_session(&tx, previous)?;
    }
    let token = token();
    tx.execute(
        "INSERT INTO sessions (token, user_id, expires_at) VALUES (?1, ?2, unixepoch()+?3)",
        params![session_digest(&token), id, SESSION_AGE],
    )?;
    tx.execute(
        "UPDATE users SET last_login=CURRENT_TIMESTAMP WHERE id=?1",
        [id],
    )?;
    tx.commit()?;
    Ok(token)
}

pub fn end_session(db: &Connection, token: &str) -> Result<()> {
    db.execute(
        "DELETE FROM sessions WHERE token=?1",
        [session_digest(token)],
    )?;
    Ok(())
}

pub fn edit_user(db: &mut Connection, id: i64, actor: i64, fields: &Fields) -> Result<()> {
    let mut errors = Invalid::default();
    let username = required(fields, "username", 150, &mut errors);
    let email = required(fields, "email", 254, &mut errors);
    let admin = required(fields, "is_admin", 1, &mut errors);
    let active = required(fields, "is_active", 1, &mut errors);
    let first = fields.get("first_name").map_or("", |s| s.trim());
    let last = fields.get("last_name").map_or("", |s| s.trim());
    if !username
        .chars()
        .all(|c| c.is_alphanumeric() || "@.+-_".contains(c))
    {
        errors.add(
            "username",
            "Enter a valid username. Use letters, numbers, and @/./+/-/_ only.",
        );
    }
    if !email_address::EmailAddress::is_valid(email) {
        errors.add("email", "Enter a valid email address.");
    }
    if !matches!(admin, "0" | "1") || !matches!(active, "0" | "1") {
        errors.add("detail", "Active and administrator must be 0 or 1.");
    }
    if id == actor && (admin != "1" || active != "1") {
        errors.add(
            "detail",
            "You cannot deactivate or remove administration from your own account.",
        );
    }
    if first.chars().count() > 150 || last.chars().count() > 150 {
        errors.add("detail", "Names must be no longer than 150 characters.");
    }
    let password = fields.get("password").map_or("", |s| s.trim());
    let confirmation = fields.get("password_confirm").map_or("", |s| s.trim());
    if password != confirmation {
        errors.add("password_confirm", "Passwords do not match.");
    }
    if !password.is_empty() {
        if password.chars().count() > 1024 {
            errors.add(
                "password",
                "The password must be no longer than 1024 characters.",
            );
        }
        validate_password(password, &mut errors);
    }
    errors.check()?;
    let hash = if password.is_empty() {
        None
    } else {
        Some(hash_password(password)?)
    };
    let tx = db.transaction_with_behavior(Immediate)?;
    anyhow::ensure!(
        tx.execute(
            "UPDATE users SET username=?1, email=?2, first_name=?3, last_name=?4, is_active=?5,
         is_admin=?6, password=coalesce(?7, password) WHERE id=?8",
            params![
                username,
                email,
                first,
                last,
                active == "1",
                admin == "1",
                hash,
                id
            ],
        )? == 1,
        "User was not found."
    );
    if hash.is_some() || active != "1" {
        tx.execute("DELETE FROM sessions WHERE user_id=?1", [id])?;
    }
    tx.commit()?;
    Ok(())
}
