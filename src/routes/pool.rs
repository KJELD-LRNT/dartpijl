//! Pool-wide screens: `/spelers` (most picked), `/deelnemer/{id}` (someone's
//! team and points, compared with yours) and `/schema` (the bracket).
//!
//! Other people's teams and answers are only shown after the deadline;
//! their predictions only for matches that are locked.

use std::collections::{HashMap, HashSet};

use askama::Template;
use axum::extract::{Path, State};
use axum::response::Response;

use super::{format_number, render};
use crate::auth::{CurrentUser, User};
use crate::csrf::CsrfToken;
use crate::draw::{ROUND_NAMES, round_name};
use crate::error::{AppError, AppResult};
use crate::insights::{self, percentage};
use crate::predictions::{self, MatchInfo};
use crate::state::AppState;
use crate::time_util::{format_dutch, format_dutch_short, now};
use crate::{standings, tournament};

fn status_text(eliminated_in: Option<i64>, best_round_won: Option<i64>) -> String {
    match (eliminated_in, best_round_won) {
        (Some(r), _) => format!("uit in {}", round_name(r).to_lowercase()),
        (None, Some(7)) => "wereldkampioen".to_owned(),
        (None, _) => "nog in het toernooi".to_owned(),
    }
}

// ---------------------------------------------------------------------------
// /spelers
// ---------------------------------------------------------------------------

struct PlayerRow {
    name: String,
    country: String,
    seed: String,
    category: String,
    picks: i64,
    pick_pct: i64,
    captains: i64,
    status: String,
    out: bool,
}

#[derive(Template)]
#[template(path = "players.html")]
struct PlayersPage<'a> {
    user: Option<&'a User>,
    csrf: &'a str,
    visible: bool,
    deadline: String,
    teams: i64,
    rows: Vec<PlayerRow>,
}

pub async fn players(
    State(state): State<AppState>,
    CurrentUser(user): CurrentUser,
    csrf: CsrfToken,
) -> AppResult<Response> {
    let mut page = PlayersPage {
        user: Some(&user),
        csrf: csrf.value(),
        visible: false,
        deadline: String::new(),
        teams: 0,
        rows: Vec::new(),
    };
    let Some(t) = tournament::current(&state.db).await? else {
        return render(&page);
    };
    page.deadline = format_dutch(t.deadline_at);
    if t.is_open() {
        return render(&page);
    }
    page.visible = true;
    page.teams = sqlx::query_scalar!(
        "SELECT COUNT(*) FROM teams WHERE tournament_id = ? AND submitted_at IS NOT NULL",
        t.id
    )
    .fetch_one(&state.db)
    .await?;
    page.rows = insights::popularity(&state.db, t.id)
        .await?
        .into_iter()
        .filter(|p| p.picks > 0)
        .map(|p| PlayerRow {
            pick_pct: percentage(p.picks, page.teams),
            status: status_text(p.eliminated_in, p.best_round_won),
            out: p.eliminated_in.is_some(),
            name: p.name,
            country: p.country.unwrap_or_default(),
            seed: p.seed.map(|s| s.to_string()).unwrap_or_default(),
            category: p.category,
            picks: p.picks,
            captains: p.captains,
        })
        .collect();
    render(&page)
}

// ---------------------------------------------------------------------------
// /deelnemer/{id}
// ---------------------------------------------------------------------------

struct TeamRow {
    name: String,
    category: String,
    captain: bool,
    status: String,
    out: bool,
    rounds: String,
    points: String,
    shared: bool,
}

struct PredictionRow {
    label: String,
    start: String,
    prediction: String,
    result: String,
    points: String,
}

struct BonusRow {
    question: String,
    answer: String,
    correct: String,
    points: String,
}

#[derive(Template)]
#[template(path = "participant.html")]
struct ParticipantPage<'a> {
    user: Option<&'a User>,
    csrf: &'a str,
    name: String,
    is_me: bool,
    visible: bool,
    deadline: String,
    rank: Option<i64>,
    total: String,
    team_total: String,
    predictions_total: String,
    bonus_total: String,
    team: Vec<TeamRow>,
    only_theirs: Vec<String>,
    only_mine: Vec<String>,
    shared_count: usize,
    predictions: Vec<PredictionRow>,
    bonus: Vec<BonusRow>,
}

