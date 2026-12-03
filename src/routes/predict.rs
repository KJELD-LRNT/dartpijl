//! `/voorspellen`: predict winner and set score per match, grouped by session.

use std::collections::{BTreeMap, HashMap};

use askama::Template;
use axum::Form;
use axum::extract::State;
use axum::response::Response;

use super::{format_number, render};
use crate::auth::{CurrentUser, User};
use crate::csrf::CsrfToken;
use crate::draw::round_name;
use crate::error::AppResult;
use crate::predictions::{
    self, MatchInfo, PredictionInput, RawPrediction, Saved, check_jokers, parse_prediction,
    possible_scores, session_of,
};
use crate::scoring::{MatchResult, PredictionEntry, prediction_points};
use crate::state::AppState;
use crate::time_util::{format_dutch_short, now};
use crate::tournament::{self, Scoring};

struct MatchView {
    id: i64,
    round: &'static str,
    round_no: i64,
    best_of: i64,
    player1_id: String,
    player2_id: String,
    player1: String,
    player2: String,
    start: String,
    open: bool,
    scores: Vec<String>,
    winner: String,
    score: String,
    joker: bool,
    /// Result as "3-1" from player 1's perspective, if played.
    result: Option<String>,
    winner_name: String,
    points: Option<String>,
    /// Why this match was not saved, shown on the match itself.
    error: Option<String>,
}

struct SessionView {
    label: String,
    matches: Vec<MatchView>,
}

#[derive(Template)]
#[template(path = "predict.html")]
struct PredictPage<'a> {
    user: Option<&'a User>,
    csrf: &'a str,
    unavailable: bool,
    open_sessions: Vec<SessionView>,
    past_sessions: Vec<SessionView>,
    jokers_per_round: i64,
    errors: Vec<String>,
    notice: Option<&'a str>,
}

fn match_points(scoring: &Scoring, m: &MatchInfo, saved: Option<&Saved>) -> Option<f64> {
    let saved = saved?;
    let winner = m.winner_id?;
    let (s1, s2) = (m.sets1?, m.sets2?);
    let (winner_sets, loser_sets) = if m.player1_id == Some(winner) {
        (s1, s2)
    } else {
        (s2, s1)
    };
    let result = MatchResult {
        id: m.id,
        round: m.round,
        winner_id: winner,
        winner_sets,
        loser_sets,
    };
    let entry = PredictionEntry {
        match_id: m.id,
        winner_id: saved.winner_id,
        sets_winner: saved.sets_winner,
        sets_loser: saved.sets_loser,
        joker: saved.joker,
    };
    let points = prediction_points(scoring, &entry, &result);
    Some(if saved.joker {
        points * scoring.get("prediction.joker_multiplier")
    } else {
        points
    })
}

fn view(
    m: &MatchInfo,
    saved: Option<&Saved>,
    submitted: Option<&HashMap<String, String>>,
    scoring: &Scoring,
    ts: i64,
) -> MatchView {
    let open = m.is_open_at(ts);
    let (winner, score, joker) = match (submitted, open) {
        (Some(form), true) => (
            form.get(&format!("w{}", m.id)).cloned().unwrap_or_default(),
            form.get(&format!("s{}", m.id)).cloned().unwrap_or_default(),
            form.contains_key(&format!("j{}", m.id)),
        ),
        _ => match saved {
            Some(s) => (
                s.winner_id.to_string(),
                match (s.sets_winner, s.sets_loser) {
                    (Some(w), Some(l)) => format!("{w}-{l}"),
                    _ => String::new(),
                },
                s.joker,
            ),
            None => (String::new(), String::new(), false),
        },
    };
    let winner_name = match winner.parse::<i64>().ok() {
        Some(id) if m.player1_id == Some(id) => m.player1.clone().unwrap_or_default(),
        Some(id) if m.player2_id == Some(id) => m.player2.clone().unwrap_or_default(),
        _ => String::new(),
    };
    MatchView {
        id: m.id,
        round: round_name(m.round),
        round_no: m.round,
        best_of: m.best_of,
        player1_id: m.player1_id.map(|i| i.to_string()).unwrap_or_default(),
        player2_id: m.player2_id.map(|i| i.to_string()).unwrap_or_default(),
        player1: m.player1.clone().unwrap_or_else(|| "?".to_owned()),
        player2: m.player2.clone().unwrap_or_else(|| "?".to_owned()),
        start: m.start_at.map(format_dutch_short).unwrap_or_default(),
        open,
        scores: possible_scores(m.best_of)
            .into_iter()
            .map(|(w, l)| format!("{w}-{l}"))
            .collect(),
        winner,
        score,
        joker,
        result: match (m.sets1, m.sets2, m.status.as_str()) {
            (Some(a), Some(b), "finished") => Some(format!("{a}-{b}")),
            _ => None,
        },
        winner_name,
        points: match_points(scoring, m, saved).map(format_number),
        error: None,
    }
}

