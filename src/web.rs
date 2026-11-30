use std::{path::PathBuf, sync::Arc};

use anyhow::Result;
use axum::{
    Json, Router,
    body::{Bytes, to_bytes},
    extract::{Request, State},
    http::{HeaderMap, HeaderValue, Method, StatusCode, Uri, header},
    response::{Html, IntoResponse, Redirect, Response},
    routing::{any, get},
};
use rusqlite::Connection;
use serde_json::{Value, json};
use subtle::ConstantTimeEq;

use crate::{
    accounts::{self, Fields, Invalid, User},
    admin, db, pages,
};

#[derive(Clone)]
struct AppState {
    db: Arc<PathBuf>,
    secure: bool,
}

pub struct Context {
    pub db: Connection,
    pub user: Option<User>,
    pub csrf: String,
    session: Option<String>,
    cookies: Vec<String>,
    secure: bool,
}

pub fn router(path: PathBuf, secure: bool) -> Router {
    Router::new()
        .route("/", any(dispatch))
        .route("/login", any(dispatch))
        .route("/register", any(dispatch))
        .route("/profile", any(dispatch))
        .route("/logout", any(dispatch))
        .route("/api/auth/{operation}", any(dispatch))
        .route("/api/auth/{operation}/", any(dispatch))
        .route("/admin", get(|| async { Redirect::permanent("/admin/") }))
        .route("/admin/", any(dispatch))
        .route("/admin/{*path}", any(dispatch))
        .route(
            "/style.css",
            get(|| async {
                (
                    [(header::CONTENT_TYPE, "text/css; charset=utf-8")],
                    include_str!("../assets/style.css"),
                )
            }),
        )
        .route(
            "/favicon.svg",
            get(|| async {
                (
                    [(header::CONTENT_TYPE, "image/svg+xml")],
                    include_str!("../assets/favicon.svg"),
                )
            }),
        )
        .with_state(AppState {
            db: Arc::new(path),
            secure,
        })
}

async fn dispatch(State(state): State<AppState>, request: Request) -> Response {
    let (parts, body) = request.into_parts();
    let Ok(body) = to_bytes(body, 128 * 1024).await else {
        return error(StatusCode::PAYLOAD_TOO_LARGE, "Request is too large.");
    };
    match tokio::task::spawn_blocking(move || {
        handle(state, parts.method, parts.uri, parts.headers, body)
    })
    .await
    {
        Ok(Ok(response)) => response,
        Ok(Err(cause)) => internal_error(&cause),
        Err(cause) => internal_error(&cause.into()),
    }
}

fn internal_error(cause: &anyhow::Error) -> Response {
    eprintln!("{cause:#}");
    error(
        StatusCode::INTERNAL_SERVER_ERROR,
        "Something went wrong. Try again.",
    )
}

fn cookie(headers: &HeaderMap, name: &str) -> Option<String> {
    headers
        .get_all(header::COOKIE)
        .iter()
        .filter_map(|value| value.to_str().ok())
        .flat_map(|value| value.split(';'))
        .filter_map(|part| part.trim().split_once('='))
        .find(|(key, _)| *key == name)
        .map(|(_, value)| value.to_owned())
}

fn valid_token(value: &str) -> bool {
    value.len() == 64 && value.bytes().all(|byte| byte.is_ascii_hexdigit())
}

impl Context {
    fn new(state: AppState, headers: &HeaderMap) -> Result<Self> {
        let db = db::open(&state.db)?;
        let session = cookie(headers, "sessionid").filter(|value| valid_token(value));
        let user = session
            .as_ref()
            .map(|token| accounts::session_user(&db, token))
            .transpose()?
            .flatten();
        let mut ctx = Self {
            db,
            user,
            csrf: String::new(),
            session,
            secure: state.secure,
            cookies: Vec::new(),
        };
        if let Some(value) = cookie(headers, "csrftoken").filter(|value| valid_token(value)) {
            ctx.csrf = value;
        } else {
            ctx.rotate_csrf();
        }
        Ok(ctx)
    }

    fn set_cookie(&mut self, name: &str, value: &str, age: u32, http_only: bool) {
        let secure = if self.secure { "; Secure" } else { "" };
        let http_only = if http_only { "; HttpOnly" } else { "" };
        self.cookies.push(format!(
            "{name}={value}; Path=/; Max-Age={age}; SameSite=Lax{http_only}{secure}"
        ));
    }

    fn rotate_csrf(&mut self) {
        self.csrf = accounts::token();
        self.cookies
            .retain(|cookie| !cookie.starts_with("csrftoken="));
        self.set_cookie("csrftoken", &self.csrf.clone(), 31_449_600, false);
    }

