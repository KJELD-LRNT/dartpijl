//! Dress rehearsal (`dartpijl simulate`): fill an empty database with a complete
//! simulated tournament through the real code paths, cross-check the points
//! with independent SQL and write a report (Dutch, for the admin) that
//! breaks down the points of two participants line by line.

use std::collections::{HashMap, HashSet};
use std::fmt::Write as _;

use anyhow::{Context, bail};
use rand::rngs::StdRng;
use rand::seq::{IndexedRandom, SliceRandom};
use rand::{RngExt, SeedableRng};
use sqlx::SqlitePool;

use crate::bonus::IMPOSSIBLE_FINISHES;
use crate::draw::{self, DrawMatch, DrawPlayer, category_for_seed, round_name};
use crate::invites::{self, NewInvite};
use crate::predictions::{self, MatchInfo, PredictionInput, possible_scores};
use crate::results::{self, ResultInput, StatInput, sets_to_win};
use crate::routes::format_number;
use crate::scoring::{self, prediction_points, team_match_points};
use crate::standings;
use crate::team::{self, Pick};
use crate::time_util::{format_dutch, format_dutch_short, now, parse_utc};
use crate::tournament::{self, CATEGORIES};

pub struct Options {
    pub participants: usize,
    pub seed: u64,
    pub public_url: String,
}

pub struct Summary {
    pub report: String,
    /// Differences between the engine and the independent SQL check.
    pub mismatches: Vec<String>,
    pub admin_invite: String,
    pub champion: String,
    pub finished_matches: i64,
}

// ---------------------------------------------------------------------------
// Random building blocks
// ---------------------------------------------------------------------------

const FIRST_NAMES: [&str; 16] = [
    "Anna", "Bram", "Cor", "Daan", "Eva", "Fleur", "Gijs", "Hanna", "Ivo", "Joris", "Kim", "Lotte",
    "Mees", "Noor", "Olaf", "Pien",
];

/// Schedule per round: first day (offset from 11 Dec) and number of days.
const ROUND_DAYS: [(i64, i64); 7] = [(0, 9), (9, 4), (16, 2), (18, 2), (21, 1), (22, 1), (23, 1)];

/// First dart of the simulated tournament: Thu 11 Dec 2025, 12:30 GMT.
fn sim_start() -> i64 {
    parse_utc("2025-12-11 12:30").unwrap_or(0)
}

/// Spread the matches of a round over afternoon (12:30) and evening (19:00)
/// sessions, 45 minutes apart.
fn start_time(round: i64, index: usize, count: usize) -> i64 {
    let (first_day, days) = ROUND_DAYS[usize::try_from(round - 1).unwrap_or(0)];
    let sessions = usize::try_from(days * 2).unwrap_or(2).max(1);
    let per_session = count.div_ceil(sessions).max(1);
    let session = i64::try_from(index / per_session).unwrap_or(0);
    let within = i64::try_from(index % per_session).unwrap_or(0);
    let day = first_day + session / 2;
    let session_offset = if session % 2 == 0 { 0 } else { 6 * 3600 + 1800 };
    sim_start() + day * 86_400 + session_offset + within * 45 * 60
}