pub async fn participant(
    State(state): State<AppState>,
    CurrentUser(user): CurrentUser,
    csrf: CsrfToken,
    Path(user_id): Path<i64>,
) -> AppResult<Response> {
    let name = sqlx::query_scalar!("SELECT name FROM users WHERE id = ?", user_id)
        .fetch_optional(&state.db)
        .await?
        .ok_or(AppError::NotFound)?;
    let t = tournament::current(&state.db)
        .await?
        .ok_or(AppError::NotFound)?;
    let is_me = user_id == user.id;
    let mut page = ParticipantPage {
        user: Some(&user),
        csrf: csrf.value(),
        name,
        is_me,
        visible: is_me || !t.is_open(),
        deadline: format_dutch(t.deadline_at),
        rank: None,
        total: "0".to_owned(),
        team_total: "0".to_owned(),
        predictions_total: "0".to_owned(),
        bonus_total: "0".to_owned(),
        team: Vec::new(),
        only_theirs: Vec::new(),
        only_mine: Vec::new(),
        shared_count: 0,
        predictions: Vec::new(),
        bonus: Vec::new(),
    };
    if !page.visible {
        return render(&page);
    }

    if let Some(row) = standings::cached(&state.db, t.id)
        .await?
        .into_iter()
        .find(|r| r.user_id == user_id)
    {
        page.rank = Some(row.rank);
        page.total = format_number(row.points);
        page.team_total = format_number(row.team_points);
        page.predictions_total = format_number(row.prediction_points);
        page.bonus_total = format_number(row.bonus_points);
    }

    let loaded = standings::load(&state.db, t.id).await?;
    let breakdown = insights::breakdown(&loaded, user_id);
    let popularity: HashMap<i64, insights::Popularity> = insights::popularity(&state.db, t.id)
        .await?
        .into_iter()
        .map(|p| (p.player_id, p))
        .collect();
    let player_name = |id: i64| {
        popularity
            .get(&id)
            .map_or("?".to_owned(), |p| p.name.clone())
    };

    let their_picks: HashSet<i64> = breakdown.team.iter().map(|l| l.player_id).collect();
    let my_picks: HashSet<i64> = loaded
        .entries
        .iter()
        .find(|e| e.user_id == user.id)
        .and_then(|e| e.team.as_ref())
        .map(|t| t.picks.iter().copied().collect())
        .unwrap_or_default();

    let mut team = breakdown.team.clone();
    team.sort_by(|a, b| {
        let cat = |id: i64| {
            popularity
                .get(&id)
                .map_or(String::new(), |p| p.category.clone())
        };
        cat(a.player_id)
            .cmp(&cat(b.player_id))
            .then(b.points.total_cmp(&a.points))
    });
    page.team = team
        .iter()
        .map(|l| {
            let p = popularity.get(&l.player_id);
            TeamRow {
                name: player_name(l.player_id),
                category: p.map_or(String::new(), |p| p.category.clone()),
                captain: l.captain,
                status: p.map_or(String::new(), |p| {
                    status_text(p.eliminated_in, p.best_round_won)
                }),
                out: p.is_some_and(|p| p.eliminated_in.is_some()),
                rounds: match (l.wins.len(), l.wins.last()) {
                    (0, _) | (_, None) => "–".to_owned(),
                    (1, Some((r, _))) => round_name(*r).to_owned(),
                    (n, Some((r, _))) => format!("{n}× t/m {}", round_name(*r).to_lowercase()),
                },
                points: format_number(l.points),
                shared: !is_me && my_picks.contains(&l.player_id),
            }
        })
        .collect();
    if !is_me && !my_picks.is_empty() {
        page.shared_count = their_picks.intersection(&my_picks).count();
        let mut theirs: Vec<String> = their_picks
            .difference(&my_picks)
            .map(|id| player_name(*id))
            .collect();
        let mut mine: Vec<String> = my_picks
            .difference(&their_picks)
            .map(|id| player_name(*id))
            .collect();
        theirs.sort();
        mine.sort();
        page.only_theirs = theirs;
        page.only_mine = mine;
    }

    // Predictions: only for matches that are locked (started or played).
    let ts = now();
    let matches = predictions::matches(&state.db, t.id).await?;
    let saved = predictions::saved(&state.db, t.id, user_id).await?;
    let mut locked: Vec<&MatchInfo> = matches
        .iter()
        .filter(|m| saved.contains_key(&m.id) && (is_me || !m.is_open_at(ts)))
        .collect();
    locked.sort_by_key(|m| std::cmp::Reverse((m.start_at.unwrap_or(0), m.slot)));
    page.predictions = locked
        .into_iter()
        .filter_map(|m| {
            let s = saved.get(&m.id)?;
            let winner = if m.player1_id == Some(s.winner_id) {
                m.player1.clone()
            } else {
                m.player2.clone()
            }
            .unwrap_or_default();
            let score = match (s.sets_winner, s.sets_loser) {
                (Some(w), Some(l)) => format!(" {w}-{l}"),
                _ => String::new(),
            };
            Some(PredictionRow {
                label: format!(
                    "{} – {}",
                    m.player1.as_deref().unwrap_or("?"),
                    m.player2.as_deref().unwrap_or("?")
                ),
                start: m.start_at.map(format_dutch_short).unwrap_or_default(),
                prediction: format!("{winner}{score}{}", if s.joker { " 🃏" } else { "" }),
                result: match (m.sets1, m.sets2, m.status.as_str()) {
                    (Some(a), Some(b), "finished") => format!("{a}-{b}"),
                    _ => "–".to_owned(),
                },
                points: breakdown
                    .predictions
                    .get(&m.id)
                    .map(|p| format_number(*p))
                    .unwrap_or_default(),
            })
        })
        .collect();

    // Bonus answers (visible after the deadline, like teams).
    let questions = sqlx::query!(
        r#"SELECT id AS "id!", question FROM bonus_questions
           WHERE tournament_id = ? AND (closes_at <= ? OR ?)
           ORDER BY round IS NOT NULL, round, sort_order, id"#,
        t.id,
        ts,
        is_me
    )
    .fetch_all(&state.db)
    .await?;
    let entry = loaded.entries.iter().find(|e| e.user_id == user_id);
    page.bonus = questions
        .into_iter()
        .map(|q| {
            let info = loaded.questions.iter().find(|x| x.id == q.id);
            let show = |a: &str| match info.map(|i| i.kind.as_str()) {
                Some("player") => a.parse().map_or(a.to_owned(), player_name),
                Some("two_players") => a
                    .split(',')
                    .map(|x| x.parse().map_or(x.to_owned(), player_name))
                    .collect::<Vec<_>>()
                    .join(" en "),
                Some("yes_no") if a == "yes" => "ja".to_owned(),
                Some("yes_no") => "nee".to_owned(),
                _ => a.to_owned(),
            };
            BonusRow {
                answer: entry
                    .and_then(|e| e.answers.get(&q.id))
                    .map_or("–".to_owned(), |a| show(a)),
                correct: info
                    .and_then(|i| i.correct.as_deref())
                    .map_or("nog niet bekend".to_owned(), show),
                points: breakdown
                    .bonus
                    .get(&q.id)
                    .map(|p| format_number(*p))
                    .unwrap_or_default(),
                question: q.question,
            }
        })
        .collect();

    render(&page)
}

