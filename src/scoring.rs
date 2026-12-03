//! The scoring engine: pure functions from results and entries to points.
//!
//! Nothing here touches the database. `standings.rs` loads the input, calls
//! [`standings`] and writes the cache.

use std::collections::{HashMap, HashSet};

use crate::tournament::Scoring;

/// Code of the tiebreaker bonus question (180's in the final).
pub const TIEBREAK_CODE: &str = "tiebreak_final_180s";

/// A finished match.
#[derive(Debug, Clone)]
pub struct MatchResult {
    pub id: i64,
    pub round: i64,
    pub winner_id: i64,
    pub winner_sets: i64,
    pub loser_sets: i64,
}

#[derive(Debug, Clone)]
pub struct TeamEntry {
    pub picks: Vec<i64>,
    pub captain_id: Option<i64>,
    pub submitted_at: Option<i64>,
}

#[derive(Debug, Clone)]
pub struct PredictionEntry {
    pub match_id: i64,
    pub winner_id: i64,
    pub sets_winner: Option<i64>,
    pub sets_loser: Option<i64>,
    pub joker: bool,
}

#[derive(Debug, Clone)]
pub struct Entry {
    pub user_id: i64,
    pub name: String,
    pub team: Option<TeamEntry>,
    pub predictions: Vec<PredictionEntry>,
    /// question id -> encoded answer (see `bonus_answers.answer`).
    pub answers: HashMap<i64, String>,
}

#[derive(Debug, Clone)]
pub struct BonusQuestion {
    pub id: i64,
    pub code: Option<String>,
    pub kind: String,
    pub rule: String,
    pub points: f64,
    pub points_near: Option<f64>,
    pub margin: Option<i64>,
    /// The correct answer, if known (admin-set or derived from results).
    pub correct: Option<String>,
}

pub struct Input<'a> {
    pub scoring: &'a Scoring,
    /// player id -> category A–F.
    pub categories: &'a HashMap<i64, char>,
    /// Finished matches only.
    pub matches: &'a [MatchResult],
    pub questions: &'a [BonusQuestion],
    pub entries: &'a [Entry],
}

#[derive(Debug, Clone, PartialEq)]
pub struct Score {
    pub user_id: i64,
    pub name: String,
    pub team: f64,
    pub predictions: f64,
    pub bonus: f64,
    pub total: f64,
    /// 1-based; shared by equal totals until the tiebreaker is known.
    pub rank: i64,
}

/// Round to cents so float noise never decides a ranking.
fn round2(value: f64) -> f64 {
    (value * 100.0).round() / 100.0
}

// ---------------------------------------------------------------------------
// Team
// ---------------------------------------------------------------------------

/// Points for one picked player winning a match in `round`.
pub fn team_match_points(scoring: &Scoring, round: i64, category: char, captain: bool) -> f64 {
    let base = scoring.get(&format!("team.round_points.{round}"));
    let factor = scoring.get(&format!("team.category_factor.{category}"));
    let captain_factor = if captain {
        scoring.get(&format!("team.captain_multiplier.{round}"))
    } else {
        1.0
    };
    base * factor * captain_factor
}

pub fn team_points(
    scoring: &Scoring,
    categories: &HashMap<i64, char>,
    matches: &[MatchResult],
    team: &TeamEntry,
) -> f64 {
    let picks: HashSet<i64> = team.picks.iter().copied().collect();
    matches
        .iter()
        .filter(|m| picks.contains(&m.winner_id))
        .map(|m| {
            let category = categories.get(&m.winner_id).copied().unwrap_or('A');
            team_match_points(
                scoring,
                m.round,
                category,
                team.captain_id == Some(m.winner_id),
            )
        })
        .sum()
}

// ---------------------------------------------------------------------------
// Predictions
// ---------------------------------------------------------------------------

/// Points for one prediction, before the joker.
pub fn prediction_points(
    scoring: &Scoring,
    prediction: &PredictionEntry,
    result: &MatchResult,
) -> f64 {
    if prediction.winner_id != result.winner_id {
        return 0.0;
    }
    let mut points = scoring.get("prediction.correct_winner");
    if prediction.sets_winner == Some(result.winner_sets)
        && prediction.sets_loser == Some(result.loser_sets)
    {
        points += scoring.get("prediction.exact_score");
    }
    points
}

