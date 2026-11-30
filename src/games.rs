use std::collections::{HashMap, HashSet};

use anyhow::{Result, ensure};
use rand::{Rng, seq::SliceRandom};
use rusqlite::{Connection, OptionalExtension, TransactionBehavior::Immediate, params};
use serde::Deserialize;

#[derive(Deserialize)]
struct Territory {
    slug: String,
    name: String,
    neighbors: Vec<String>,
}

fn capital_options(map: &[Territory]) -> Vec<[&Territory; 3]> {
    let mut options = Vec::new();
    for (i, first) in map.iter().enumerate() {
        for (j, second) in map.iter().enumerate().skip(i + 1) {
            if first.neighbors.contains(&second.slug) {
                continue;
            }
            for third in &map[j + 1..] {
                if !first.neighbors.contains(&third.slug) && !second.neighbors.contains(&third.slug)
                {
                    options.push([first, second, third]);
                }
            }
        }
    }
    options
}

fn validate_map(map: &[Territory]) -> Result<Vec<[&Territory; 3]>> {
    let count = map.len();
    ensure!(
        (9..=21).contains(&count) && count.is_multiple_of(3),
        "The number of territories must be between 9 and 21 and divisible by 3."
    );
    let by_slug: HashMap<_, _> = map
        .iter()
        .map(|territory| (&territory.slug, territory))
        .collect();
    let names: HashSet<_> = map.iter().map(|territory| &territory.name).collect();
    ensure!(
        by_slug.len() == count && names.len() == count,
        "Territory slugs and names must be unique."
    );
    for territory in map {
        let slug = &territory.slug;
        let neighbors: HashSet<_> = territory.neighbors.iter().collect();
        ensure!(
            !neighbors.contains(slug),
            "{slug} cannot be its own neighbor."
        );
        ensure!(
            neighbors.len() == territory.neighbors.len(),
            "{slug} has duplicate neighbors."
        );
        ensure!(
            neighbors.len() >= 2,
            "{slug} must have at least two neighbors."
        );
        for neighbor in neighbors {
            let other = by_slug
                .get(neighbor)
                .ok_or_else(|| anyhow::anyhow!("Unknown neighbor {neighbor}."))?;
            ensure!(
                other.neighbors.contains(slug),
                "{slug} and {neighbor} must be mutual neighbors."
            );
        }
    }
    let mut visited = HashSet::new();
    let mut pending = vec![&map[0].slug];
    while let Some(slug) = pending.pop() {
        if visited.insert(slug) {
            pending.extend(&by_slug[slug].neighbors);
        }
    }
    ensure!(
        visited.len() == count,
        "Every territory must be reachable from every other territory."
    );
    let options = capital_options(map);
    ensure!(
        !options.is_empty(),
        "The map needs three mutually nonadjacent capitals."
    );
    Ok(options)
}

pub fn status(db: &Connection, id: i64) -> Result<String> {
    db.query_row("SELECT status FROM games WHERE id=?1", [id], |row| {
        row.get(0)
    })
    .optional()?
    .ok_or_else(|| anyhow::anyhow!("Game #{id} does not exist."))
}

pub fn initialize(db: &mut Connection, game: i64, rng: &mut impl Rng) -> Result<()> {
    let map: Vec<Territory> = serde_json::from_str(include_str!("../data/map.json"))?;
    initialize_map(db, game, &map, rng)
}

