use std::{path::Path, time::Duration};

use anyhow::{Context, Result, ensure};
use rusqlite::{Connection, OpenFlags, TransactionBehavior::Immediate};

pub fn open(path: &Path) -> Result<Connection> {
    let db = Connection::open_with_flags(
        path,
        OpenFlags::SQLITE_OPEN_READ_WRITE
            | OpenFlags::SQLITE_OPEN_CREATE
            | OpenFlags::SQLITE_OPEN_URI,
    )?;
    db.busy_timeout(Duration::from_secs(5))?;
    db.pragma_update(None, "foreign_keys", true)?;
    Ok(db)
}

pub fn prepare(db: &Connection) -> Result<()> {
    db.execute_batch(include_str!("schema.sql"))?;
    Ok(())
}

pub fn import_django(db: &mut Connection, path: &Path) -> Result<()> {
    let source = path
        .canonicalize()
        .context("could not open the Django database")?;
    if let Some(destination) = db
        .path()
        .and_then(|path| Path::new(path).canonicalize().ok())
    {
        ensure!(source != destination, "use a separate destination database");
        #[cfg(unix)]
        {
            use std::os::unix::fs::MetadataExt;
            let original = source.metadata()?;
            let destination = destination.metadata()?;
            ensure!(
                original.dev() != destination.dev() || original.ino() != destination.ino(),
                "use a separate destination database"
            );
        }
    }
    prepare(db)?;

    let source_uri = format!(
        "file:{}?mode=ro",
        source
            .to_str()
            .context("database path must be UTF-8")?
            .replace('%', "%25")
            .replace('?', "%3F")
            .replace('#', "%23")
    );
    db.execute("ATTACH DATABASE ?1 AS legacy", [source_uri])?;
    let result = (|| {
        let tx = db.transaction_with_behavior(Immediate)?;
        let occupied: bool = tx.query_row(
            "SELECT EXISTS (SELECT 1 FROM users UNION ALL SELECT 1 FROM games
                            UNION ALL SELECT 1 FROM categories)",
            [],
            |row| row.get(0),
        )?;
        ensure!(!occupied, "the destination already contains project data");
        tx.execute_batch(include_str!("import_django.sql"))?;
        tx.commit()?;
        Ok(())
    })();
    let detach = db.execute_batch("DETACH DATABASE legacy");
    result.and_then(|()| Ok(detach?))
}