fn draw(rng: &mut StdRng) -> Vec<DrawMatch> {
    // Seeds 1–32 against unseeded players; categories D/E/F among the rest.
    let mut unseeded: Vec<(String, char)> = (1..=96)
        .map(|i| {
            let category = match i % 4 {
                0 | 1 => 'D',
                2 => 'E',
                _ => 'F',
            };
            (format!("Speler {:02}{category}", i), category)
        })
        .collect();
    unseeded.shuffle(rng);
    let mut players: Vec<DrawPlayer> = (1..=32)
        .map(|seed| DrawPlayer {
            name: format!("Reekshoofd {seed:02}"),
            seed: Some(seed),
            category: category_for_seed(seed),
            country: Some("ENG".to_owned()),
        })
        .collect();
    players.extend(unseeded.into_iter().map(|(name, category)| DrawPlayer {
        name,
        seed: None,
        category,
        country: Some("NED".to_owned()),
    }));
    // Every seed meets an unseeded player in round 1; the unseeded fill the rest.
    let (seeded, rest) = players.split_at(32);
    let mut pairs: Vec<(DrawPlayer, DrawPlayer)> = seeded
        .iter()
        .cloned()
        .zip(rest.iter().take(32).cloned())
        .collect();
    let others: Vec<DrawPlayer> = rest.iter().skip(32).cloned().collect();
    pairs.extend(others.chunks(2).filter_map(|c| match c {
        [a, b] => Some((a.clone(), b.clone())),
        _ => None,
    }));
    pairs.shuffle(rng);
    pairs
        .into_iter()
        .enumerate()
        .map(|(i, (player1, player2))| DrawMatch {
            slot: i64::try_from(i + 1).unwrap_or(1),
            player1,
            player2,
            start_at: Some(start_time(1, i, 64)),
        })
        .collect()
}

/// Rough playing strength: seeds are stronger, qualifiers weaker.
fn strength(seed: Option<i64>, category: char) -> f64 {
    match seed {
        Some(s) => 200.0 - 4.0 * s as f64,
        None => match category {
            'D' => 70.0,
            'E' => 55.0,
            _ => 45.0,
        },
    }
}

fn random_finish(rng: &mut StdRng) -> i64 {
    loop {
        let f = rng.random_range(40..=170);
        if !IMPOSSIBLE_FINISHES.contains(&f) {
            return f;
        }
    }
}

fn random_stats(rng: &mut StdRng, best_of: i64) -> StatInput {
    StatInput {
        count_180: rng.random_range(0..=best_of * 2),
        highest_finish: Some(random_finish(rng)),
        average: Some(f64::from(rng.random_range(820..=1060_u32)) / 10.0),
        nine_darter: rng.random_bool(0.01),
    }
}

// ---------------------------------------------------------------------------
// Simulation
// ---------------------------------------------------------------------------

struct PlayerInfo {
    name: String,
    seed: Option<i64>,
    category: char,
}

