//! Phase 2: predictions, results, advancing winners and the standings.

mod common;

use axum::http::StatusCode;
use common::*;
use sqlx::SqlitePool;

async fn match_id(db: &SqlitePool, round: i64, slot: i64) -> i64 {
    sqlx::query_scalar("SELECT id FROM matches WHERE round = ? AND slot = ?")
        .bind(round)
        .bind(slot)
        .fetch_one(db)
        .await
        .expect("match")
}

async fn players_of(db: &SqlitePool, id: i64) -> (Option<i64>, Option<i64>) {
    sqlx::query_as("SELECT player1_id, player2_id FROM matches WHERE id = ?")
        .bind(id)
        .fetch_one(db)
        .await
        .expect("players")
}

struct Participant {
    cookies: String,
    csrf: String,
}

async fn participant(s: &Setup, email: &str) -> Participant {
    let token = invite(&s.t.state, false).await;
    let cookies = register(&s.t, &token, email).await;
    let csrf = csrf_value(cookies.split("; ").next().expect("csrf")).to_owned();
    Participant { cookies, csrf }
}

/// A full team with the given captain (must be one of the first two A's).
async fn submit_team(s: &Setup, p: &Participant, captain_index: usize) {
    let picks = full_team(&s.t).await;
    let form = team_form(&p.csrf, &picks, Some(picks[captain_index]));
    let reply = send(&s.t.app, post("/team", &p.cookies, &form)).await;
    assert!(
        reply.body.contains("Je team is opgeslagen"),
        "{}",
        reply.body
    );
}

fn result_form(csrf: &str, sets1: i64, sets2: i64, extra: &str) -> String {
    format!(
        "csrf={csrf}&round=1&start_at=2030-12-11T20%3A00&p1_sets={sets1}&p2_sets={sets2}{extra}"
    )
}

async fn standings(db: &SqlitePool) -> Vec<(String, f64, f64, f64, i64)> {
    sqlx::query_as(
        "SELECT u.name || ':' || u.email, c.team_points, c.prediction_points, c.points, c.rank
         FROM standings_cache c JOIN users u ON u.id = c.user_id ORDER BY c.rank, u.email",
    )
    .fetch_all(db)
    .await
    .expect("standings")
}