async fn build_page<'a>(
    state: &AppState,
    user: &'a User,
    csrf: &'a str,
    submitted: Option<&HashMap<String, String>>,
) -> AppResult<PredictPage<'a>> {
    let mut page = PredictPage {
        user: Some(user),
        csrf,
        unavailable: true,
        open_sessions: Vec::new(),
        past_sessions: Vec::new(),
        jokers_per_round: 1,
        errors: Vec::new(),
        notice: None,
    };
    let Some(t) = tournament::current(&state.db).await? else {
        return Ok(page);
    };
    let scoring = tournament::scoring(&state.db, t.id).await?;
    page.jokers_per_round = scoring.get("prediction.jokers_per_round").round() as i64;
    let matches = predictions::matches(&state.db, t.id).await?;
    let saved = predictions::saved(&state.db, t.id, user.id).await?;
    let ts = now();

    let mut sessions: BTreeMap<i64, (String, Vec<MatchView>, bool)> = BTreeMap::new();
    for m in matches
        .iter()
        .filter(|m| m.player1_id.is_some() && m.player2_id.is_some())
    {
        let (key, label) = session_of(m.start_at);
        let v = view(m, saved.get(&m.id), submitted, &scoring, ts);
        let entry = sessions.entry(key).or_insert((label, Vec::new(), false));
        entry.2 |= v.open;
        entry.1.push(v);
    }
    page.unavailable = sessions.is_empty();
    for (_, (label, matches, open)) in sessions {
        let session = SessionView { label, matches };
        if open {
            page.open_sessions.push(session);
        } else {
            page.past_sessions.push(session);
        }
    }
    page.past_sessions.reverse();
    Ok(page)
}

pub async fn show(
    State(state): State<AppState>,
    CurrentUser(user): CurrentUser,
    csrf: CsrfToken,
) -> AppResult<Response> {
    render(&build_page(&state, &user, csrf.value(), None).await?)
}

pub async fn save(
    State(state): State<AppState>,
    CurrentUser(user): CurrentUser,
    csrf: CsrfToken,
    Form(form): Form<HashMap<String, String>>,
) -> AppResult<Response> {
    csrf.verify(form.get("csrf").map_or("", String::as_str))?;
    let Some(t) = tournament::current(&state.db).await? else {
        return render(&build_page(&state, &user, csrf.value(), None).await?);
    };
    let scoring = tournament::scoring(&state.db, t.id).await?;
    let matches = predictions::matches(&state.db, t.id).await?;
    let saved = predictions::saved(&state.db, t.id, user.id).await?;
    let ts = now();

    // The form lists its matches as `m<id>`; only open ones may change. A
    // match with a mistake is reported on the match and skipped; the others
    // are still saved.
    let mut changes: Vec<(i64, Option<PredictionInput>)> = Vec::new();
    let mut match_errors: HashMap<i64, String> = HashMap::new();
    let mut skipped_closed = false;
    for m in &matches {
        if !form.contains_key(&format!("m{}", m.id)) {
            continue;
        }
        if !m.is_open_at(ts) {
            skipped_closed = true;
            continue;
        }
        let raw = RawPrediction {
            winner: form.get(&format!("w{}", m.id)).cloned().unwrap_or_default(),
            score: form.get(&format!("s{}", m.id)).cloned().unwrap_or_default(),
            joker: form.contains_key(&format!("j{}", m.id)),
        };
        match parse_prediction(m, &raw) {
            Ok(p) => changes.push((m.id, p)),
            Err(message) => {
                match_errors.insert(m.id, message);
            }
        }
    }

    // Jokers: those on matches outside this form keep counting.
    let round_of: HashMap<i64, i64> = matches.iter().map(|m| (m.id, m.round)).collect();
    let changed: std::collections::HashSet<i64> = changes.iter().map(|(id, _)| *id).collect();
    let kept: Vec<i64> = saved
        .iter()
        .filter(|(id, s)| s.joker && !changed.contains(id))
        .filter_map(|(id, _)| round_of.get(id).copied())
        .collect();
    let new: Vec<i64> = changes
        .iter()
        .filter_map(|(_, p)| p.as_ref())
        .filter(|p| p.joker)
        .filter_map(|p| round_of.get(&p.match_id).copied())
        .collect();
    let per_round = scoring.get("prediction.jokers_per_round").max(0.0).round() as usize;
    if let Err(message) = check_jokers(&kept, &new, per_round) {
        // Too many jokers: which one to drop is the participant's choice, so
        // nothing is saved.
        let mut page = build_page(&state, &user, csrf.value(), Some(&form)).await?;
        page.errors = vec![format!("{message} Er is niets opgeslagen.")];
        return render(&page);
    }

    predictions::save(&state.db, user.id, &changes).await?;
    let saved_count = changes.len();
    let mut page = if match_errors.is_empty() {
        build_page(&state, &user, csrf.value(), None).await?
    } else {
        // Keep what was entered, so the participant only has to fix the marked matches.
        let mut page = build_page(&state, &user, csrf.value(), Some(&form)).await?;
        for m in page
            .open_sessions
            .iter_mut()
            .flat_map(|s| s.matches.iter_mut())
        {
            m.error = match_errors.remove(&m.id);
        }
        let count = page
            .open_sessions
            .iter()
            .flat_map(|s| &s.matches)
            .filter(|m| m.error.is_some())
            .count();
        page.errors.push(if count == 1 {
            "1 partij is niet opgeslagen; zie de rode melding hieronder.".to_owned()
        } else {
            format!("{count} partijen zijn niet opgeslagen; zie de rode meldingen hieronder.")
        });
        page
    };
    if skipped_closed {
        page.errors.push(
            "Sommige partijen waren al begonnen; die voorspellingen zijn niet gewijzigd."
                .to_owned(),
        );
    }
    page.notice = if page.errors.is_empty() {
        Some("Je voorspellingen zijn opgeslagen.")
    } else if saved_count > 0 {
        Some("De andere partijen zijn opgeslagen.")
    } else {
        None
    };
    render(&page)
}