fn initialize_map(
    db: &mut Connection,
    game: i64,
    map: &[Territory],
    rng: &mut impl Rng,
) -> Result<()> {
    let tx = db.transaction_with_behavior(Immediate)?;
    ensure!(
        status(&tx, game)? == "waiting",
        "Only a waiting game can be initialized."
    );
    let players = tx
        .prepare("SELECT id FROM players WHERE game_id=?1 ORDER BY id")?
        .query_map([game], |row| row.get::<_, i64>(0))?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    ensure!(
        players.len() == 3,
        "A game needs exactly 3 players to start."
    );
    let existing: bool = tx.query_row(
        "SELECT EXISTS (SELECT 1 FROM territories WHERE game_id=?1 UNION ALL
         SELECT 1 FROM capitals JOIN players ON players.id=capitals.player_id WHERE players.game_id=?1)",
        [game], |row| row.get(0),
    )?;
    ensure!(!existing, "The game already has a map or capitals.");

    let options = validate_map(map)?;
    let mut capitals = *options.choose(rng).expect("validated capital options");
    capitals.shuffle(rng);
    let mut ids = HashMap::new();
    for territory in map {
        tx.execute(
            "INSERT INTO territories (game_id, name, slug) VALUES (?1, ?2, ?3)",
            params![game, territory.name, territory.slug],
        )?;
        ids.insert(&territory.slug, tx.last_insert_rowid());
    }
    for territory in map {
        for neighbor in &territory.neighbors {
            tx.execute(
                "INSERT INTO neighbors (territory_id, neighbor_id) VALUES (?1, ?2)",
                [ids[&territory.slug], ids[neighbor]],
            )?;
        }
    }
    for (player, territory) in players.into_iter().zip(capitals) {
        let territory = ids[&territory.slug];
        tx.execute(
            "UPDATE territories SET owner_id=?1 WHERE id=?2",
            [player, territory],
        )?;
        tx.execute(
            "INSERT INTO capitals (player_id, territory_id) VALUES (?1, ?2)",
            [player, territory],
        )?;
    }
    validate_game_map(&tx, game, map)?;
    tx.execute("UPDATE games SET status='active' WHERE id=?1", [game])?;
    tx.commit()?;
    Ok(())
}