pub fn predictions_points(
    scoring: &Scoring,
    matches: &[MatchResult],
    predictions: &[PredictionEntry],
) -> f64 {
    let results: HashMap<i64, &MatchResult> = matches.iter().map(|m| (m.id, m)).collect();
    let jokers_per_round = scoring.get("prediction.jokers_per_round").max(0.0);
    let multiplier = scoring.get("prediction.joker_multiplier");

    // Defence in depth: only the first N jokers per round (by match id) count.
    let mut sorted: Vec<&PredictionEntry> = predictions.iter().collect();
    sorted.sort_by_key(|p| p.match_id);
    let mut jokers_used: HashMap<i64, f64> = HashMap::new();
    let mut total = 0.0;
    for p in sorted {
        let Some(result) = results.get(&p.match_id) else {
            continue;
        };
        let mut points = prediction_points(scoring, p, result);
        if p.joker {
            let used = jokers_used.entry(result.round).or_insert(0.0);
            if *used < jokers_per_round {
                *used += 1.0;
                points *= multiplier;
            }
        }
        total += points;
    }
    total
}

// ---------------------------------------------------------------------------
// Bonus questions
// ---------------------------------------------------------------------------

fn parse_number(text: &str) -> Option<i64> {
    text.trim().parse().ok()
}

/// Points per entry for one question. `answers` holds every entry's answer,
/// because "closest" depends on the others.
pub fn bonus_question_points(
    question: &BonusQuestion,
    answers: &[(i64, &str)],
) -> HashMap<i64, f64> {
    let mut points = HashMap::new();
    // The tiebreaker only orders equal totals; it is never worth points.
    if question.code.as_deref() == Some(TIEBREAK_CODE) {
        return points;
    }
    let Some(correct) = question.correct.as_deref() else {
        return points;
    };
    match (question.kind.as_str(), question.rule.as_str()) {
        ("number", "closest") => {
            let Some(target) = parse_number(correct) else {
                return points;
            };
            let distances: Vec<(i64, i64)> = answers
                .iter()
                .filter_map(|(user, a)| parse_number(a).map(|n| (*user, (n - target).abs())))
                .collect();
            let Some(best) = distances.iter().map(|(_, d)| *d).min() else {
                return points;
            };
            for (user, distance) in distances {
                if distance == best {
                    points.insert(user, question.points);
                } else if let (Some(near), Some(margin)) = (question.points_near, question.margin)
                    && distance <= margin
                {
                    points.insert(user, near);
                }
            }
        }
        ("two_players", _) => {
            let correct: HashSet<&str> = correct.split(',').map(str::trim).collect();
            for (user, answer) in answers {
                let picked: HashSet<&str> = answer.split(',').map(str::trim).collect();
                let hits = picked.intersection(&correct).count();
                if hits > 0 {
                    // At most two hits; exact in f64.
                    points.insert(*user, question.points * if hits >= 2 { 2.0 } else { 1.0 });
                }
            }
        }
        _ => {
            for (user, answer) in answers {
                if answer.trim() == correct.trim() {
                    points.insert(*user, question.points);
                }
            }
        }
    }
    points
}

/// Distance of an entry's tiebreak answer to the real number, if both known.
fn tiebreak_distance(questions: &[BonusQuestion], entry: &Entry) -> Option<i64> {
    let q = questions
        .iter()
        .find(|q| q.code.as_deref() == Some(TIEBREAK_CODE))?;
    let target = parse_number(q.correct.as_deref()?)?;
    let answer = parse_number(entry.answers.get(&q.id)?)?;
    Some((answer - target).abs())
}

fn tiebreak_known(questions: &[BonusQuestion]) -> bool {
    questions
        .iter()
        .any(|q| q.code.as_deref() == Some(TIEBREAK_CODE) && q.correct.is_some())
}

// ---------------------------------------------------------------------------
// Standings
// ---------------------------------------------------------------------------