#[tokio::test]
async fn full_round_trip() {
    let s = setup().await;
    let db = s.t.state.db.clone();
    let anna = participant(&s, "anna@example.nl").await;
    let bram = participant(&s, "bram@example.nl").await;
    // Both teams contain Speler 1 (seed 1, A); Anna makes him captain.
    submit_team(&s, &anna, 0).await;
    submit_team(&s, &bram, 1).await;

    let m1 = match_id(&db, 1, 1).await;
    let m2 = match_id(&db, 1, 2).await;
    let (p1, p2) = players_of(&db, m1).await;
    let (p1, p2) = (p1.expect("p1"), p2.expect("p2"));

    // --- predictions -------------------------------------------------------
    let page = send(&s.t.app, get("/voorspellen", &anna.cookies)).await;
    assert_eq!(page.status, StatusCode::OK);
    assert!(page.body.contains("Speler 1"), "{}", page.body);

    // Two jokers in round 1 are refused.
    let form = format!(
        "csrf={}&m{m1}=1&w{m1}={p1}&s{m1}=3-1&j{m1}=1&m{m2}=1&w{m2}={}&j{m2}=1",
        anna.csrf,
        players_of(&db, m2).await.0.expect("p")
    );
    let reply = send(&s.t.app, post("/voorspellen", &anna.cookies, &form)).await;
    assert!(
        reply
            .body
            .contains("Ronde 1: je mag maar 1 joker per ronde"),
        "{}",
        reply.body
    );

    let form = format!("csrf={}&m{m1}=1&w{m1}={p1}&s{m1}=3-1&j{m1}=1", anna.csrf);
    let reply = send(&s.t.app, post("/voorspellen", &anna.cookies, &form)).await;
    assert!(
        reply.body.contains("Je voorspellingen zijn opgeslagen"),
        "{}",
        reply.body
    );
    // A joker elsewhere in round 1, from another form, still counts.
    let p_m2 = players_of(&db, m2).await.0.expect("p");
    let form = format!("csrf={}&m{m2}=1&w{m2}={p_m2}&j{m2}=1", anna.csrf);
    let reply = send(&s.t.app, post("/voorspellen", &anna.cookies, &form)).await;
    assert!(reply.body.contains("1 joker per ronde"));

    // Bram predicts the other player.
    let form = format!("csrf={}&m{m1}=1&w{m1}={p2}&s{m1}=3-0", bram.csrf);
    let reply = send(&s.t.app, post("/voorspellen", &bram.cookies, &form)).await;
    assert!(reply.body.contains("Je voorspellingen zijn opgeslagen"));

    // --- result ------------------------------------------------------------
    let form = result_form(&s.csrf, 3, 1, "&p1_180=5&p1_finish=121&p2_180=2");
    let reply = send(
        &s.t.app,
        post(&format!("/admin/uitslagen/{m1}"), &s.admin, &form),
    )
    .await;
    assert_eq!(reply.status, StatusCode::SEE_OTHER, "{}", reply.body);

    // The winner moved into round 2, slot 1, as player 1.
    let r2 = match_id(&db, 2, 1).await;
    assert_eq!(players_of(&db, r2).await, (Some(p1), None));

    // Anna: captain round 1 = 5 × 3 = 15; prediction (2 + 3) × 2 = 10.
    // Bram: Speler 1 in team, not captain = 5; wrong prediction = 0.
    let table = standings(&db).await;
    assert_eq!(table[0].1, 15.0);
    assert_eq!(table[0].2, 10.0);
    assert_eq!((table[0].3, table[0].4), (25.0, 1));
    assert!(table[0].0.contains("anna"));
    assert_eq!((table[1].3, table[1].4), (5.0, 2));

    let home = send(&s.t.app, get("/", &anna.cookies)).await;
    assert!(home.body.contains("Na 1 van 127 partijen"), "{}", home.body);
    assert!(
        home.body.contains("class=\"num total\">25<"),
        "{}",
        home.body
    );

    // The match is locked for predictions now.
    let form = format!("csrf={}&m{m1}=1&w{m1}={p2}", anna.csrf);
    let reply = send(&s.t.app, post("/voorspellen", &anna.cookies, &form)).await;
    assert!(reply.body.contains("al begonnen"));
    let page = send(&s.t.app, get("/voorspellen", &anna.cookies)).await;
    // The finished match stays in its (still open) session, with the result.
    assert!(
        page.body.contains("Uitslag: <strong>Speler 1 3-1"),
        "{}",
        page.body
    );
    assert!(page.body.contains("jouw punten: <strong>10</strong>"));

    // --- corrections -------------------------------------------------------
    // Invalid score.
    let form = result_form(&s.csrf, 3, 3, "");
    let reply = send(
        &s.t.app,
        post(&format!("/admin/uitslagen/{m1}"), &s.admin, &form),
    )
    .await;
    assert!(
        reply.body.contains("Ongeldige setstand 3-3"),
        "{}",
        reply.body
    );

    // Someone predicted the round-2 match with the old winner.
    let m3 = match_id(&db, 1, 2).await;
    let form = result_form(&s.csrf, 0, 3, "");
    let reply = send(
        &s.t.app,
        post(&format!("/admin/uitslagen/{m3}"), &s.admin, &form),
    )
    .await;
    assert_eq!(reply.status, StatusCode::SEE_OTHER);
    let form = format!("csrf={}&m{r2}=1&w{r2}={p1}", bram.csrf);
    let reply = send(&s.t.app, post("/voorspellen", &bram.cookies, &form)).await;
    assert!(
        reply.body.contains("Je voorspellingen zijn opgeslagen"),
        "{}",
        reply.body
    );

    // Flip the winner of match 1: player 2 replaces player 1 in round 2,
    // and the stale prediction disappears.
    let form = result_form(&s.csrf, 2, 3, "");
    let reply = send(
        &s.t.app,
        post(&format!("/admin/uitslagen/{m1}"), &s.admin, &form),
    )
    .await;
    assert_eq!(reply.status, StatusCode::SEE_OTHER);
    assert_eq!(players_of(&db, r2).await.0, Some(p2));
    let stale: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM predictions WHERE match_id = ?")
        .bind(r2)
        .fetch_one(&db)
        .await
        .expect("count");
    assert_eq!(stale, 0);
    // Now Bram had it right: 2 points (3-0 was not exact), Anna loses everything.
    let table = standings(&db).await;
    assert!(table[0].0.contains("bram"), "{table:?}");
    assert_eq!(table[0].2, 2.0);

    // Once round 2 has a result, match 1 cannot change winner any more.
    let form = format!("csrf={}&round=2&p1_sets=3&p2_sets=0", s.csrf);
    let reply = send(
        &s.t.app,
        post(&format!("/admin/uitslagen/{r2}"), &s.admin, &form),
    )
    .await;
    assert_eq!(reply.status, StatusCode::SEE_OTHER, "{}", reply.body);
    let form = result_form(&s.csrf, 3, 0, "");
    let reply = send(
        &s.t.app,
        post(&format!("/admin/uitslagen/{m1}"), &s.admin, &form),
    )
    .await;
    assert!(
        reply
            .body
            .contains("De volgende partij heeft al een uitslag"),
        "{}",
        reply.body
    );
    // Same winner, other score: fine.
    let form = result_form(&s.csrf, 1, 3, "");
    let reply = send(
        &s.t.app,
        post(&format!("/admin/uitslagen/{m1}"), &s.admin, &form),
    )
    .await;
    assert_eq!(reply.status, StatusCode::SEE_OTHER);

    // Clearing the round-2 result takes the winner out of round 3 again.
    let r3 = match_id(&db, 3, 1).await;
    assert!(players_of(&db, r3).await.0.is_some());
    let form = format!("csrf={}&round=2&action=clear", s.csrf);
    let reply = send(
        &s.t.app,
        post(&format!("/admin/uitslagen/{r2}"), &s.admin, &form),
    )
    .await;
    assert_eq!(reply.status, StatusCode::SEE_OTHER);
    assert_eq!(players_of(&db, r3).await.0, None);

    // Every change is in the audit log.
    let audits: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM audit_log WHERE entity = 'match'")
        .fetch_one(&db)
        .await
        .expect("audit");
    assert!(audits >= 6, "{audits}");

    let page = send(&s.t.app, get("/admin/uitslagen?ronde=1", &s.admin)).await;
    assert!(page.body.contains("Uitslagen · Ronde 1"));
}