pub async fn run(db: &SqlitePool, options: &Options) -> anyhow::Result<Summary> {
    let users = sqlx::query_scalar!("SELECT COUNT(*) FROM users")
        .fetch_one(db)
        .await?;
    let tournaments = sqlx::query_scalar!("SELECT COUNT(*) FROM tournaments")
        .fetch_one(db)
        .await?;
    if users > 0 || tournaments > 0 {
        bail!(
            "simulate only runs on an empty database (found {users} users, {tournaments} tournaments)"
        );
    }
    let mut rng = StdRng::seed_from_u64(options.seed);
    let ts = now();

    // Admin (log in through the printed invite) and the tournament.
    let admin_id = sqlx::query_scalar!(
        r#"INSERT INTO users (name, email, password_hash, is_admin, created_at)
           VALUES ('Simulatie', 'simulatie@dartpijl.invalid', '!', TRUE, ?) RETURNING id AS "id!""#,
        ts
    )
    .fetch_one(db)
    .await?;
    let start = sim_start();
    let tournament_id =
        tournament::create_with_defaults(db, "Generale repetitie (simulatie)", start, start)
            .await?;
    let draw = draw(&mut rng);
    draw::import(db, tournament_id, admin_id, &draw, false).await?;

    let players: HashMap<i64, PlayerInfo> = sqlx::query!(
        r#"SELECT id AS "id!", name, seed, category FROM players WHERE tournament_id = ?"#,
        tournament_id
    )
    .fetch_all(db)
    .await?
    .into_iter()
    .map(|r| {
        (
            r.id,
            PlayerInfo {
                name: r.name,
                seed: r.seed,
                category: r.category.chars().next().unwrap_or('D'),
            },
        )
    })
    .collect();
    let mut by_category: HashMap<char, Vec<i64>> = HashMap::new();
    for (id, p) in &players {
        by_category.entry(p.category).or_default().push(*id);
    }
    for ids in by_category.values_mut() {
        ids.sort_unstable();
    }
    let all_ids: Vec<i64> = {
        let mut ids: Vec<i64> = players.keys().copied().collect();
        ids.sort_unstable();
        ids
    };

    // Participants with a team and bonus answers.
    let scoring = tournament::scoring(db, tournament_id).await?;
    let per_category = scoring.picks_per_category();
    let questions = crate::bonus::pre_tournament_questions(db, tournament_id).await?;
    let mut participant_ids = Vec::new();
    for i in 0..options.participants {
        let name = format!(
            "{} {}",
            FIRST_NAMES[i % FIRST_NAMES.len()],
            i / FIRST_NAMES.len() + 1
        );
        let email = format!("deelnemer{:02}@dartpijl.invalid", i + 1);
        // Submission times one minute apart, so the tiebreak is defined.
        let submitted = start - 86_400 + i64::try_from(i).unwrap_or(0) * 60;
        let user_id = sqlx::query_scalar!(
            r#"INSERT INTO users (name, email, password_hash, created_at)
               VALUES (?, ?, '!', ?) RETURNING id AS "id!""#,
            name,
            email,
            submitted
        )
        .fetch_one(db)
        .await?;
        participant_ids.push(user_id);

        let mut picks = Vec::new();
        for category in CATEGORIES {
            let pool = by_category.get(&category).map(Vec::as_slice).unwrap_or(&[]);
            for id in pool.sample(&mut rng, per_category) {
                picks.push(Pick {
                    player_id: *id,
                    category,
                });
            }
        }
        let captain = picks
            .choose(&mut rng)
            .map(|p| p.player_id)
            .context("no players to pick")?;
        team::save(db, tournament_id, user_id, &picks, captain).await?;
        sqlx::query!(
            "UPDATE teams SET submitted_at = ? WHERE user_id = ? AND tournament_id = ?",
            submitted,
            user_id,
            tournament_id
        )
        .execute(db)
        .await?;

        let top: Vec<i64> = all_ids
            .iter()
            .copied()
            .filter(|id| players.get(id).and_then(|p| p.seed).is_some_and(|s| s <= 8))
            .collect();
        let mut answers = Vec::new();
        for q in &questions {
            let answer = match (q.kind.as_str(), q.code.as_deref()) {
                ("player", Some("champion")) => top.choose(&mut rng).map(i64::to_string),
                ("player", _) => all_ids.choose(&mut rng).map(i64::to_string),
                ("two_players", _) => {
                    let two: Vec<i64> = top.sample(&mut rng, 2).copied().collect();
                    match two.as_slice() {
                        [a, b] => Some(format!("{},{}", a.min(b), a.max(b))),
                        _ => None,
                    }
                }
                ("number", Some("total_180s")) => Some(rng.random_range(700..=1200).to_string()),
                ("number", Some("highest_finish")) => [170, 167, 164, 161, 160]
                    .choose(&mut rng)
                    .map(i64::to_string),
                ("number", _) => Some(rng.random_range(10..=40).to_string()),
                ("yes_no", _) => Some(if rng.random_bool(0.5) { "yes" } else { "no" }.to_owned()),
                _ => None,
            };
            answers.push((q.id, answer));
        }
        crate::bonus::save(db, user_id, &answers).await?;
    }

    // Play the rounds: predictions first, then the results.
    for round in 1..=7 {
        let matches: Vec<MatchInfo> = predictions::matches(db, tournament_id)
            .await?
            .into_iter()
            .filter(|m| m.round == round)
            .collect();
        let count = matches.len();
        for (index, m) in matches.iter().enumerate() {
            if round > 1 {
                results::set_start(
                    db,
                    tournament_id,
                    Some(admin_id),
                    m.id,
                    Some(start_time(round, index, count)),
                )
                .await?;
            }
        }
        for user_id in &participant_ids {
            let joker_match = matches.choose(&mut rng).map(|m| m.id);
            let mut changes = Vec::new();
            for m in &matches {
                let (Some(p1), Some(p2)) = (m.player1_id, m.player2_id) else {
                    continue;
                };
                if !rng.random_bool(0.85) {
                    continue;
                }
                let winner_id = if rng.random_bool(0.5) { p1 } else { p2 };
                let score = if rng.random_bool(0.7) {
                    possible_scores(m.best_of).choose(&mut rng).copied()
                } else {
                    None
                };
                changes.push((
                    m.id,
                    Some(PredictionInput {
                        match_id: m.id,
                        winner_id,
                        score,
                        joker: joker_match == Some(m.id),
                    }),
                ));
            }
            predictions::save(db, *user_id, &changes).await?;
        }
        for m in &matches {
            let (Some(p1), Some(p2)) = (m.player1_id, m.player2_id) else {
                bail!("{} slot {} has no two players", round_name(round), m.slot);
            };
            let s = |id: i64| {
                players
                    .get(&id)
                    .map_or(50.0, |p| strength(p.seed, p.category))
            };
            let p1_wins = rng.random_bool(s(p1) / (s(p1) + s(p2)));
            let needed = sets_to_win(m.best_of);
            let loser_sets = rng.random_range(0..needed);
            let (sets1, sets2) = if p1_wins {
                (needed, loser_sets)
            } else {
                (loser_sets, needed)
            };
            let input = ResultInput {
                sets1,
                sets2,
                stats1: random_stats(&mut rng, m.best_of),
                stats2: random_stats(&mut rng, m.best_of),
            };
            results::save(
                db,
                tournament_id,
                results::ResultSource::Admin(admin_id),
                m.id,
                &input,
            )
            .await
            .map_err(|e| anyhow::anyhow!("result {}: {e}", m.id))?;
        }
    }

    // "Biggest surprise" is not derived: set it like the admin would.
    let quarter_finalists: Vec<i64> = sqlx::query!(
        "SELECT player1_id, player2_id FROM matches WHERE tournament_id = ? AND round = 5",
        tournament_id
    )
    .fetch_all(db)
    .await?
    .into_iter()
    .flat_map(|r| [r.player1_id, r.player2_id])
    .flatten()
    .collect();
    let surprise = quarter_finalists.iter().copied().max_by_key(|id| {
        players.get(id).map_or((0, 0), |p| {
            (i64::from(u32::from(p.category)), p.seed.unwrap_or(1000))
        })
    });
    if let Some(surprise) = surprise {
        let answer = surprise.to_string();
        sqlx::query!(
            "UPDATE bonus_questions SET correct_answer = ? WHERE tournament_id = ? AND code = 'surprise'",
            answer,
            tournament_id
        )
        .execute(db)
        .await?;
    }

    standings::refresh(db, tournament_id).await?;
    let mismatches = cross_check(db, tournament_id).await?;
    let admin_invite = invites::create(
        db,
        NewInvite {
            created_by: None,
            max_uses: 1,
            valid_days: 7,
            grants_admin: true,
            note: Some("simulatie".to_owned()),
        },
    )
    .await?;
    let finished_matches = sqlx::query_scalar!(
        "SELECT COUNT(*) FROM matches WHERE tournament_id = ? AND status = 'finished'",
        tournament_id
    )
    .fetch_one(db)
    .await?;
    let champion = sqlx::query_scalar!(
        "SELECT p.name FROM matches m JOIN players p ON p.id = m.winner_id
         WHERE m.tournament_id = ? AND m.round = 7",
        tournament_id
    )
    .fetch_optional(db)
    .await?
    .unwrap_or_default();
    let report = report(db, tournament_id, options, &mismatches, &players).await?;

    Ok(Summary {
        report,
        mismatches,
        admin_invite: format!("{}/invite/{}", options.public_url, admin_invite),
        champion,
        finished_matches,
    })
}