/// Score every entry and rank them.
///
/// Order: total (desc). Once the tiebreaker is known: distance to the number
/// of 180's in the final (asc, no answer last), then earliest team
/// submission. Before that, equal totals share a rank.
pub fn standings(input: &Input<'_>) -> Vec<Score> {
    let mut bonus_by_user: HashMap<i64, f64> = HashMap::new();
    for q in input.questions {
        let answers: Vec<(i64, &str)> = input
            .entries
            .iter()
            .filter_map(|e| e.answers.get(&q.id).map(|a| (e.user_id, a.as_str())))
            .collect();
        for (user, points) in bonus_question_points(q, &answers) {
            *bonus_by_user.entry(user).or_default() += points;
        }
    }

    let mut rows: Vec<(Score, Option<i64>, Option<i64>)> = input
        .entries
        .iter()
        .map(|e| {
            let team = e.team.as_ref().map_or(0.0, |t| {
                team_points(input.scoring, input.categories, input.matches, t)
            });
            let predictions = predictions_points(input.scoring, input.matches, &e.predictions);
            let bonus = bonus_by_user.get(&e.user_id).copied().unwrap_or(0.0);
            let score = Score {
                user_id: e.user_id,
                name: e.name.clone(),
                team: round2(team),
                predictions: round2(predictions),
                bonus: round2(bonus),
                total: round2(team + predictions + bonus),
                rank: 0,
            };
            let submitted = e.team.as_ref().and_then(|t| t.submitted_at);
            (score, tiebreak_distance(input.questions, e), submitted)
        })
        .collect();

    let use_tiebreak = tiebreak_known(input.questions);
    let key = |row: &(Score, Option<i64>, Option<i64>)| {
        if use_tiebreak {
            (row.1.unwrap_or(i64::MAX), row.2.unwrap_or(i64::MAX))
        } else {
            (0, 0)
        }
    };
    rows.sort_by(|a, b| {
        b.0.total
            .total_cmp(&a.0.total)
            .then_with(|| key(a).cmp(&key(b)))
            .then_with(|| a.0.name.to_lowercase().cmp(&b.0.name.to_lowercase()))
    });

    let mut scores = Vec::with_capacity(rows.len());
    let mut previous: Option<(f64, (i64, i64))> = None;
    let mut rank = 0;
    for (position, row) in (1_i64..).zip(&rows) {
        let current = (row.0.total, key(row));
        if previous != Some(current) {
            rank = position;
        }
        previous = Some(current);
        scores.push(Score {
            rank,
            ..row.0.clone()
        });
    }
    scores
}

/// Competition ranking ("1, 1, 3") on totals alone, rounded to cents.
pub fn competition_ranks(totals: &[(i64, f64)]) -> HashMap<i64, i64> {
    let mut sorted: Vec<(i64, f64)> = totals.iter().map(|(u, t)| (*u, round2(*t))).collect();
    sorted.sort_by(|a, b| b.1.total_cmp(&a.1));
    let mut ranks = HashMap::new();
    let mut rank = 0;
    let mut previous: Option<f64> = None;
    for (position, (user, total)) in (1_i64..).zip(sorted) {
        if previous != Some(total) {
            rank = position;
        }
        previous = Some(total);
        ranks.insert(user, rank);
    }
    ranks
}

// ---------------------------------------------------------------------------
// Derived bonus answers
// ---------------------------------------------------------------------------

/// What the results already tell us about the built-in questions.
#[derive(Debug, Clone, Default)]
pub struct TournamentFacts {
    /// Players of the final, once both are known.
    pub finalists: Option<(i64, i64)>,
    /// Winner of the final, once played.
    pub champion: Option<i64>,
    /// Totals over all match stats; only meaningful once the final is played.
    pub total_180s: i64,
    pub highest_finish: Option<i64>,
    pub nine_darter: bool,
    /// 180's in the final (sum of both players).
    pub final_180s: Option<i64>,
}