#[tokio::test]
async fn predictions_lock_at_the_start_time() {
    let s = setup().await;
    let db = s.t.state.db.clone();
    let anna = participant(&s, "anna@example.nl").await;
    let m1 = match_id(&db, 1, 1).await;
    let (p1, _) = players_of(&db, m1).await;
    sqlx::query("UPDATE matches SET start_at = 1 WHERE id = ?")
        .bind(m1)
        .execute(&db)
        .await
        .expect("start");
    let form = format!("csrf={}&m{m1}=1&w{m1}={}", anna.csrf, p1.expect("p1"));
    let reply = send(&s.t.app, post("/voorspellen", &anna.cookies, &form)).await;
    assert!(reply.body.contains("al begonnen"));
    let count: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM predictions")
        .fetch_one(&db)
        .await
        .expect("count");
    assert_eq!(count, 0);
}

#[tokio::test]
async fn admin_sets_start_times_for_later_rounds() {
    let s = setup().await;
    let db = s.t.state.db.clone();
    let r2 = match_id(&db, 2, 1).await;
    let form = format!("csrf={}&round=2&start_at=2030-12-16T13%3A30", s.csrf);
    let reply = send(
        &s.t.app,
        post(&format!("/admin/uitslagen/{r2}"), &s.admin, &form),
    )
    .await;
    assert_eq!(reply.status, StatusCode::SEE_OTHER, "{}", reply.body);
    let start: Option<i64> = sqlx::query_scalar("SELECT start_at FROM matches WHERE id = ?")
        .bind(r2)
        .fetch_one(&db)
        .await
        .expect("start");
    // 13:30 CET = 12:30 UTC
    assert_eq!(start, Some(1_923_654_600));
}

