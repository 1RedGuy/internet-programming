use axum::response::{Html, IntoResponse, Redirect, Response};
use maud::{DOCTYPE, Markup, html};

use crate::{
    accounts::{AVATARS, Errors, Fields},
    web::Context,
};

pub fn get(ctx: &Context, path: &str, query: Option<&str>) -> Response {
    let path = match (path, ctx.user.is_some()) {
        ("/", true) => "/profile",
        ("/", false) => "/login",
        ("/profile" | "/logout", false) => return Redirect::to("/login").into_response(),
        ("/logout" | "/login" | "/register", true) => {
            return Redirect::to("/profile").into_response();
        }
        _ => path,
    };
    let query: Fields = serde_urlencoded::from_str(query.unwrap_or("")).unwrap_or_default();
    Html(
        form(
            ctx,
            path,
            &query,
            &Errors::new(),
            query.get("saved").is_some_and(|s| s == "1"),
        )
        .into_string(),
    )
    .into_response()
}

pub fn layout(ctx: &Context, path: &str, main: Markup) -> Markup {
    html! {
        (DOCTYPE)
        html lang="en" {
            head {
                meta charset="utf-8";
                meta name="viewport" content="width=device-width, initial-scale=1";
                title { "Quiz Conquest" }
                link rel="icon" type="image/svg+xml" href="/favicon.svg";
                link rel="stylesheet" href="/style.css";
            }
            body {
                div.app {
                    header.header {
                        h1 { "Quiz Conquest" }
                        nav aria-label="Account" {
                            @if let Some(user) = &ctx.user {
                                @if user.is_admin {
                                    a.button href="/admin/" { "Admin" }
                                }
                                @if path.starts_with("/admin/") {
                                    a.button href="/profile" { "Profile" }
                                }
                                form method="post" action="/logout" {
                                    (csrf(ctx))
                                    button.logout type="submit" { "Logout" }
                                }
                            } @else {
                                a.button class=(if path == "/login" { "active" } else { "" }) href="/login" { "Login" }
                                a.button class=(if path == "/register" { "active" } else { "" }) href="/register" { "Register" }
                            }
                        }
                    }
                    main { (main) }
                }
            }
        }
    }
}

pub fn csrf(ctx: &Context) -> Markup {
    html! { input type="hidden" name="csrf" value=(ctx.csrf); }
}

fn error(errors: &Errors, field: &str) -> Markup {
    html! {
        @if let Some(messages) = errors.get(field) {
            div.error role="alert" { @for message in messages { p { (message) } } }
        }
    }
}

fn field(
    errors: &Errors,
    name: &str,
    label: &str,
    kind: &str,
    autocomplete: &str,
    value: &str,
    limit: usize,
) -> Markup {
    html! {
        label {
            (label)
            input type=(kind) name=(name) autocomplete=(autocomplete) value=(value)
                maxlength=(limit) required aria-invalid=(if errors.contains_key(name) { "true" } else { "false" });
        }
        (error(errors, name))
    }
}

pub fn value<'a>(fields: &'a Fields, name: &str) -> &'a str {
    fields.get(name).map_or("", String::as_str)
}

pub fn form(ctx: &Context, path: &str, fields: &Fields, errors: &Errors, saved: bool) -> Markup {
    let main = if path == "/profile" {
        profile(ctx, fields, errors, saved)
    } else {
        let register = path == "/register";
        html! {
            form.card method="post" action=(path) {
                h2 { @if register { "Register" } @else { "Login" } }
                (csrf(ctx))
                @if value(fields, "next") == "/admin/" {
                    input type="hidden" name="next" value="/admin/";
                }
                (error(errors, "non_field_errors"))
                (error(errors, "detail"))
                (field(errors, "username", "Username", "text", "username", value(fields, "username"), 150))
                @if register {
                    (field(errors, "email", "Email", "email", "email", value(fields, "email"), 254))
                    (field(errors, "nickname", "Nickname", "text", "nickname", value(fields, "nickname"), 30))
                }
                (field(errors, "password", "Password", "password",
                    if register { "new-password" } else { "current-password" }, "", 1024))
                @if register {
                    (field(errors, "password_confirm", "Confirm password", "password", "new-password", "", 1024))
                }
                button type="submit" { @if register { "Create account" } @else { "Login" } }
            }
        }
    };
    layout(ctx, path, main)
}

fn profile(ctx: &Context, fields: &Fields, errors: &Errors, saved: bool) -> Markup {
    let Some(user) = &ctx.user else {
        return html! {};
    };
    let profile = user.profile.as_ref();
    let avatar = profile.map_or(AVATARS[0], |profile| &profile.avatar_key);
    let nickname = profile.map_or("", |profile| &profile.nickname);
    let selected = fields.get("avatar_key").map_or(avatar, String::as_str);
    let entry = fields.get("nickname").map_or(nickname, String::as_str);
    html! {
        div.card {
            h2 { "Profile" }
            div.user-info {
                div.avatar class=(avatar) aria-hidden="true" { (avatar.trim_start_matches("knight-")) }
                div {
                    @if !nickname.is_empty() { p { b { (nickname) } } }
                    p { "Username: " (user.username) }
                    p { "Email: " (user.email) }
                }
            }
            form method="post" action="/profile" {
                (csrf(ctx))
                (error(errors, "detail"))
                (field(errors, "nickname", "Nickname", "text", "nickname", entry, 30))
                fieldset.avatar-fieldset {
                    legend { "Avatar" }
                    div.avatar-list {
                        @for (index, avatar) in AVATARS.into_iter().enumerate() {
                            label.avatar-option {
                                input type="radio" name="avatar_key" value=(avatar)
                                    checked[avatar == selected] aria-label=(format!("Knight {}", index + 1));
                                span.avatar class=(avatar) aria-hidden="true" { (index + 1) }
                            }
                        }
                    }
                }
                (error(errors, "avatar_key"))
                @if saved { p.success role="status" { "Profile saved." } }
                button type="submit" { "Save" }
            }
        }
    }
}

pub fn problem(ctx: &Context, message: &str) -> Markup {
    layout(ctx, "", html! { div.card { p role="alert" { (message) } } })
}
