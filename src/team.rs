//! Darts-manager teams: validation (pure) and persistence.

use std::collections::{BTreeMap, HashSet};

use sqlx::SqlitePool;

use crate::time_util::now;
use crate::tournament::CATEGORIES;

/// A picked player with its category, as known to the server.
#[derive(Debug, Clone, Copy)]
pub struct Pick {
    pub player_id: i64,
    pub category: char,
}

/// Check a team: exactly `per_category` players in every category A–F, no
/// duplicates, and a captain that is one of the picks. Messages are Dutch.
pub fn validate(picks: &[Pick], captain: Option<i64>, per_category: usize) -> Vec<String> {
    let mut errors = Vec::new();
    let mut seen = HashSet::new();
    if picks.iter().any(|p| !seen.insert(p.player_id)) {
        errors.push("Je hebt een speler dubbel gekozen.".to_owned());
    }
    let mut counts: BTreeMap<char, usize> = BTreeMap::new();
    for p in picks {
        *counts.entry(p.category).or_default() += 1;
    }
    for category in CATEGORIES {
        let count = counts.get(&category).copied().unwrap_or(0);
        if count != per_category {
            let spelers = if per_category == 1 {
                "speler"
            } else {
                "spelers"
            };
            errors.push(format!(
                "Categorie {category}: kies precies {per_category} {spelers} (nu {count})."
            ));
        }
    }
    match captain {
        None => errors.push("Kies een aanvoerder.".to_owned()),
        Some(id) if !seen.contains(&id) => {
            errors.push("Je aanvoerder moet in je team zitten.".to_owned());
        }
        Some(_) => {}
    }
    errors
}

#[derive(Debug, Clone, Default)]
pub struct SavedTeam {
    pub player_ids: Vec<i64>,
    pub captain_id: Option<i64>,
    pub submitted_at: Option<i64>,
}

pub async fn load(
    db: &SqlitePool,
    tournament_id: i64,
    user_id: i64,
) -> Result<SavedTeam, sqlx::Error> {
    let Some(team) = sqlx::query!(
        r#"SELECT id AS "id!", captain_id, submitted_at FROM teams
           WHERE tournament_id = ? AND user_id = ?"#,
        tournament_id,
        user_id
    )
    .fetch_optional(db)
    .await?
    else {
        return Ok(SavedTeam::default());
    };
    let player_ids = sqlx::query_scalar!(
        "SELECT player_id FROM team_picks WHERE team_id = ?",
        team.id
    )
    .fetch_all(db)
    .await?;
    Ok(SavedTeam {
        player_ids,
        captain_id: team.captain_id,
        submitted_at: team.submitted_at,
    })
}

/// Replace the user's team. The caller has validated the picks and checked
/// the deadline.
pub async fn save(
    db: &SqlitePool,
    tournament_id: i64,
    user_id: i64,
    picks: &[Pick],
    captain_id: i64,
) -> Result<(), sqlx::Error> {
    let submitted_at = now();
    let mut tx = db.begin().await?;
    let team_id = sqlx::query_scalar!(
        r#"INSERT INTO teams (user_id, tournament_id, captain_id, submitted_at)
           VALUES (?, ?, ?, ?)
           ON CONFLICT (user_id, tournament_id)
           DO UPDATE SET captain_id = excluded.captain_id, submitted_at = excluded.submitted_at
           RETURNING id AS "id!""#,
        user_id,
        tournament_id,
        captain_id,
        submitted_at
    )
    .fetch_one(&mut *tx)
    .await?;
    sqlx::query!("DELETE FROM team_picks WHERE team_id = ?", team_id)
        .execute(&mut *tx)
        .await?;
    for pick in picks {
        sqlx::query!(
            "INSERT INTO team_picks (team_id, player_id) VALUES (?, ?)",
            team_id,
            pick.player_id
        )
        .execute(&mut *tx)
        .await?;
    }
    tx.commit().await
}

#[cfg(test)]
mod tests {
    use super::*;

    fn full_team(per_category: usize) -> Vec<Pick> {
        let mut picks = Vec::new();
        let mut id = 1;
        for c in ['A', 'B', 'C', 'D', 'E', 'F'] {
            for _ in 0..per_category {
                picks.push(Pick {
                    player_id: id,
                    category: c,
                });
                id += 1;
            }
        }
        picks
    }

    #[test]
    fn complete_team_is_valid() {
        assert!(validate(&full_team(2), Some(1), 2).is_empty());
        assert!(validate(&full_team(3), Some(18), 3).is_empty());
    }

    #[test]
    fn wrong_count_per_category() {
        let mut picks = full_team(2);
        picks.pop(); // one F player short
        picks.push(Pick {
            player_id: 99,
            category: 'A',
        });
        let errors = validate(&picks, Some(1), 2);
        assert_eq!(errors.len(), 2, "{errors:?}");
        assert!(errors[0].contains("Categorie A") && errors[0].contains("nu 3"));
        assert!(errors[1].contains("Categorie F") && errors[1].contains("nu 1"));
    }

    #[test]
    fn captain_must_be_picked() {
        assert_eq!(
            validate(&full_team(2), None, 2),
            vec!["Kies een aanvoerder."]
        );
        assert_eq!(
            validate(&full_team(2), Some(99), 2),
            vec!["Je aanvoerder moet in je team zitten."]
        );
    }

    #[test]
    fn duplicates_are_rejected() {
        let mut picks = full_team(2);
        picks[1].player_id = picks[0].player_id;
        let errors = validate(&picks, Some(1), 2);
        assert!(errors.iter().any(|e| e.contains("dubbel")));
    }
}