#[tokio::test]
async fn one_form_saves_every_session_and_keeps_good_matches() {
    let s = setup().await;
    let db = s.t.state.db.clone();
    let anna = participant(&s, "anna@example.nl").await;

    // Every open session sits in the same form, so one button saves them all.
    let page = send(&s.t.app, get("/voorspellen", &anna.cookies)).await;
    assert_eq!(
        page.body.matches("action=\"/voorspellen").count(),
        1,
        "{}",
        page.body
    );

    // A mistake on one match is shown on that match; the other one is saved.
    let m1 = match_id(&db, 1, 1).await;
    let m2 = match_id(&db, 1, 2).await;
    let p1 = players_of(&db, m1).await.0.expect("p1");
    let form = format!(
        "csrf={}&m{m1}=1&w{m1}={p1}&s{m1}=3-1&m{m2}=1&s{m2}=3-0",
        anna.csrf
    );
    let reply = send(&s.t.app, post("/voorspellen", &anna.cookies, &form)).await;
    assert!(
        reply.body.contains("kies ook een winnaar"),
        "{}",
        reply.body
    );
    assert!(reply.body.contains("1 partij is niet opgeslagen"));
    assert!(reply.body.contains("has-error"));
    let saved: Vec<i64> = sqlx::query_scalar("SELECT match_id FROM predictions")
        .fetch_all(&db)
        .await
        .expect("predictions");
    assert_eq!(saved, vec![m1]);
}

#[tokio::test]
async fn assets_are_versioned_and_cached() {
    use tower::ServiceExt;
    let s = setup().await;
    let page = send(&s.t.app, get("/uitleg", "")).await;
    let version = dartpijl::routes::asset_version();
    assert!(
        page.body
            .contains(&format!("/static/dartpijl.css?v={version}")),
        "{}",
        page.body
    );
    let css =
        s.t.app
            .clone()
            .oneshot(
                axum::http::Request::get(format!("/static/dartpijl.css?v={version}"))
                    .body(axum::body::Body::empty())
                    .expect("request"),
            )
            .await
            .expect("response");
    assert!(
        css.headers()["cache-control"]
            .to_str()
            .expect("header")
            .contains("immutable")
    );
}

#[tokio::test]
async fn home_reminds_of_open_predictions_for_the_next_session() {
    let s = setup().await;
    let db = s.t.state.db.clone();
    let anna = participant(&s, "anna@example.nl").await;
    let m1 = match_id(&db, 1, 1).await;
    let m2 = match_id(&db, 1, 2).await;
    // Only matches 1 and 2 are in the next session (2030-12-11 21:00 NL).
    sqlx::query("UPDATE matches SET start_at = 1955000000")
        .execute(&db)
        .await
        .expect("later");
    sqlx::query("UPDATE matches SET start_at = 1923249600 WHERE id IN (?, ?)")
        .bind(m1)
        .bind(m2)
        .execute(&db)
        .await
        .expect("next");

    let home = send(&s.t.app, get("/", &anna.cookies)).await;
    assert!(
        home.body.contains("Vergeet je voorspellingen niet!"),
        "{}",
        home.body
    );
    assert!(
        home.body
            .contains("de 2 partijen van <strong>wo 11 dec · avond</strong>"),
        "{}",
        home.body
    );
    assert!(home.body.contains("wo 11 dec 21:00"), "{}", home.body);

    // One predicted: one to go.
    let p1 = players_of(&db, m1).await.0.expect("p");
    let form = format!("csrf={}&m{m1}=1&w{m1}={p1}", anna.csrf);
    let reply = send(&s.t.app, post("/voorspellen", &anna.cookies, &form)).await;
    assert!(reply.body.contains("Je voorspellingen zijn opgeslagen"));
    let home = send(&s.t.app, get("/", &anna.cookies)).await;
    assert!(home.body.contains("1 van de 2 partijen"), "{}", home.body);

    // Both predicted: no reminder, although later sessions are still open.
    let p2 = players_of(&db, m2).await.0.expect("p");
    let form = format!("csrf={}&m{m2}=1&w{m2}={p2}", anna.csrf);
    send(&s.t.app, post("/voorspellen", &anna.cookies, &form)).await;
    let home = send(&s.t.app, get("/", &anna.cookies)).await;
    assert!(
        !home.body.contains("Vergeet je voorspellingen"),
        "{}",
        home.body
    );
}