fn validate_game_map(db: &Connection, game: i64, map: &[Territory]) -> Result<()> {
    let mut query = db.prepare("SELECT id, slug, name FROM territories WHERE game_id=?1")?;
    let stored = query
        .query_map([game], |row| {
            Ok((
                row.get::<_, i64>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, String>(2)?,
            ))
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    ensure!(
        stored.len() == map.len(),
        "The territories of the game do not match the map."
    );
    let mut neighbors = db.prepare(
        "SELECT t.game_id, t.slug FROM neighbors n
        JOIN territories t ON t.id=n.neighbor_id WHERE n.territory_id=?1",
    )?;
    for (id, slug, name) in stored {
        let territory = map
            .iter()
            .find(|territory| territory.slug == slug)
            .ok_or_else(|| anyhow::anyhow!("Unexpected territory {slug}."))?;
        ensure!(territory.name == name, "{slug} has a wrong name.");
        let actual = neighbors
            .query_map([id], |row| Ok((row.get(0)?, row.get(1)?)))?
            .collect::<rusqlite::Result<HashSet<(i64, String)>>>()?;
        let expected = territory
            .neighbors
            .iter()
            .map(|slug| (game, slug.clone()))
            .collect();
        ensure!(actual == expected, "{slug} has wrong neighbors.");
    }
    Ok(())
}

pub fn add_player(
    db: &mut Connection,
    game: i64,
    user: i64,
    color: &str,
    score: i64,
) -> Result<()> {
    let tx = db.transaction_with_behavior(Immediate)?;
    ensure!(
        status(&tx, game)? == "waiting",
        "Players can join only a waiting game."
    );
    let count: i64 = tx.query_row(
        "SELECT count(*) FROM players WHERE game_id=?1",
        [game],
        |row| row.get(0),
    )?;
    ensure!(count < 3, "A game can have at most 3 players.");
    tx.execute(
        "INSERT INTO players (game_id, user_id, color, score) VALUES (?1, ?2, ?3, ?4)",
        params![game, user, color, score],
    )?;
    tx.commit()?;
    Ok(())
}

pub fn remove_player(db: &mut Connection, player: i64) -> Result<()> {
    let tx = db.transaction_with_behavior(Immediate)?;
    let game: i64 = tx.query_row("SELECT game_id FROM players WHERE id=?1", [player], |row| {
        row.get(0)
    })?;
    ensure!(
        status(&tx, game)? == "waiting",
        "Players can leave only a waiting game."
    );
    tx.execute("DELETE FROM players WHERE id=?1", [player])?;
    tx.commit()?;
    Ok(())
}

pub fn complete_game(db: &Connection, game: i64) -> Result<()> {
    ensure!(
        db.execute(
            "UPDATE games SET status='completed' WHERE id=?1 AND status='active'",
            [game]
        )? == 1,
        "Only an active game can be completed."
    );
    Ok(())
}

pub fn create_round(db: &mut Connection, game: i64, kind: &str) -> Result<()> {
    let tx = db.transaction_with_behavior(Immediate)?;
    ensure!(
        status(&tx, game)? == "active",
        "Rounds can be created only in an active game."
    );
    let current = tx
        .query_row(
            "SELECT number, status FROM rounds WHERE game_id=?1 ORDER BY number DESC LIMIT 1",
            [game],
            |row| Ok((row.get::<_, i64>(0)?, row.get::<_, String>(1)?)),
        )
        .optional()?;
    let number = match current {
        Some((number, status)) if status == "completed" => number
            .checked_add(1)
            .ok_or_else(|| anyhow::anyhow!("Round number is too large."))?,
        Some(_) => anyhow::bail!("The current round is not completed yet."),
        None => 1,
    };
    tx.execute(
        "INSERT INTO rounds (game_id, number, type) VALUES (?1, ?2, ?3)",
        params![game, number, kind],
    )?;
    tx.commit()?;
    Ok(())
}

pub fn start_round(db: &Connection, round: i64) -> Result<()> {
    ensure!(
        db.execute(
            "UPDATE rounds SET status='active' WHERE id=?1 AND status='pending'",
            [round]
        )? == 1,
        "Only a pending round can be started."
    );
    Ok(())
}

pub fn complete_round(db: &mut Connection, round: i64, winner: i64) -> Result<()> {
    let tx = db.transaction_with_behavior(Immediate)?;
    let (game, status): (i64, String) = tx.query_row(
        "SELECT game_id, status FROM rounds WHERE id=?1",
        [round],
        |row| Ok((row.get(0)?, row.get(1)?)),
    )?;
    ensure!(status == "active", "Only an active round can be completed.");
    let valid: bool = tx.query_row(
        "SELECT EXISTS (SELECT 1 FROM players WHERE game_id=?1 AND id=?2)",
        [game, winner],
        |row| row.get(0),
    )?;
    ensure!(valid, "The winner must be a player from the same game.");
    tx.execute("UPDATE rounds SET status='completed', winner_id=?1, completed_at=CURRENT_TIMESTAMP WHERE id=?2",
        [winner, round])?;
    tx.commit()?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use rand::{SeedableRng, rngs::StdRng};

    fn waiting_game(db: &mut Connection) -> Result<()> {
        crate::db::prepare(db)?;
        db.execute("INSERT INTO games DEFAULT VALUES", [])?;
        for (i, color) in ["red", "green", "blue"].into_iter().enumerate() {
            db.execute(
                "INSERT INTO users (username, email, password) VALUES (?1, ?2, '')",
                params![color, format!("{color}@example.com")],
            )?;
            add_player(db, 1, i as i64 + 1, color, i as i64 * 10)?;
        }
        Ok(())
    }

    #[test]
    fn map_validation_and_capital_choices() -> Result<()> {
        let mut map: Vec<Territory> = serde_json::from_str(include_str!("../data/map.json"))?;
        let options = validate_map(&map)?;
        assert_eq!(map.len(), 12);
        assert!(
            options
                .iter()
                .all(|[a, b, c]| !a.neighbors.contains(&b.slug)
                    && !b.neighbors.contains(&c.slug)
                    && !a.neighbors.contains(&c.slug))
        );
        let slug = map[0].slug.clone();
        map[0].neighbors.push(slug);
        assert!(validate_map(&map).is_err());
        Ok(())
    }

    #[test]
    fn initialization_and_round_lifecycle() -> Result<()> {
        let mut db = Connection::open_in_memory()?;
        waiting_game(&mut db)?;
        db.execute("INSERT INTO games DEFAULT VALUES", [])?;
        assert!(initialize(&mut db, 2, &mut StdRng::seed_from_u64(20)).is_err());
        assert!(create_round(&mut db, 1, "battle").is_err());
        initialize(&mut db, 1, &mut StdRng::seed_from_u64(20))?;
        assert_eq!(status(&db, 1)?, "active");
        assert_eq!(status(&db, 2)?, "waiting");
        assert!(initialize(&mut db, 1, &mut rand::thread_rng()).is_err());
        assert!(remove_player(&mut db, 1).is_err());
        assert!(add_player(&mut db, 1, 1, "blue", 0).is_err());
        assert_eq!(
            db.query_row(
                "SELECT count(*) FROM territories WHERE game_id=1 AND score=0",
                [],
                |r| r.get::<_, i64>(0)
            )?,
            12
        );
        assert_eq!(
            db.query_row(
                "SELECT count(*) FROM territories WHERE game_id=2",
                [],
                |r| r.get::<_, i64>(0)
            )?,
            0
        );
        assert_eq!(
            db.query_row(
                "SELECT count(*) FROM territories WHERE owner_id IS NULL",
                [],
                |r| r.get::<_, i64>(0)
            )?,
            9
        );
        assert_eq!(
            db.query_row("SELECT sum(score) FROM players", [], |r| r.get::<_, i64>(0))?,
            30
        );
        assert_eq!(db.query_row("SELECT count(*) FROM capitals c JOIN territories t ON c.territory_id=t.id WHERE t.owner_id=c.player_id AND c.health=3",
            [], |r| r.get::<_, i64>(0))?, 3);
        assert_eq!(
            db.query_row(
                "SELECT count(*) FROM neighbors n JOIN capitals a ON a.territory_id=n.territory_id
            JOIN capitals b ON b.territory_id=n.neighbor_id",
                [],
                |r| r.get::<_, i64>(0)
            )?,
            0
        );
        assert_eq!(
            db.query_row("SELECT count(*) FROM rounds", [], |r| r.get::<_, i64>(0))?,
            0
        );

        add_player(&mut db, 2, 1, "red", 0)?;
        create_round(&mut db, 1, "battle")?;
        assert!(create_round(&mut db, 1, "bonus").is_err());
        assert!(complete_round(&mut db, 1, 1).is_err());
        start_round(&db, 1)?;
        assert!(start_round(&db, 1).is_err());
        assert!(complete_round(&mut db, 1, 4).is_err());
        complete_round(&mut db, 1, 1)?;
        create_round(&mut db, 1, "bonus")?;
        assert!(db.query_row(
            "SELECT completed_at IS NOT NULL FROM rounds WHERE id=1 AND winner_id=1",
            [],
            |r| r.get::<_, bool>(0)
        )?);
        assert_eq!(
            db.query_row("SELECT number FROM rounds WHERE id=2", [], |r| r
                .get::<_, i64>(0))?,
            2
        );
        complete_game(&db, 1)?;
        assert!(complete_game(&db, 1).is_err());
        assert!(create_round(&mut db, 1, "city_capture").is_err());
        Ok(())
    }

    #[test]
    fn initialization_rolls_back_when_a_capital_fails() -> Result<()> {
        let mut db = Connection::open_in_memory()?;
        waiting_game(&mut db)?;
        db.execute_batch(
            "CREATE TRIGGER simulate_failure BEFORE INSERT ON capitals
            WHEN NEW.player_id=2 BEGIN SELECT RAISE(ABORT, 'simulated failure'); END;",
        )?;
        assert!(initialize(&mut db, 1, &mut rand::thread_rng()).is_err());
        assert_eq!(status(&db, 1)?, "waiting");
        assert_eq!(
            db.query_row(
                "SELECT (SELECT count(*) FROM territories) + (SELECT count(*) FROM capitals)
            + (SELECT count(*) FROM neighbors)",
                [],
                |r| r.get::<_, i64>(0)
            )?,
            0
        );
        Ok(())
    }

    #[test]
    fn simultaneous_initializations_create_one_map() -> Result<()> {
        let folder = tempfile::tempdir()?;
        let path = folder.path().join("game.sqlite3");
        let mut db = crate::db::open(&path)?;
        waiting_game(&mut db)?;
        let barrier = std::sync::Barrier::new(2);
        let succeeded = std::thread::scope(|scope| {
            let starts: Vec<_> = (0..2)
                .map(|seed| {
                    scope.spawn({
                        let (path, barrier) = (&path, &barrier);
                        move || {
                            let mut db = crate::db::open(path).unwrap();
                            barrier.wait();
                            initialize(&mut db, 1, &mut StdRng::seed_from_u64(seed)).is_ok()
                        }
                    })
                })
                .collect();
            starts
                .into_iter()
                .map(|start| usize::from(start.join().unwrap()))
                .sum::<usize>()
        });
        assert_eq!(succeeded, 1);
        assert_eq!(
            db.query_row("SELECT count(*) FROM territories", [], |r| r
                .get::<_, i64>(0))?,
            12
        );
        Ok(())
    }
}
