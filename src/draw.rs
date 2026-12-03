//! Importing the draw (loting) from CSV and building the knock-out tree.
//!
//! CSV format, `;`-separated, header row optional:
//!
//! ```text
//! ronde;slot;speler1;seed1;speler2;seed2;start_at[;land1;land2]
//! 1;1;Luke Littler;1;Ryan Meikle;;2026-12-11 19:00;ENG;ENG
//! ```
//!
//! * `ronde` must be 1; later rounds are created empty.
//! * `seed` is a number (seeded player), empty (unseeded with a Tour Card,
//!   category E) or the letter E or F to set the category of an unseeded
//!   player directly (F = qualifiers and debutants).
//! * `start_at` is GMT (= UTC in December), `YYYY-MM-DD HH:MM`, may be empty.
//!
//! Error messages are Dutch because they are shown to the admin.

use std::collections::HashSet;

use sqlx::SqlitePool;

use crate::time_util::{now, parse_utc};

/// Sets per match by round: last 128 .. final.
pub const BEST_OF: [i64; 7] = [5, 5, 7, 7, 9, 11, 13];

pub const ROUND_NAMES: [&str; 7] = [
    "Ronde 1",
    "Ronde 2",
    "Ronde 3",
    "Ronde 4",
    "Kwartfinale",
    "Halve finale",
    "Finale",
];

pub fn round_name(round: i64) -> &'static str {
    usize::try_from(round - 1)
        .ok()
        .and_then(|i| ROUND_NAMES.get(i))
        .copied()
        .unwrap_or("?")
}

#[derive(Debug, Clone, PartialEq)]
pub struct DrawPlayer {
    pub name: String,
    pub seed: Option<i64>,
    pub category: char,
    pub country: Option<String>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct DrawMatch {
    pub slot: i64,
    pub player1: DrawPlayer,
    pub player2: DrawPlayer,
    pub start_at: Option<i64>,
}

/// Default category from the seed: A = 1–8, B = 9–16, C = 17–24, D = 25–32,
/// E = the rest (unseeded).
pub fn category_for_seed(seed: i64) -> char {
    match seed {
        1..=8 => 'A',
        9..=16 => 'B',
        17..=24 => 'C',
        25..=32 => 'D',
        _ => 'E',
    }
}

fn parse_player(
    line: usize,
    name: &str,
    seed: &str,
    country: Option<&str>,
) -> Result<DrawPlayer, String> {
    let name = name.trim();
    if name.is_empty() {
        return Err(format!("Regel {line}: spelernaam ontbreekt."));
    }
    if name.chars().count() > 60 {
        return Err(format!("Regel {line}: spelernaam is te lang."));
    }
    let seed = seed.trim();
    let (seed, category) = match seed {
        "" | "E" | "e" => (None, 'E'),
        "F" | "f" => (None, 'F'),
        "D" | "d" => {
            return Err(format!(
                "Regel {line}: categorie D is voor reekshoofden 25–32; laat de seed leeg of gebruik E voor ongeplaatst, F voor kwalificanten."
            ));
        }
        number => match number.parse::<i64>() {
            Ok(n) if (1..=128).contains(&n) => (Some(n), category_for_seed(n)),
            _ => {
                return Err(format!(
                    "Regel {line}: ongeldige seed \"{number}\" (gebruik 1–128, leeg, E of F)."
                ));
            }
        },
    };
    let country = country
        .map(str::trim)
        .filter(|c| !c.is_empty())
        .map(|c| c.chars().take(40).collect());
    Ok(DrawPlayer {
        name: name.to_owned(),
        seed,
        category,
        country,
    })
}

/// A draw that ships with the binary, loaded with one button in Beheer.
pub struct BuiltinDraw {
    pub slug: &'static str,
    pub name: &'static str,
    pub csv: &'static str,
}

/// The PDC World Championship 2026/27 (128 players, Alexandra Palace).
pub const BUILTIN: &[BuiltinDraw] = &[BuiltinDraw {
    slug: "wk-2026-27",
    name: "PDC WK 2026/27",
    csv: include_str!("../draws/wk-2026-27.csv"),
}];

pub fn builtin(slug: &str) -> Option<&'static BuiltinDraw> {
    BUILTIN.iter().find(|d| d.slug == slug)
}

