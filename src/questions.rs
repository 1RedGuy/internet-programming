use anyhow::{Result, ensure};
use rusqlite::{Connection, TransactionBehavior::Immediate, params};
use serde::Deserialize;

#[derive(Deserialize)]
struct FixtureRow {
    pk: i64,
    #[serde(flatten)]
    record: FixtureRecord,
}

#[derive(Deserialize)]
#[serde(tag = "model", content = "fields")]
enum FixtureRecord {
    #[serde(rename = "questions.category")]
    Category { name: String },
    #[serde(rename = "questions.choicequestion")]
    Choice { category: i64, text: String },
    #[serde(rename = "questions.numericquestion")]
    Numeric {
        category: i64,
        text: String,
        correct_answer: i32,
    },
    #[serde(rename = "questions.answeroption")]
    Option {
        question: i64,
        text: String,
        is_correct: bool,
    },
}

pub fn seed(db: &mut Connection) -> Result<()> {
    let fixture: Vec<FixtureRow> =
        serde_json::from_str(include_str!("../data/question_bank.json"))?;
    let tx = db.transaction_with_behavior(Immediate)?;
    let occupied: bool = tx.query_row("SELECT EXISTS (SELECT 1 FROM categories)", [], |row| {
        row.get(0)
    })?;
    ensure!(!occupied, "The question bank already contains categories.");
    for row in fixture {
        let id = row.pk;
        match row.record {
            FixtureRecord::Category { name } => {
                tx.execute(
                    "INSERT INTO categories (id, name) VALUES (?1, ?2)",
                    params![id, name],
                )?;
            }
            FixtureRecord::Choice { category, text } => {
                tx.execute(
                    "INSERT INTO choice_questions (id, category_id, text) VALUES (?1, ?2, ?3)",
                    params![id, category, text],
                )?;
            }
            FixtureRecord::Numeric {
                category,
                text,
                correct_answer,
            } => {
                tx.execute("INSERT INTO numeric_questions (id, category_id, text, correct_answer) VALUES (?1, ?2, ?3, ?4)",
                    params![id, category, text, correct_answer])?;
            }
            FixtureRecord::Option {
                question,
                text,
                is_correct,
            } => {
                tx.execute("INSERT INTO answer_options (id, question_id, text, is_correct) VALUES (?1, ?2, ?3, ?4)",
                    params![id, question, text, is_correct])?;
            }
        }
    }
    let invalid: bool = tx.query_row(
        "SELECT EXISTS (
        SELECT q.id FROM choice_questions q LEFT JOIN answer_options a ON a.question_id=q.id
        GROUP BY q.id HAVING count(a.id)<>4 OR sum(a.is_correct)<>1
    )",
        [],
        |row| row.get(0),
    )?;
    ensure!(
        !invalid,
        "Each choice question must have four options and exactly one correct answer."
    );
    tx.commit()?;
    Ok(())
}

pub fn save_choice(
    db: &mut Connection,
    id: Option<i64>,
    category: i64,
    text: &str,
    options: [&str; 4],
    correct: usize,
) -> Result<()> {
    ensure!(
        (1..=4).contains(&correct),
        "Select exactly one correct answer."
    );
    for (index, option) in options.iter().enumerate() {
        ensure!(
            (1..=255).contains(&option.chars().count()),
            "Answer {} must be 1 to 255 characters.",
            index + 1
        );
    }
    let tx = db.transaction_with_behavior(Immediate)?;
    let id = if let Some(id) = id {
        ensure!(
            tx.execute(
                "UPDATE choice_questions SET category_id=?1, text=?2 WHERE id=?3",
                params![category, text, id]
            )? == 1,
            "Choice question was not found."
        );
        tx.execute("DELETE FROM answer_options WHERE question_id=?1", [id])?;
        id
    } else {
        tx.execute(
            "INSERT INTO choice_questions (category_id, text) VALUES (?1, ?2)",
            params![category, text],
        )?;
        tx.last_insert_rowid()
    };
    for (index, option) in options.into_iter().enumerate() {
        tx.execute(
            "INSERT INTO answer_options (question_id, text, is_correct) VALUES (?1, ?2, ?3)",
            params![id, option, index + 1 == correct],
        )?;
    }
    tx.commit()?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fixture_integrity_and_question_edits() -> Result<()> {
        let mut db = Connection::open_in_memory()?;
        db.pragma_update(None, "foreign_keys", true)?;
        crate::db::prepare(&db)?;
        seed(&mut db)?;
        for (table, count) in [
            ("categories", 6),
            ("choice_questions", 12),
            ("numeric_questions", 12),
            ("answer_options", 48),
        ] {
            assert_eq!(
                db.query_row(&format!("SELECT count(*) FROM {table}"), [], |row| row
                    .get::<_, i64>(0))?,
                count
            );
        }
        assert!(seed(&mut db).is_err());
        assert!(db.execute("DELETE FROM categories WHERE id=1", []).is_err());

        assert!(
            save_choice(
                &mut db,
                Some(1),
                1,
                "Updated",
                ["One", "Two", "", "Four"],
                2
            )
            .is_err()
        );
        save_choice(
            &mut db,
            Some(1),
            1,
            "Updated",
            ["One", "Two", "Three", "Four"],
            2,
        )?;
        let correct: String = db.query_row(
            "SELECT text FROM answer_options WHERE question_id=1 AND is_correct=1",
            [],
            |row| row.get(0),
        )?;
        assert_eq!(correct, "Two");
        db.execute("DELETE FROM choice_questions WHERE id=1", [])?;
        assert_eq!(
            db.query_row(
                "SELECT count(*) FROM answer_options WHERE question_id=1",
                [],
                |r| r.get::<_, i64>(0)
            )?,
            0
        );
        Ok(())
    }
}
