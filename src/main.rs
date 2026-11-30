mod accounts;
mod admin;
mod db;
mod games;
mod pages;
mod questions;
mod web;

use std::{
    io::{self, Write},
    net::SocketAddr,
    path::PathBuf,
};

use anyhow::{Context, Result, ensure};
use clap::{Parser, Subcommand};

#[derive(Parser)]
#[command(about = "Quiz Conquest")]
struct Args {
    #[arg(long, global = true, default_value = "quiz-conquest.sqlite3")]
    db: PathBuf,
    #[command(subcommand)]
    command: Option<Command>,
}

#[derive(Subcommand)]
enum Command {
    /// Serve the web app, admin tools, and JSON API
    Serve {
        #[arg(long, default_value = "127.0.0.1:8000")]
        bind: SocketAddr,
        /// Require HTTPS for session and CSRF cookies
        #[arg(long)]
        secure_cookies: bool,
    },
    /// Load the bundled Bulgarian question bank into an empty bank
    SeedQuestions,
    /// Create a site administrator
    CreateAdmin {
        #[arg(long)]
        username: String,
        #[arg(long)]
        email: String,
        #[arg(long)]
        nickname: String,
    },
    /// Import project records from a Django SQLite database
    ImportDjango { source: PathBuf },
}

#[tokio::main]
async fn main() -> Result<()> {
    let args = Args::parse();
    let importing = if let Some(Command::ImportDjango { source }) = &args.command {
        source
            .metadata()
            .context("could not open the Django database")?;
        true
    } else {
        false
    };
    let mut db = db::open(&args.db)?;
    if !importing {
        db::prepare(&db)?;
    }
    match args.command.unwrap_or(Command::Serve {
        bind: ([127, 0, 0, 1], 8000).into(),
        secure_cookies: false,
    }) {
        Command::Serve {
            bind,
            secure_cookies,
        } => {
            ensure!(
                db.path().is_some_and(|path| !path.is_empty()),
                "The server needs a file-backed database."
            );
            drop(db);
            let listener = tokio::net::TcpListener::bind(bind).await?;
            println!("Quiz Conquest listening on {}", listener.local_addr()?);
            axum::serve(listener, web::router(args.db, secure_cookies)).await?;
        }
        Command::SeedQuestions => {
            questions::seed(&mut db)?;
            println!("Loaded the Bulgarian question bank.");
        }
        Command::CreateAdmin {
            username,
            email,
            nickname,
        } => {
            let password = prompt_password("Password")?;
            let confirmation = prompt_password("Confirm password")?;
            accounts::register(
                &mut db,
                &accounts::Fields::from([
                    ("username".into(), username),
                    ("email".into(), email),
                    ("nickname".into(), nickname),
                    ("password".into(), password),
                    ("password_confirm".into(), confirmation),
                ]),
                true,
            )?;
            println!("Administrator created.");
        }
        Command::ImportDjango { source } => {
            db::import_django(&mut db, &source)?;
            println!("Imported the Django database.");
        }
    }
    Ok(())
}

fn prompt_password(label: &str) -> Result<String> {
    if std::io::IsTerminal::is_terminal(&io::stdin()) {
        return Ok(rpassword::prompt_password(format!("{label}: "))?);
    }
    eprint!("{label}: ");
    io::stderr().flush()?;
    let mut password = String::new();
    ensure!(
        io::stdin().read_line(&mut password)? > 0,
        "Missing password on standard input."
    );
    Ok(password.trim_end_matches(['\n', '\r']).to_owned())
}
