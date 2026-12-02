//! Bonus questions: loading, answer validation (pure) and saving.

use std::collections::{HashMap, HashSet};

use sqlx::SqlitePool;

use crate::time_util::now;

#[derive(Debug, Clone)]
pub struct Question {
    pub id: i64,
    pub code: Option<String>,
    pub question: String,
    pub kind: String,
    pub rule: String,
    pub points: f64,
    pub points_near: Option<f64>,
    pub margin: Option<i64>,
    pub closes_at: i64,
    /// `None` for pre-tournament questions, otherwise the round of a round bonus.
    pub round: Option<i64>,
}

impl Question {
    /// Pre-tournament questions also close with the tournament deadline (or
    /// a manual lock); round bonus questions only by their own time.
    pub fn is_open_at(&self, ts: i64, tournament_open: bool) -> bool {
        ts < self.closes_at && (self.round.is_some() || tournament_open)
    }
}

/// Pre-tournament questions (`round IS NULL`), in display order.
pub async fn pre_tournament_questions(
    db: &SqlitePool,
    tournament_id: i64,
) -> Result<Vec<Question>, sqlx::Error> {
    sqlx::query_as!(
        Question,
        r#"SELECT id AS "id!", code, question, kind, rule, points, points_near, margin, closes_at, round
           FROM bonus_questions
           WHERE tournament_id = ? AND round IS NULL
           ORDER BY sort_order, id"#,
        tournament_id
    )
    .fetch_all(db)
    .await
}

/// All questions: pre-tournament first, then the round bonuses by round.
pub async fn all_questions(
    db: &SqlitePool,
    tournament_id: i64,
) -> Result<Vec<Question>, sqlx::Error> {
    sqlx::query_as!(
        Question,
        r#"SELECT id AS "id!", code, question, kind, rule, points, points_near, margin, closes_at, round
           FROM bonus_questions
           WHERE tournament_id = ?
           ORDER BY round IS NOT NULL, round, sort_order, id"#,
        tournament_id
    )
    .fetch_all(db)
    .await
}

/// The user's answers, keyed by question id.
pub async fn answers(
    db: &SqlitePool,
    tournament_id: i64,
    user_id: i64,
) -> Result<HashMap<i64, String>, sqlx::Error> {
    let rows = sqlx::query!(
        "SELECT a.question_id, a.answer FROM bonus_answers a
         JOIN bonus_questions q ON q.id = a.question_id
         WHERE q.tournament_id = ? AND a.user_id = ?",
        tournament_id,
        user_id
    )
    .fetch_all(db)
    .await?;
    Ok(rows
        .into_iter()
        .map(|r| (r.question_id, r.answer))
        .collect())
}

/// Finishes that cannot be checked out with three darts.
pub const IMPOSSIBLE_FINISHES: [i64; 7] = [159, 162, 163, 165, 166, 168, 169];

/// The raw form input for one question.
#[derive(Debug, Default, Clone)]
pub struct RawAnswer {
    pub first: String,
    pub second: String,
}

/// Validate one answer and encode it for storage. `Ok(None)` means the
/// question was left empty. Messages are Dutch.
pub fn encode_answer(
    question: &Question,
    raw: &RawAnswer,
    valid_players: &HashSet<i64>,
) -> Result<Option<String>, String> {
    let first = raw.first.trim();
    let second = raw.second.trim();
    let player = |value: &str| -> Result<i64, String> {
        value
            .parse::<i64>()
            .ok()
            .filter(|id| valid_players.contains(id))
            .ok_or_else(|| format!("{}: kies een speler uit de lijst.", question.question))
    };
    match question.kind.as_str() {
        "player" => {
            if first.is_empty() {
                return Ok(None);
            }
            Ok(Some(player(first)?.to_string()))
        }
        "two_players" => {
            if first.is_empty() && second.is_empty() {
                return Ok(None);
            }
            if first.is_empty() || second.is_empty() {
                return Err(format!("{}: kies twee spelers.", question.question));
            }
            let (a, b) = (player(first)?, player(second)?);
            if a == b {
                return Err(format!(
                    "{}: kies twee verschillende spelers.",
                    question.question
                ));
            }
            let (low, high) = if a < b { (a, b) } else { (b, a) };
            Ok(Some(format!("{low},{high}")))
        }
        "number" => {
            if first.is_empty() {
                return Ok(None);
            }
            let Ok(n) = first.parse::<i64>() else {
                return Err(format!("{}: vul een heel getal in.", question.question));
            };
            if question.code.as_deref() == Some("highest_finish") {
                if !(2..=170).contains(&n) || IMPOSSIBLE_FINISHES.contains(&n) {
                    return Err(format!(
                        "{}: {n} is geen mogelijke uitgooi (2 t/m 170).",
                        question.question
                    ));
                }
            } else if !(0..=100_000).contains(&n) {
                return Err(format!(
                    "{}: vul een getal tussen 0 en 100.000 in.",
                    question.question
                ));
            }
            Ok(Some(n.to_string()))
        }
        "yes_no" => match first {
            "" => Ok(None),
            "yes" | "no" => Ok(Some(first.to_owned())),
            _ => Err(format!("{}: kies ja of nee.", question.question)),
        },
        _ => Err(format!("{}: onbekend vraagtype.", question.question)),
    }
}