/// Correct answer per question code, derived from the facts. Answers that
/// depend on the whole tournament only appear once the final is played,
/// except "nine darter: yes", which is certain as soon as one is thrown.
pub fn derived_answers(facts: &TournamentFacts) -> HashMap<&'static str, String> {
    let mut answers = HashMap::new();
    if let Some((a, b)) = facts.finalists {
        let (low, high) = if a < b { (a, b) } else { (b, a) };
        answers.insert("finalists", format!("{low},{high}"));
    }
    if facts.nine_darter {
        answers.insert("nine_darter", "yes".to_owned());
    }
    if let Some(champion) = facts.champion {
        answers.insert("champion", champion.to_string());
        answers.insert("total_180s", facts.total_180s.to_string());
        if let Some(finish) = facts.highest_finish {
            answers.insert("highest_finish", finish.to_string());
        }
        if !facts.nine_darter {
            answers.insert("nine_darter", "no".to_owned());
        }
        if let Some(n) = facts.final_180s {
            answers.insert(TIEBREAK_CODE, n.to_string());
        }
    }
    answers
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scoring() -> Scoring {
        Scoring::defaults()
    }

    fn result(id: i64, round: i64, winner: i64, ws: i64, ls: i64) -> MatchResult {
        MatchResult {
            id,
            round,
            winner_id: winner,
            winner_sets: ws,
            loser_sets: ls,
        }
    }

    fn prediction(
        match_id: i64,
        winner: i64,
        score: Option<(i64, i64)>,
        joker: bool,
    ) -> PredictionEntry {
        PredictionEntry {
            match_id,
            winner_id: winner,
            sets_winner: score.map(|s| s.0),
            sets_loser: score.map(|s| s.1),
            joker,
        }
    }

    // --- team ---------------------------------------------------------------

    #[test]
    fn round_points_follow_the_table() {
        let s = scoring();
        let expected = [5.0, 10.0, 15.0, 20.0, 30.0, 40.0, 60.0];
        for (round, points) in (1..=7).zip(expected) {
            assert_eq!(
                team_match_points(&s, round, 'A', false),
                points,
                "round {round}"
            );
        }
    }

    #[test]
    fn category_factor_applies_to_base_points() {
        let s = scoring();
        let expected = [
            ('A', 5.0),
            ('B', 6.25),
            ('C', 7.5),
            ('D', 8.75),
            ('E', 10.0),
            ('F', 15.0),
        ];
        for (category, points) in expected {
            assert_eq!(
                team_match_points(&s, 1, category, false),
                points,
                "category {category}"
            );
        }
    }

    #[test]
    fn captain_counts_three_then_four_times() {
        let s = scoring();
        assert_eq!(team_match_points(&s, 1, 'A', true), 15.0);
        assert_eq!(team_match_points(&s, 4, 'A', true), 60.0);
        assert_eq!(team_match_points(&s, 5, 'A', true), 120.0);
        assert_eq!(team_match_points(&s, 7, 'A', true), 240.0);
        // Captain and category factor stack.
        assert_eq!(team_match_points(&s, 2, 'F', true), 10.0 * 3.0 * 3.0);
    }

    #[test]
    fn team_scores_every_round_its_players_win() {
        let categories = HashMap::from([(1, 'A'), (2, 'F'), (3, 'C')]);
        let matches = [
            result(10, 1, 1, 3, 0),
            result(11, 1, 2, 3, 2),
            result(12, 1, 99, 3, 1), // not in the team
            result(20, 2, 2, 3, 1),
        ];
        let team = TeamEntry {
            picks: vec![1, 2, 3],
            captain_id: Some(2),
            submitted_at: Some(0),
        };
        // 1: 5 · 1 = 5; 2 (F, captain): 5·3·3 = 45 and 10·3·3 = 90.
        assert_eq!(team_points(&scoring(), &categories, &matches, &team), 140.0);
    }

    #[test]
    fn scoring_values_can_be_overridden() {
        let s = Scoring::new(HashMap::from([
            ("team.round_points.1".to_owned(), 8.0),
            ("team.category_factor.A".to_owned(), 2.0),
        ]));
        assert_eq!(team_match_points(&s, 1, 'A', false), 16.0);
    }

    // --- predictions --------------------------------------------------------

    #[test]
    fn correct_winner_and_exact_score() {
        let s = scoring();
        let r = result(1, 1, 7, 3, 1);
        assert_eq!(
            prediction_points(&s, &prediction(1, 7, None, false), &r),
            2.0
        );
        assert_eq!(
            prediction_points(&s, &prediction(1, 7, Some((3, 2)), false), &r),
            2.0
        );
        assert_eq!(
            prediction_points(&s, &prediction(1, 7, Some((3, 1)), false), &r),
            5.0
        );
        // The exact score only counts with the right winner.
        assert_eq!(
            prediction_points(&s, &prediction(1, 8, Some((3, 1)), false), &r),
            0.0
        );
    }

    #[test]
    fn joker_doubles_one_match_per_round() {
        let s = scoring();
        let matches = [
            result(1, 1, 7, 3, 1),
            result(2, 1, 8, 3, 0),
            result(3, 2, 7, 3, 2),
        ];
        let preds = [
            prediction(1, 7, Some((3, 1)), true), // 5 × 2
            prediction(2, 8, None, true),         // second joker in round 1: ignored → 2
            prediction(3, 7, None, true),         // round 2 joker: 2 × 2
        ];
        assert_eq!(predictions_points(&s, &matches, &preds), 10.0 + 2.0 + 4.0);
    }

    #[test]
    fn unfinished_matches_score_nothing() {
        let preds = [prediction(5, 1, Some((3, 0)), true)];
        assert_eq!(predictions_points(&scoring(), &[], &preds), 0.0);
    }

    // --- bonus --------------------------------------------------------------

    fn question(kind: &str, rule: &str, code: &str, correct: Option<&str>) -> BonusQuestion {
        BonusQuestion {
            id: 1,
            code: Some(code.to_owned()),
            kind: kind.to_owned(),
            rule: rule.to_owned(),
            points: 15.0,
            points_near: Some(5.0),
            margin: Some(25),
            correct: correct.map(str::to_owned),
        }
    }

    #[test]
    fn exact_answers() {
        let q = BonusQuestion {
            points: 25.0,
            ..question("player", "exact", "champion", Some("4"))
        };
        let points = bonus_question_points(&q, &[(1, "4"), (2, "5")]);
        assert_eq!(points, HashMap::from([(1, 25.0)]));
    }

    #[test]
    fn unknown_correct_answer_scores_nothing() {
        let q = question("player", "exact", "champion", None);
        assert!(bonus_question_points(&q, &[(1, "4")]).is_empty());
    }

    #[test]
    fn finalists_score_per_correct_player() {
        let q = BonusQuestion {
            points: 10.0,
            ..question("two_players", "exact", "finalists", Some("3,8"))
        };
        let points = bonus_question_points(&q, &[(1, "3,8"), (2, "1,8"), (3, "1,2")]);
        assert_eq!(points, HashMap::from([(1, 20.0), (2, 10.0)]));
    }

    #[test]
    fn closest_number_and_margin() {
        let q = question("number", "closest", "total_180s", Some("1000"));
        let answers = [
            (1, "990"),
            (2, "1010"),
            (3, "1025"),
            (4, "1026"),
            (5, "abc"),
        ];
        let points = bonus_question_points(&q, &answers);
        // 1 and 2 share the closest (10 away); 3 is within 25; 4 is not.
        assert_eq!(points, HashMap::from([(1, 15.0), (2, 15.0), (3, 5.0)]));
    }

    #[test]
    fn derived_answers_wait_for_the_final() {
        let mut facts = TournamentFacts {
            finalists: Some((9, 3)),
            total_180s: 950,
            highest_finish: Some(170),
            ..TournamentFacts::default()
        };
        let early = derived_answers(&facts);
        assert_eq!(early.get("finalists").map(String::as_str), Some("3,9"));
        assert!(!early.contains_key("total_180s"));
        assert!(!early.contains_key("nine_darter"));

        facts.nine_darter = true;
        assert_eq!(
            derived_answers(&facts)
                .get("nine_darter")
                .map(String::as_str),
            Some("yes")
        );

        facts.nine_darter = false;
        facts.champion = Some(3);
        facts.final_180s = Some(24);
        let done = derived_answers(&facts);
        assert_eq!(done.get("champion").map(String::as_str), Some("3"));
        assert_eq!(done.get("total_180s").map(String::as_str), Some("950"));
        assert_eq!(done.get("highest_finish").map(String::as_str), Some("170"));
        assert_eq!(done.get("nine_darter").map(String::as_str), Some("no"));
        assert_eq!(done.get(TIEBREAK_CODE).map(String::as_str), Some("24"));
    }

    // --- standings ----------------------------------------------------------

    #[test]
    fn competition_ranking_shares_places() {
        let ranks = competition_ranks(&[(1, 10.0), (2, 30.0), (3, 10.0), (4, 5.0), (5, 10.001)]);
        assert_eq!(ranks[&2], 1);
        assert_eq!((ranks[&1], ranks[&3], ranks[&5]), (2, 2, 2));
        assert_eq!(ranks[&4], 5);
    }

    fn entry(user_id: i64, name: &str, picks: Vec<i64>, submitted_at: i64) -> Entry {
        Entry {
            user_id,
            name: name.to_owned(),
            team: Some(TeamEntry {
                captain_id: picks.first().copied(),
                picks,
                submitted_at: Some(submitted_at),
            }),
            predictions: Vec::new(),
            answers: HashMap::new(),
        }
    }

    #[test]
    fn totals_and_shared_ranks_before_the_tiebreak() {
        let categories = HashMap::from([(1, 'A'), (2, 'A'), (3, 'A')]);
        let matches = [result(1, 1, 1, 3, 0)];
        let entries = [
            entry(10, "Anna", vec![2], 5),
            entry(11, "Bram", vec![1], 9),
            entry(12, "Cor", vec![3], 1),
        ];
        let scoring = scoring();
        let scores = standings(&Input {
            scoring: &scoring,
            categories: &categories,
            matches: &matches,
            questions: &[],
            entries: &entries,
        });
        let summary: Vec<(&str, f64, i64)> = scores
            .iter()
            .map(|s| (s.name.as_str(), s.total, s.rank))
            .collect();
        // Bram's captain won round 1: 5 × 3. Anna and Cor share second place.
        assert_eq!(
            summary,
            vec![("Bram", 15.0, 1), ("Anna", 0.0, 2), ("Cor", 0.0, 2)]
        );
    }

    #[test]
    fn tiebreak_then_earliest_submission() {
        let tiebreak = BonusQuestion {
            id: 7,
            points: 0.0,
            ..question("number", "closest", TIEBREAK_CODE, Some("20"))
        };
        let mut a = entry(1, "Anna", vec![], 50);
        a.answers.insert(7, "25".to_owned());
        let mut b = entry(2, "Bram", vec![], 60);
        b.answers.insert(7, "19".to_owned());
        let mut c = entry(3, "Cor", vec![], 10);
        c.answers.insert(7, "21".to_owned());
        let d = entry(4, "Dirk", vec![], 1); // no tiebreak answer: last
        let scoring = scoring();
        let scores = standings(&Input {
            scoring: &scoring,
            categories: &HashMap::new(),
            matches: &[],
            questions: &[tiebreak],
            entries: &[a, b, c, d],
        });
        let order: Vec<(&str, i64)> = scores.iter().map(|s| (s.name.as_str(), s.rank)).collect();
        // Bram and Cor are both 1 away; Cor submitted earlier.
        assert_eq!(
            order,
            vec![("Cor", 1), ("Bram", 2), ("Anna", 3), ("Dirk", 4)]
        );
        assert!(
            scores.iter().all(|s| s.bonus == 0.0),
            "the tiebreaker is worth no points"
        );
    }

    #[test]
    fn all_parts_add_up() {
        let categories = HashMap::from([(1, 'E')]);
        let matches = [result(1, 1, 1, 3, 2)];
        let champion = BonusQuestion {
            id: 3,
            points: 25.0,
            ..question("player", "exact", "champion", Some("1"))
        };
        let mut e = entry(1, "Anna", vec![1], 0);
        e.team = Some(TeamEntry {
            picks: vec![1],
            captain_id: None,
            submitted_at: Some(0),
        });
        e.predictions.push(prediction(1, 1, Some((3, 2)), true));
        e.answers.insert(3, "1".to_owned());
        let scoring = scoring();
        let scores = standings(&Input {
            scoring: &scoring,
            categories: &categories,
            matches: &matches,
            questions: &[champion],
            entries: &[e],
        });
        let s = &scores[0];
        assert_eq!(
            (s.team, s.predictions, s.bonus, s.total),
            (10.0, 10.0, 25.0, 45.0)
        );
    }
}