    fn login(&mut self, user: User) -> Result<()> {
        let token = accounts::start_session(&mut self.db, user.id, self.session.as_deref())?;
        self.set_cookie("sessionid", &token, accounts::SESSION_AGE, true);
        self.rotate_csrf();
        self.user = Some(user);
        Ok(())
    }

    fn logout(&mut self) -> Result<()> {
        if let Some(token) = self.session.take() {
            accounts::end_session(&self.db, &token)?;
        }
        self.set_cookie("sessionid", "", 0, true);
        self.rotate_csrf();
        self.user = None;
        Ok(())
    }

    fn finish(self, mut response: Response) -> Response {
        let headers = response.headers_mut();
        headers.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
        headers.insert(
            header::X_CONTENT_TYPE_OPTIONS,
            HeaderValue::from_static("nosniff"),
        );
        headers.insert(header::X_FRAME_OPTIONS, HeaderValue::from_static("DENY"));
        headers.insert(
            header::CONTENT_SECURITY_POLICY,
            HeaderValue::from_static(
                "default-src 'self'; base-uri 'none'; frame-ancestors 'none'; form-action 'self'",
            ),
        );
        for cookie in self.cookies {
            headers.append(
                header::SET_COOKIE,
                HeaderValue::from_str(&cookie).expect("generated cookie"),
            );
        }
        response
    }
}

fn same_origin(headers: &HeaderMap) -> bool {
    if headers
        .get("sec-fetch-site")
        .is_some_and(|value| value == "cross-site")
    {
        return false;
    }
    let Some(origin) = headers.get(header::ORIGIN) else {
        return true;
    };
    origin
        .to_str()
        .ok()
        .and_then(|value| value.parse::<Uri>().ok())
        .and_then(|uri| uri.authority().map(ToString::to_string))
        .zip(
            headers
                .get(header::HOST)
                .and_then(|value| value.to_str().ok()),
        )
        .is_some_and(|(origin, host)| origin.eq_ignore_ascii_case(host))
}

fn csrf_valid(headers: &HeaderMap, token: Option<&str>) -> bool {
    let Some(cookie) = cookie(headers, "csrftoken").filter(|value| valid_token(value)) else {
        return false;
    };
    token.is_some_and(|token| bool::from(token.as_bytes().ct_eq(cookie.as_bytes())))
}

fn parse_form(body: &Bytes) -> Result<Fields> {
    Ok(serde_urlencoded::from_bytes(body)?)
}

fn parse_api(headers: &HeaderMap, body: &Bytes) -> Result<Fields> {
    let content_type = headers
        .get(header::CONTENT_TYPE)
        .and_then(|header| header.to_str().ok())
        .unwrap_or("")
        .split(';')
        .next()
        .unwrap_or("");
    match content_type {
        "application/x-www-form-urlencoded" => parse_form(body),
        "application/json" => {
            let values: std::collections::BTreeMap<String, Value> = serde_json::from_slice(body)?;
            let known = [
                "username",
                "email",
                "nickname",
                "password",
                "password_confirm",
                "avatar_key",
            ];
            values
                .into_iter()
                .filter(|(key, _)| known.contains(&key.as_str()))
                .map(|(key, value)| {
                    let value = match value {
                        Value::String(value) => value,
                        Value::Number(value) => value.to_string(),
                        _ => return Err(Invalid::one(&key, "Not a valid string.").into()),
                    };
                    Ok((key, value))
                })
                .collect()
        }
        _ => anyhow::bail!("Send application/json or application/x-www-form-urlencoded."),
    }
}

fn handle(
    state: AppState,
    method: Method,
    uri: Uri,
    headers: HeaderMap,
    body: Bytes,
) -> Result<Response> {
    let mut ctx = Context::new(state, &headers)?;
    let path = uri.path();
    let is_get = method == Method::GET || method == Method::HEAD;
    let api_operation = path
        .strip_prefix("/api/auth/")
        .map(|part| part.trim_end_matches('/'));
    let response = if let Some(operation) = api_operation {
        handle_api(&mut ctx, operation, &method, &headers, &body)
    } else if is_get {
        if path.starts_with("/admin/") {
            admin::get(&ctx, path, uri.query().unwrap_or(""))
        } else {
            Ok(pages::get(&ctx, path, uri.query()))
        }
    } else if method == Method::POST {
        let fields = parse_form(&body).unwrap_or_default();
        if !same_origin(&headers) || !csrf_valid(&headers, fields.get("csrf").map(String::as_str)) {
            Ok((
                StatusCode::FORBIDDEN,
                Html(
                    pages::problem(
                        &ctx,
                        "CSRF verification failed. Reload the page and try again.",
                    )
                    .into_string(),
                ),
            )
                .into_response())
        } else if path.starts_with("/admin/") {
            admin::post(&mut ctx, path, &fields)
        } else {
            handle_page_post(&mut ctx, path, &fields)
        }
    } else {
        Ok(StatusCode::METHOD_NOT_ALLOWED.into_response())
    }?;
    Ok(ctx.finish(response))
}