// ---------------------------------------------------------------------------
// Independent check
// ---------------------------------------------------------------------------

/// Recompute team and prediction points with plain SQL, written separately
/// from the engine, and compare with the standings cache.
pub async fn cross_check(db: &SqlitePool, tournament_id: i64) -> anyhow::Result<Vec<String>> {
    let team: HashMap<i64, f64> = sqlx::query!(
        r#"SELECT t.user_id AS "user_id!",
                  SUM(rp.value * cf.value
                      * CASE WHEN t.captain_id = m.winner_id THEN cm.value ELSE 1 END)
                      AS "points!: f64"
           FROM teams t
           JOIN team_picks tp ON tp.team_id = t.id
           JOIN players p ON p.id = tp.player_id
           JOIN matches m ON m.winner_id = tp.player_id AND m.status = 'finished'
           JOIN scoring rp ON rp.tournament_id = t.tournament_id
                          AND rp.key = 'team.round_points.' || m.round
           JOIN scoring cf ON cf.tournament_id = t.tournament_id
                          AND cf.key = 'team.category_factor.' || p.category
           JOIN scoring cm ON cm.tournament_id = t.tournament_id
                          AND cm.key = 'team.captain_multiplier.' || m.round
           WHERE t.tournament_id = ?
           GROUP BY t.user_id"#,
        tournament_id
    )
    .fetch_all(db)
    .await?
    .into_iter()
    .map(|r| (r.user_id, r.points))
    .collect();

    let preds: HashMap<i64, f64> = sqlx::query!(
        r#"SELECT pr.user_id AS "user_id!",
                  SUM(CASE WHEN pr.winner_id = m.winner_id THEN
                          (cw.value + CASE WHEN pr.sets_winner = MAX(m.sets1, m.sets2)
                                            AND pr.sets_loser = MIN(m.sets1, m.sets2)
                                           THEN es.value ELSE 0 END)
                          * CASE WHEN pr.joker THEN jm.value ELSE 1 END
                      ELSE 0 END) AS "points!: f64"
           FROM predictions pr
           JOIN matches m ON m.id = pr.match_id AND m.status = 'finished'
           JOIN scoring cw ON cw.tournament_id = m.tournament_id AND cw.key = 'prediction.correct_winner'
           JOIN scoring es ON es.tournament_id = m.tournament_id AND es.key = 'prediction.exact_score'
           JOIN scoring jm ON jm.tournament_id = m.tournament_id AND jm.key = 'prediction.joker_multiplier'
           WHERE m.tournament_id = ?
           GROUP BY pr.user_id"#,
        tournament_id
    )
    .fetch_all(db)
    .await?
    .into_iter()
    .map(|r| (r.user_id, r.points))
    .collect();

    let mut mismatches = Vec::new();
    for row in standings::cached(db, tournament_id).await? {
        let expected_team = team.get(&row.user_id).copied().unwrap_or(0.0);
        let expected_preds = preds.get(&row.user_id).copied().unwrap_or(0.0);
        if (expected_team - row.team_points).abs() > 0.005 {
            mismatches.push(format!(
                "{}: teampunten {} (motor) ≠ {} (SQL)",
                row.name, row.team_points, expected_team
            ));
        }
        if (expected_preds - row.prediction_points).abs() > 0.005 {
            mismatches.push(format!(
                "{}: voorspellingspunten {} (motor) ≠ {} (SQL)",
                row.name, row.prediction_points, expected_preds
            ));
        }
        let sum = row.team_points + row.prediction_points + row.bonus_points;
        if (sum - row.points).abs() > 0.005 {
            mismatches.push(format!(
                "{}: onderdelen tellen niet op tot het totaal",
                row.name
            ));
        }
    }
    Ok(mismatches)
}