/// Store the answers for the open questions. `None` removes an answer.
pub async fn save(
    db: &SqlitePool,
    user_id: i64,
    answers: &[(i64, Option<String>)],
) -> Result<(), sqlx::Error> {
    let updated_at = now();
    let mut tx = db.begin().await?;
    for (question_id, answer) in answers {
        match answer {
            Some(answer) => {
                sqlx::query!(
                    "INSERT INTO bonus_answers (question_id, user_id, answer, updated_at)
                     VALUES (?, ?, ?, ?)
                     ON CONFLICT (question_id, user_id)
                     DO UPDATE SET answer = excluded.answer, updated_at = excluded.updated_at",
                    question_id,
                    user_id,
                    answer,
                    updated_at
                )
                .execute(&mut *tx)
                .await?;
            }
            None => {
                sqlx::query!(
                    "DELETE FROM bonus_answers WHERE question_id = ? AND user_id = ?",
                    question_id,
                    user_id
                )
                .execute(&mut *tx)
                .await?;
            }
        }
    }
    tx.commit().await
}

#[cfg(test)]
mod tests {
    use super::*;

    fn question(kind: &str, code: &str) -> Question {
        Question {
            id: 1,
            code: Some(code.to_owned()),
            question: "Vraag".to_owned(),
            kind: kind.to_owned(),
            rule: "exact".to_owned(),
            points: 10.0,
            points_near: None,
            margin: None,
            closes_at: 100,
            round: None,
        }
    }

    fn raw(first: &str, second: &str) -> RawAnswer {
        RawAnswer {
            first: first.to_owned(),
            second: second.to_owned(),
        }
    }

    fn players() -> HashSet<i64> {
        HashSet::from([1, 2, 3])
    }

    #[test]
    fn round_questions_ignore_the_tournament_deadline() {
        let pre = question("player", "champion");
        assert!(pre.is_open_at(99, true));
        assert!(!pre.is_open_at(99, false));
        assert!(!pre.is_open_at(100, true));
        let round = Question {
            round: Some(2),
            ..question("number", "round")
        };
        assert!(round.is_open_at(99, false));
        assert!(!round.is_open_at(100, false));
    }

    #[test]
    fn player_answers() {
        let q = question("player", "champion");
        assert_eq!(
            encode_answer(&q, &raw("2", ""), &players()),
            Ok(Some("2".into()))
        );
        assert_eq!(encode_answer(&q, &raw("", ""), &players()), Ok(None));
        assert!(encode_answer(&q, &raw("99", ""), &players()).is_err());
        assert!(encode_answer(&q, &raw("abc", ""), &players()).is_err());
    }

    #[test]
    fn two_players_are_sorted_and_distinct() {
        let q = question("two_players", "finalists");
        assert_eq!(
            encode_answer(&q, &raw("3", "1"), &players()),
            Ok(Some("1,3".into()))
        );
        assert!(encode_answer(&q, &raw("1", "1"), &players()).is_err());
        assert!(encode_answer(&q, &raw("1", ""), &players()).is_err());
        assert_eq!(encode_answer(&q, &raw("", ""), &players()), Ok(None));
    }

    #[test]
    fn numbers_and_finishes() {
        let total = question("number", "total_180s");
        assert_eq!(
            encode_answer(&total, &raw("1050", ""), &players()),
            Ok(Some("1050".into()))
        );
        assert!(encode_answer(&total, &raw("-1", ""), &players()).is_err());
        assert!(encode_answer(&total, &raw("12.5", ""), &players()).is_err());
        let finish = question("number", "highest_finish");
        assert_eq!(
            encode_answer(&finish, &raw("170", ""), &players()),
            Ok(Some("170".into()))
        );
        assert!(encode_answer(&finish, &raw("169", ""), &players()).is_err());
        assert!(encode_answer(&finish, &raw("171", ""), &players()).is_err());
    }

    #[test]
    fn yes_no() {
        let q = question("yes_no", "nine_darter");
        assert_eq!(
            encode_answer(&q, &raw("yes", ""), &players()),
            Ok(Some("yes".into()))
        );
        assert_eq!(encode_answer(&q, &raw("", ""), &players()), Ok(None));
        assert!(encode_answer(&q, &raw("misschien", ""), &players()).is_err());
    }
}