fn error(status: StatusCode, detail: &str) -> Response {
    (status, Json(json!({"errors": {"detail": detail}}))).into_response()
}

fn api_validation(cause: anyhow::Error) -> Result<Response> {
    if let Some(errors) = cause.downcast_ref::<Invalid>() {
        Ok((StatusCode::BAD_REQUEST, Json(json!({"errors": errors.0}))).into_response())
    } else {
        Err(cause)
    }
}

fn handle_api(
    ctx: &mut Context,
    operation: &str,
    method: &Method,
    headers: &HeaderMap,
    body: &Bytes,
) -> Result<Response> {
    let read = method == Method::GET || method == Method::HEAD;
    let allowed = match operation {
        "csrf" => read,
        "register" | "login" | "logout" => method == Method::POST,
        "me" => read || method == Method::PATCH,
        _ => return Ok(error(StatusCode::NOT_FOUND, "Not found.")),
    };
    if !allowed {
        return Ok(error(StatusCode::METHOD_NOT_ALLOWED, "Method not allowed."));
    }
    if matches!(operation, "me" | "logout") && ctx.user.is_none() {
        return Ok(error(
            StatusCode::FORBIDDEN,
            "Authentication credentials were not provided.",
        ));
    }
    let supplied = headers
        .get("x-csrftoken")
        .and_then(|value| value.to_str().ok());
    if !read && (!same_origin(headers) || (ctx.user.is_some() && !csrf_valid(headers, supplied))) {
        return Ok(error(StatusCode::FORBIDDEN, "CSRF verification failed."));
    }
    match operation {
        "csrf" => Ok(StatusCode::NO_CONTENT.into_response()),
        "logout" => {
            ctx.logout()?;
            Ok(StatusCode::NO_CONTENT.into_response())
        }
        "me" if read => Ok(Json(&ctx.user).into_response()),
        _ => {
            let fields = match parse_api(headers, body) {
                Ok(fields) => fields,
                Err(cause) if cause.is::<Invalid>() => return api_validation(cause),
                Err(_) => return Ok(error(StatusCode::BAD_REQUEST, "Invalid request body.")),
            };
            let outcome = match operation {
                "register" => accounts::register(&mut ctx.db, &fields, false),
                "login" => accounts::authenticate(&ctx.db, &fields),
                _ => accounts::update_profile(
                    &mut ctx.db,
                    ctx.user.as_ref().expect("authenticated").id,
                    &fields,
                ),
            };
            let account = match outcome {
                Ok(account) => account,
                Err(cause) => return api_validation(cause),
            };
            if operation == "me" {
                return Ok(Json(account).into_response());
            }
            ctx.login(account)?;
            let status = if operation == "register" {
                StatusCode::CREATED
            } else {
                StatusCode::OK
            };
            Ok((status, Json(&ctx.user)).into_response())
        }
    }
}