// ---------------------------------------------------------------------------
// Report
// ---------------------------------------------------------------------------

fn n(value: f64) -> String {
    format_number(value)
}

async fn report(
    db: &SqlitePool,
    tournament_id: i64,
    options: &Options,
    mismatches: &[String],
    players: &HashMap<i64, PlayerInfo>,
) -> anyhow::Result<String> {
    let loaded = standings::load(db, tournament_id).await?;
    let table = standings::cached(db, tournament_id).await?;
    let matches = predictions::matches(db, tournament_id).await?;
    let match_by_id: HashMap<i64, &MatchInfo> = matches.iter().map(|m| (m.id, m)).collect();
    let name = |id: i64| players.get(&id).map_or("?".to_owned(), |p| p.name.clone());
    let mut out = String::new();

    let _ = writeln!(out, "# Generale repetitie – narekenrapport\n");
    let _ = writeln!(
        out,
        "Gesimuleerd met seed {} en {} deelnemers. Gemaakt op {}.\n",
        options.seed,
        options.participants,
        format_dutch(now())
    );
    let _ = writeln!(out, "## Controle\n");
    if mismatches.is_empty() {
        let _ = writeln!(
            out,
            "✓ Team- en voorspellingspunten van alle {} deelnemers zijn onafhankelijk met SQL nagerekend en komen overeen met de puntentelling.\n",
            table.len()
        );
    } else {
        let _ = writeln!(out, "✗ Verschillen gevonden:\n");
        for m in mismatches {
            let _ = writeln!(out, "- {m}");
        }
        let _ = writeln!(out);
    }

    let _ = writeln!(out, "## Klassement (top 10)\n");
    let _ = writeln!(out, "| # | Naam | Team | Voorspellingen | Bonus | Totaal |");
    let _ = writeln!(out, "|---|---|---:|---:|---:|---:|");
    for r in table.iter().take(10) {
        let _ = writeln!(
            out,
            "| {} | {} | {} | {} | {} | **{}** |",
            r.rank,
            r.name,
            n(r.team_points),
            n(r.prediction_points),
            n(r.bonus_points),
            n(r.points)
        );
    }
    let _ = writeln!(out);

    // Two participants to check by hand: the leader and the one in the middle.
    let picks: Vec<&standings::CachedRow> = [table.first(), table.get(table.len() / 2)]
        .into_iter()
        .flatten()
        .collect::<Vec<_>>();
    let mut seen = HashSet::new();
    for row in picks.into_iter().filter(|r| seen.insert(r.user_id)) {
        let Some(entry) = loaded.entries.iter().find(|e| e.user_id == row.user_id) else {
            continue;
        };
        let _ = writeln!(out, "## Narekenen: {} (plaats {})\n", row.name, row.rank);

        // Team.
        let _ = writeln!(out, "### Team: {} punten\n", n(row.team_points));
        let _ = writeln!(
            out,
            "| Speler | Cat. | Gewonnen | Basis | × categorie | × aanvoerder | Punten |"
        );
        let _ = writeln!(out, "|---|---|---|---:|---:|---:|---:|");
        let mut team_sum = 0.0;
        if let Some(team) = &entry.team {
            let mut wins: Vec<&scoring::MatchResult> = loaded
                .matches
                .iter()
                .filter(|m| team.picks.contains(&m.winner_id))
                .collect();
            wins.sort_by_key(|m| (m.winner_id, m.round));
            for m in wins {
                let category = loaded.categories.get(&m.winner_id).copied().unwrap_or('A');
                let captain = team.captain_id == Some(m.winner_id);
                let points = team_match_points(&loaded.scoring, m.round, category, captain);
                team_sum += points;
                let _ = writeln!(
                    out,
                    "| {}{} | {category} | {} | {} | {} | {} | {} |",
                    name(m.winner_id),
                    if captain { " (C)" } else { "" },
                    round_name(m.round),
                    n(loaded
                        .scoring
                        .get(&format!("team.round_points.{}", m.round))),
                    n(loaded
                        .scoring
                        .get(&format!("team.category_factor.{category}"))),
                    if captain {
                        n(loaded
                            .scoring
                            .get(&format!("team.captain_multiplier.{}", m.round)))
                    } else {
                        "–".to_owned()
                    },
                    n(points)
                );
            }
            let _ = writeln!(out, "| **Totaal** | | | | | | **{}** |\n", n(team_sum));
            let lost: Vec<String> = team
                .picks
                .iter()
                .filter(|p| !loaded.matches.iter().any(|m| m.winner_id == **p))
                .map(|p| name(*p))
                .collect();
            if !lost.is_empty() {
                let _ = writeln!(out, "Geen partij gewonnen: {}.\n", lost.join(", "));
            }
        }

        // Predictions that scored.
        let _ = writeln!(
            out,
            "### Voorspellingen: {} punten\n",
            n(row.prediction_points)
        );
        let _ = writeln!(out, "| Partij | Start | Voorspelling | Uitslag | Punten |");
        let _ = writeln!(out, "|---|---|---|---|---:|");
        let mut pred_sum = 0.0;
        let mut predicted: Vec<&scoring::PredictionEntry> = entry.predictions.iter().collect();
        predicted.sort_by_key(|p| {
            match_by_id
                .get(&p.match_id)
                .map_or((i64::MAX, 0), |m| (m.start_at.unwrap_or(i64::MAX), m.slot))
        });
        let multiplier = loaded.scoring.get("prediction.joker_multiplier");
        for p in predicted {
            let (Some(result), Some(m)) = (
                loaded.matches.iter().find(|r| r.id == p.match_id),
                match_by_id.get(&p.match_id),
            ) else {
                continue;
            };
            let base = prediction_points(&loaded.scoring, p, result);
            let points = if p.joker { base * multiplier } else { base };
            pred_sum += points;
            if points == 0.0 && !p.joker {
                continue;
            }
            let score = match (p.sets_winner, p.sets_loser) {
                (Some(w), Some(l)) => format!(" {w}-{l}"),
                _ => String::new(),
            };
            let _ = writeln!(
                out,
                "| {} – {} | {} | {}{score}{} | {} {}-{} | {} |",
                m.player1.as_deref().unwrap_or("?"),
                m.player2.as_deref().unwrap_or("?"),
                m.start_at.map(format_dutch_short).unwrap_or_default(),
                name(p.winner_id),
                if p.joker { " 🃏" } else { "" },
                name(result.winner_id),
                result.winner_sets,
                result.loser_sets,
                n(points)
            );
        }
        let _ = writeln!(
            out,
            "| **Totaal** (partijen met 0 punten weggelaten) | | | | **{}** |\n",
            n(pred_sum)
        );

        // Bonus.
        let _ = writeln!(out, "### Bonusvragen: {} punten\n", n(row.bonus_points));
        let _ = writeln!(out, "| Vraag | Antwoord | Juist | Punten |");
        let _ = writeln!(out, "|---|---|---|---:|");
        let questions = crate::bonus::pre_tournament_questions(db, tournament_id).await?;
        for q in &loaded.questions {
            let label = questions
                .iter()
                .find(|x| x.id == q.id)
                .map_or(String::new(), |x| x.question.clone());
            let answers: Vec<(i64, &str)> = loaded
                .entries
                .iter()
                .filter_map(|e| e.answers.get(&q.id).map(|a| (e.user_id, a.as_str())))
                .collect();
            let points = scoring::bonus_question_points(q, &answers)
                .get(&row.user_id)
                .copied()
                .unwrap_or(0.0);
            let show = |a: &str| match q.kind.as_str() {
                "player" => a.parse().map_or(a.to_owned(), name),
                "two_players" => a
                    .split(',')
                    .map(|x| x.parse().map_or(x.to_owned(), name))
                    .collect::<Vec<_>>()
                    .join(" en "),
                "yes_no" if a == "yes" => "ja".to_owned(),
                "yes_no" => "nee".to_owned(),
                _ => a.to_owned(),
            };
            let _ = writeln!(
                out,
                "| {label} | {} | {} | {} |",
                entry.answers.get(&q.id).map_or("–".to_owned(), |a| show(a)),
                q.correct.as_deref().map_or("?".to_owned(), show),
                n(points)
            );
        }
        let _ = writeln!(
            out,
            "\n**Totaal {}: {} + {} + {} = {}**\n",
            row.name,
            n(row.team_points),
            n(row.prediction_points),
            n(row.bonus_points),
            n(row.points)
        );
    }
    Ok(out)
}