/// Parse and validate the draw. Returns all problems at once.
pub fn parse_csv(input: &str) -> Result<Vec<DrawMatch>, Vec<String>> {
    let mut reader = csv::ReaderBuilder::new()
        .delimiter(b';')
        .has_headers(false)
        .flexible(true)
        .trim(csv::Trim::All)
        .from_reader(input.as_bytes());

    let mut matches = Vec::new();
    let mut errors = Vec::new();
    for (index, record) in reader.records().enumerate() {
        let line = index + 1;
        let record = match record {
            Ok(r) => r,
            Err(e) => {
                errors.push(format!("Regel {line}: kan niet gelezen worden ({e})."));
                continue;
            }
        };
        let field = |i: usize| record.get(i).unwrap_or("");
        if record.iter().all(str::is_empty) {
            continue;
        }
        if line == 1 && field(0).eq_ignore_ascii_case("ronde") {
            continue;
        }
        if record.len() < 6 {
            errors.push(format!(
                "Regel {line}: verwacht minimaal 6 velden (ronde;slot;speler1;seed1;speler2;seed2)."
            ));
            continue;
        }
        if field(0) != "1" {
            errors.push(format!(
                "Regel {line}: alleen ronde 1 kan geïmporteerd worden."
            ));
            continue;
        }
        let Ok(slot) = field(1).parse::<i64>() else {
            errors.push(format!("Regel {line}: ongeldig slot \"{}\".", field(1)));
            continue;
        };
        let start_at = match field(6) {
            "" => None,
            text => match parse_utc(text) {
                Some(ts) => Some(ts),
                None => {
                    errors.push(format!(
                        "Regel {line}: ongeldige starttijd \"{text}\" (gebruik JJJJ-MM-DD UU:MM)."
                    ));
                    continue;
                }
            },
        };
        let player1 = parse_player(line, field(2), field(3), record.get(7));
        let player2 = parse_player(line, field(4), field(5), record.get(8));
        match (player1, player2) {
            (Ok(player1), Ok(player2)) => matches.push(DrawMatch {
                slot,
                player1,
                player2,
                start_at,
            }),
            (p1, p2) => errors.extend([p1.err(), p2.err()].into_iter().flatten()),
        }
    }

    if errors.is_empty() {
        validate(&mut matches, &mut errors);
    }
    if errors.is_empty() {
        Ok(matches)
    } else {
        Err(errors)
    }
}

fn validate(matches: &mut [DrawMatch], errors: &mut Vec<String>) {
    matches.sort_by_key(|m| m.slot);
    let n = matches.len();
    if n < 2 || !n.is_power_of_two() || n > 64 {
        errors.push(format!(
            "Er staan {n} partijen in de loting; verwacht 64 (of een andere macht van 2, maximaal 64)."
        ));
        return;
    }
    for (expected, m) in (1_i64..).zip(matches.iter()) {
        if m.slot != expected {
            errors.push(format!(
                "Slots moeten 1 t/m {n} zijn zonder gaten of dubbele; slot {expected} ontbreekt of is dubbel."
            ));
            return;
        }
    }
    let mut names = HashSet::new();
    let mut seeds = HashSet::new();
    for p in matches.iter().flat_map(|m| [&m.player1, &m.player2]) {
        if !names.insert(p.name.to_lowercase()) {
            errors.push(format!("{} staat meer dan één keer in de loting.", p.name));
        }
        if let Some(seed) = p.seed
            && !seeds.insert(seed)
        {
            errors.push(format!("Seed {seed} komt meer dan één keer voor."));
        }
    }
}