fn handle_page_post(ctx: &mut Context, path: &str, fields: &Fields) -> Result<Response> {
    let outcome = match path {
        "/register" => accounts::register(&mut ctx.db, fields, false),
        "/login" => accounts::authenticate(&ctx.db, fields),
        "/profile" => {
            let Some(user) = &ctx.user else {
                return Ok(Redirect::to("/login").into_response());
            };
            accounts::update_profile(&mut ctx.db, user.id, fields)
        }
        "/logout" => {
            ctx.logout()?;
            return Ok(Redirect::to("/login").into_response());
        }
        _ => return Ok(StatusCode::METHOD_NOT_ALLOWED.into_response()),
    };
    match outcome {
        Ok(user) if path == "/profile" => {
            ctx.user = Some(user);
            Ok(Redirect::to("/profile?saved=1").into_response())
        }
        Ok(user) => {
            let go_admin =
                user.is_admin && fields.get("next").is_some_and(|value| value == "/admin/");
            ctx.login(user)?;
            Ok(Redirect::to(if go_admin { "/admin/" } else { "/profile" }).into_response())
        }
        Err(cause) => {
            let Some(invalid) = cause.downcast_ref::<Invalid>() else {
                return Err(cause);
            };
            Ok((
                StatusCode::BAD_REQUEST,
                Html(pages::form(ctx, path, fields, &invalid.0, false).into_string()),
            )
                .into_response())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn test_state() -> Result<(tempfile::TempDir, AppState)> {
        let dir = tempfile::tempdir()?;
        let db = Arc::new(dir.path().join("test.sqlite3"));
        crate::db::prepare(&crate::db::open(&db)?)?;
        Ok((dir, AppState { db, secure: false }))
    }

    fn call(
        state: &AppState,
        method: Method,
        url: &str,
        cookies: &str,
        csrf: Option<&str>,
        body: String,
    ) -> Response {
        let mut headers = HeaderMap::new();
        headers.insert(header::COOKIE, cookies.parse().unwrap());
        headers.insert(header::CONTENT_TYPE, "application/json".parse().unwrap());
        if let Some(csrf) = csrf {
            headers.insert("x-csrftoken", csrf.parse().unwrap());
        }
        handle(
            state.clone(),
            method,
            url.parse().unwrap(),
            headers,
            Bytes::from(body),
        )
        .unwrap()
    }

    fn response_cookie(response: &Response, key: &str) -> String {
        response
            .headers()
            .get_all(header::SET_COOKIE)
            .iter()
            .filter_map(|value| value.to_str().unwrap().split(';').next())
            .find_map(|pair| pair.strip_prefix(&format!("{key}=")))
            .unwrap()
            .to_owned()
    }

    async fn body(response: Response) -> Value {
        serde_json::from_slice(&to_bytes(response.into_body(), 128 * 1024).await.unwrap()).unwrap()
    }

    #[tokio::test]
    async fn auth_json_sessions_csrf_and_profile() -> Result<()> {
        let (_dir, state) = test_state()?;
        let registration = json!({
            "username":"player_one", "nickname":"MountainKnight", "email":"player@example.com",
            "password":"example-password", "password_confirm":"example-password"
        });
        let register = call(
            &state,
            Method::POST,
            "/api/auth/register/",
            "",
            None,
            registration.to_string(),
        );
        assert_eq!(register.status(), StatusCode::CREATED);
        let csrf = response_cookie(&register, "csrftoken");
        let session = response_cookie(&register, "sessionid");
        let cookies = format!("sessionid={session}; csrftoken={csrf}");
        assert_eq!(
            body(register).await,
            json!({"id":1, "username":"player_one",
            "email":"player@example.com", "profile":{"nickname":"MountainKnight", "avatar_key":"knight-1"}})
        );

        let duplicate = call(
            &state,
            Method::POST,
            "/api/auth/register/",
            "",
            None,
            registration.to_string(),
        );
        assert_eq!(duplicate.status(), StatusCode::BAD_REQUEST);
        let error = body(duplicate).await;
        for name in ["username", "nickname", "email"] {
            assert!(error["errors"][name].is_array());
        }
        assert_eq!(
            call(
                &state,
                Method::GET,
                "/api/auth/me/",
                "",
                None,
                String::new()
            )
            .status(),
            StatusCode::FORBIDDEN
        );
        assert_eq!(
            call(
                &state,
                Method::GET,
                "/api/auth/me/",
                &cookies,
                None,
                String::new()
            )
            .status(),
            StatusCode::OK
        );
        assert_eq!(
            call(
                &state,
                Method::GET,
                "/admin/",
                &cookies,
                None,
                String::new()
            )
            .status(),
            StatusCode::FORBIDDEN
        );
        assert_eq!(
            call(
                &state,
                Method::GET,
                "/api/auth/csrf/",
                &cookies,
                None,
                String::new()
            )
            .status(),
            StatusCode::NO_CONTENT
        );

        let profile =
            json!({"nickname":"NewKnight","avatar_key":"knight-3","is_staff":true}).to_string();
        let denied = call(
            &state,
            Method::PATCH,
            "/api/auth/me/",
            &cookies,
            None,
            profile.clone(),
        );
        assert_eq!(denied.status(), StatusCode::FORBIDDEN);
        let updated = call(
            &state,
            Method::PATCH,
            "/api/auth/me/",
            &cookies,
            Some(&csrf),
            profile,
        );
        assert_eq!(updated.status(), StatusCode::OK);
        assert_eq!(body(updated).await["profile"]["nickname"], "NewKnight");
        assert_eq!(
            call(
                &state,
                Method::POST,
                "/api/auth/logout/",
                &cookies,
                Some(&csrf),
                String::new()
            )
            .status(),
            StatusCode::NO_CONTENT
        );
        assert_eq!(
            call(
                &state,
                Method::GET,
                "/api/auth/me/",
                &cookies,
                None,
                String::new()
            )
            .status(),
            StatusCode::FORBIDDEN
        );

        let wrong = json!({"username":"player_one","password":"wrong-password"}).to_string();
        assert_eq!(
            call(&state, Method::POST, "/api/auth/login/", "", None, wrong).status(),
            StatusCode::BAD_REQUEST
        );
        let right = json!({"username":"player_one","password":"example-password"}).to_string();
        assert_eq!(
            call(&state, Method::POST, "/api/auth/login/", "", None, right).status(),
            StatusCode::OK
        );
        Ok(())
    }
}