// ---------------------------------------------------------------------------
// /schema
// ---------------------------------------------------------------------------

struct BracketMatch {
    player1: String,
    player2: String,
    sets1: String,
    sets2: String,
    winner: u8,
    start: String,
}

struct BracketRound {
    name: &'static str,
    /// The round currently being played (or the last one) starts unfolded.
    open: bool,
    best_of: i64,
    matches: Vec<BracketMatch>,
}

#[derive(Template)]
#[template(path = "bracket.html")]
struct BracketPage<'a> {
    user: Option<&'a User>,
    csrf: &'a str,
    rounds: Vec<BracketRound>,
}

pub async fn bracket(
    State(state): State<AppState>,
    CurrentUser(user): CurrentUser,
    csrf: CsrfToken,
) -> AppResult<Response> {
    let mut rounds = Vec::new();
    if let Some(t) = tournament::current(&state.db).await? {
        let matches = predictions::matches(&state.db, t.id).await?;
        let current = matches
            .iter()
            .filter(|m| m.player1_id.is_some() && m.player2_id.is_some() && m.winner_id.is_none())
            .map(|m| m.round)
            .min()
            .unwrap_or(7);
        for (round, name) in (1_i64..).zip(ROUND_NAMES) {
            let mut in_round: Vec<&MatchInfo> =
                matches.iter().filter(|m| m.round == round).collect();
            if in_round.is_empty() {
                continue;
            }
            in_round.sort_by_key(|m| m.slot);
            rounds.push(BracketRound {
                name,
                open: round == current,
                best_of: in_round.first().map_or(0, |m| m.best_of),
                matches: in_round
                    .into_iter()
                    .map(|m| BracketMatch {
                        player1: m.player1.clone().unwrap_or_else(|| "…".to_owned()),
                        player2: m.player2.clone().unwrap_or_else(|| "…".to_owned()),
                        sets1: m.sets1.map(|s| s.to_string()).unwrap_or_default(),
                        sets2: m.sets2.map(|s| s.to_string()).unwrap_or_default(),
                        winner: match m.winner_id {
                            Some(w) if m.player1_id == Some(w) => 1,
                            Some(_) => 2,
                            None => 0,
                        },
                        start: m.start_at.map(format_dutch_short).unwrap_or_default(),
                    })
                    .collect(),
            });
        }
    }
    render(&BracketPage {
        user: Some(&user),
        csrf: csrf.value(),
        rounds,
    })
}