#[derive(Debug, thiserror::Error)]
pub enum ImportError {
    #[error("draw already imported")]
    AlreadyImported,
    #[error("teams already picked")]
    TeamsPicked,
    #[error("draw must have a power of two matches, at most 64")]
    InvalidDraw,
    #[error(transparent)]
    Database(#[from] sqlx::Error),
}

/// Store the draw: players, the round-1 matches and the empty later rounds,
/// linked through `next_match_id`. With `replace`, an existing draw without
/// team picks is removed first.
pub async fn import(
    db: &SqlitePool,
    tournament_id: i64,
    admin_id: i64,
    draw: &[DrawMatch],
    replace: bool,
) -> Result<(), ImportError> {
    if draw.len() < 2 || draw.len() > 64 || !draw.len().is_power_of_two() {
        return Err(ImportError::InvalidDraw);
    }
    let mut tx = db.begin().await?;

    let existing = sqlx::query_scalar!(
        "SELECT COUNT(*) FROM matches WHERE tournament_id = ?",
        tournament_id
    )
    .fetch_one(&mut *tx)
    .await?;
    if existing > 0 {
        if !replace {
            return Err(ImportError::AlreadyImported);
        }
        let picks = sqlx::query_scalar!(
            "SELECT COUNT(*) FROM team_picks tp JOIN teams t ON t.id = tp.team_id
             WHERE t.tournament_id = ?",
            tournament_id
        )
        .fetch_one(&mut *tx)
        .await?;
        if picks > 0 {
            return Err(ImportError::TeamsPicked);
        }
        // Answers may point at players; they are cleared with the old draw.
        sqlx::query!(
            "DELETE FROM bonus_answers WHERE question_id IN
                 (SELECT id FROM bonus_questions WHERE tournament_id = ? AND kind IN ('player', 'two_players'))",
            tournament_id
        )
        .execute(&mut *tx)
        .await?;
        sqlx::query!(
            "UPDATE teams SET captain_id = NULL WHERE tournament_id = ?",
            tournament_id
        )
        .execute(&mut *tx)
        .await?;
        sqlx::query!("DELETE FROM predictions WHERE match_id IN (SELECT id FROM matches WHERE tournament_id = ?)", tournament_id)
            .execute(&mut *tx)
            .await?;
        sqlx::query!("DELETE FROM matches WHERE tournament_id = ?", tournament_id)
            .execute(&mut *tx)
            .await?;
        sqlx::query!("DELETE FROM players WHERE tournament_id = ?", tournament_id)
            .execute(&mut *tx)
            .await?;
    }

    // Build the tree from the final down so every match knows its successor.
    let first_round_matches = i64::try_from(draw.len()).unwrap_or(64);
    let rounds = i64::from(first_round_matches.trailing_zeros()) + 1;
    // With fewer than 64 first-round matches the last round is still the final (7).
    let first_round = 8 - rounds;
    let mut next_round_ids: Vec<i64> = Vec::new();
    for round in (first_round..=7).rev() {
        let count = 1_i64 << (7 - round);
        let best_of = BEST_OF[usize::try_from(round - 1).unwrap_or(0)];
        let mut ids = Vec::with_capacity(usize::try_from(count).unwrap_or(0));
        for slot in 1..=count {
            let next = usize::try_from((slot - 1) / 2)
                .ok()
                .and_then(|i| next_round_ids.get(i))
                .copied();
            let (p1, p2, start_at) = if round == first_round {
                let m = usize::try_from(slot - 1)
                    .ok()
                    .and_then(|i| draw.get(i))
                    .ok_or(ImportError::InvalidDraw)?;
                let p1 = insert_player(&mut tx, tournament_id, &m.player1).await?;
                let p2 = insert_player(&mut tx, tournament_id, &m.player2).await?;
                (Some(p1), Some(p2), m.start_at)
            } else {
                (None, None, None)
            };
            let id = sqlx::query_scalar!(
                r#"INSERT INTO matches
                       (tournament_id, round, slot, player1_id, player2_id, best_of, start_at, next_match_id)
                   VALUES (?, ?, ?, ?, ?, ?, ?, ?) RETURNING id AS "id!""#,
                tournament_id,
                round,
                slot,
                p1,
                p2,
                best_of,
                start_at,
                next
            )
            .fetch_one(&mut *tx)
            .await?;
            ids.push(id);
        }
        next_round_ids = ids;
    }

    let created_at = now();
    let details = format!("{} partijen, replace={replace}", draw.len());
    sqlx::query!(
        "INSERT INTO audit_log (user_id, action, entity, entity_id, details, created_at)
         VALUES (?, 'import_draw', 'tournament', CAST(? AS TEXT), ?, ?)",
        admin_id,
        tournament_id,
        details,
        created_at
    )
    .execute(&mut *tx)
    .await?;

    tx.commit().await?;
    Ok(())
}

async fn insert_player(
    tx: &mut sqlx::SqliteConnection,
    tournament_id: i64,
    p: &DrawPlayer,
) -> Result<i64, sqlx::Error> {
    let category = p.category.to_string();
    sqlx::query_scalar!(
        r#"INSERT INTO players (tournament_id, name, country, seed, category)
           VALUES (?, ?, ?, ?, ?) RETURNING id AS "id!""#,
        tournament_id,
        p.name,
        p.country,
        p.seed,
        category
    )
    .fetch_one(tx)
    .await
}

#[cfg(test)]
pub(crate) fn sample_csv(matches: usize) -> String {
    let mut csv = String::from("ronde;slot;speler1;seed1;speler2;seed2;start_at;land1;land2\n");
    for slot in 1..=matches {
        let seed = if slot <= 32 {
            slot.to_string()
        } else {
            String::new()
        };
        let other = match slot % 3 {
            0 => "F",
            1 => "E",
            _ => "",
        };
        csv.push_str(&format!(
            "1;{slot};Seed Speler {slot};{seed};Qualifier {slot};{other};2026-12-11 19:00;NED;ENG\n"
        ));
    }
    csv
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn categories_follow_seeds() {
        assert_eq!(category_for_seed(1), 'A');
        assert_eq!(category_for_seed(8), 'A');
        assert_eq!(category_for_seed(9), 'B');
        assert_eq!(category_for_seed(16), 'B');
        assert_eq!(category_for_seed(17), 'C');
        assert_eq!(category_for_seed(24), 'C');
        assert_eq!(category_for_seed(25), 'D');
        assert_eq!(category_for_seed(32), 'D');
        assert_eq!(category_for_seed(33), 'E');
    }

    #[test]
    fn parses_a_full_draw() {
        let draw = parse_csv(&sample_csv(64)).expect("valid draw");
        assert_eq!(draw.len(), 64);
        let first = &draw[0];
        assert_eq!(first.player1.seed, Some(1));
        assert_eq!(first.player1.category, 'A');
        assert_eq!(first.player1.country.as_deref(), Some("NED"));
        assert_eq!(first.player2.category, 'E');
        assert_eq!(draw[1].player2.category, 'E');
        assert_eq!(draw[2].player2.category, 'F');
        assert_eq!(draw[24].player1.category, 'D');
        assert_eq!(first.start_at, Some(1_797_015_600));
        assert_eq!(draw[40].player1.seed, None);
    }

    #[test]
    fn reports_all_problems() {
        let csv = "1;1;Luke;1;Piet;;\n1;2;Luke;1;;x;morgen\n";
        let errors = parse_csv(csv).expect_err("invalid");
        assert!(errors.iter().any(|e| e.contains("starttijd")), "{errors:?}");
        let csv = "1;1;Luke;1;Piet;;\n1;3;Kees;2;Jan;;\n";
        let errors = parse_csv(csv).expect_err("gap in slots");
        assert!(errors.iter().any(|e| e.contains("slot 2")), "{errors:?}");
        let csv = "1;1;Luke;1;Piet;;\n1;2;Luke;1;Jan;;\n";
        let errors = parse_csv(csv).expect_err("duplicates");
        assert!(
            errors
                .iter()
                .any(|e| e.contains("meer dan één keer in de loting"))
        );
        assert!(errors.iter().any(|e| e.contains("Seed 1")));
        let errors = parse_csv("1;1;Luke;1;Piet;;\n").expect_err("one match");
        assert!(errors[0].contains("verwacht 64"));
    }

    #[test]
    fn rejects_other_rounds_and_short_rows() {
        let errors = parse_csv("2;1;A;;B;;\n1;2;C;;D\n").expect_err("invalid");
        assert!(errors[0].contains("alleen ronde 1"));
        assert!(errors[1].contains("minimaal 6 velden"));
    }
}

#[cfg(test)]
mod builtin_tests {
    use super::*;

    #[test]
    fn builtin_draws_are_valid() {
        for draw in BUILTIN {
            let parsed = parse_csv(draw.csv).unwrap_or_else(|e| panic!("{}: {e:?}", draw.slug));
            assert_eq!(parsed.len(), 64, "{}", draw.slug);
        }
        assert!(builtin("wk-2026-27").is_some());
        assert!(builtin("nope").is_none());
    }
}
