//! Phase 4: visibility after the deadline, upsets, day winner, arrows per
//! session, round bonus questions, admin answers and the CSV export.

mod common;

use axum::http::StatusCode;
use common::*;
use sqlx::SqlitePool;

struct Participant {
    id: i64,
    cookies: String,
    csrf: String,
}

async fn participant(s: &Setup, email: &str, name: &str) -> Participant {
    let token = invite(&s.t.state, false).await;
    let cookies = register(&s.t, &token, email).await;
    let csrf = csrf_value(cookies.split("; ").next().expect("csrf")).to_owned();
    let id: i64 = sqlx::query_scalar("UPDATE users SET name = ? WHERE email = ? RETURNING id")
        .bind(name)
        .bind(email)
        .fetch_one(&s.t.state.db)
        .await
        .expect("user");
    Participant { id, cookies, csrf }
}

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

async fn match_at(db: &SqlitePool, round: i64, slot: i64) -> (i64, i64, i64) {
    sqlx::query_as("SELECT id, player1_id, player2_id FROM matches WHERE round = ? AND slot = ?")
        .bind(round)
        .bind(slot)
        .fetch_one(db)
        .await
        .expect("match")
}

async fn result(s: &Setup, match_id: i64, start: &str, sets1: i64, sets2: i64) {
    let form = format!(
        "csrf={}&round=1&start_at={start}&p1_sets={sets1}&p2_sets={sets2}",
        s.csrf
    );
    let reply = send(
        &s.t.app,
        post(&format!("/admin/uitslagen/{match_id}"), &s.admin, &form),
    )
    .await;
    assert_eq!(reply.status, StatusCode::SEE_OTHER, "{}", reply.body);
}

async fn close_deadline(db: &SqlitePool) {
    sqlx::query("UPDATE tournaments SET deadline_at = 1")
        .execute(db)
        .await
        .expect("deadline");
    sqlx::query("UPDATE bonus_questions SET closes_at = 1 WHERE round IS NULL")
        .execute(db)
        .await
        .expect("close");
}

#[tokio::test]
async fn others_are_hidden_until_the_deadline() {
    let s = setup().await;
    let anna = participant(&s, "anna@example.nl", "Anna").await;
    let bram = participant(&s, "bram@example.nl", "Bram").await;
    submit_team(&s, &anna, 0).await;
    submit_team(&s, &bram, 1).await;

    let page = send(&s.t.app, get("/spelers", &anna.cookies)).await;
    assert!(page.body.contains("na de deadline"));
    let page = send(
        &s.t.app,
        get(&format!("/deelnemer/{}", bram.id), &anna.cookies),
    )
    .await;
    assert!(page.body.contains("zie je na de deadline"));
    let own = send(
        &s.t.app,
        get(&format!("/deelnemer/{}", anna.id), &anna.cookies),
    )
    .await;
    assert!(own.body.contains("Speler 1"), "own team is always visible");

    // An open prediction of Anna's stays hidden even after the deadline.
    let (m1, p1, _) = match_at(&s.t.state.db, 1, 1).await;
    let form = format!("csrf={}&m{m1}=1&w{m1}={p1}&s{m1}=3-2", anna.csrf);
    send(&s.t.app, post("/voorspellen", &anna.cookies, &form)).await;
    close_deadline(&s.t.state.db).await;

    let page = send(&s.t.app, get("/spelers", &bram.cookies)).await;
    assert!(page.body.contains("100%"), "{}", page.body);
    let page = send(
        &s.t.app,
        get(&format!("/deelnemer/{}", anna.id), &bram.cookies),
    )
    .await;
    assert!(page.body.contains("Speler 1"));
    assert!(
        page.body
            .contains("Voorspellingen worden zichtbaar zodra een partij begint")
    );

    sqlx::query("UPDATE matches SET start_at = 1 WHERE id = ?")
        .bind(m1)
        .execute(&s.t.state.db)
        .await
        .expect("start");
    let page = send(
        &s.t.app,
        get(&format!("/deelnemer/{}", anna.id), &bram.cookies),
    )
    .await;
    assert!(page.body.contains("Speler 1 3-2"), "{}", page.body);
    assert_eq!(
        send(&s.t.app, get("/deelnemer/9999", &bram.cookies))
            .await
            .status,
        StatusCode::NOT_FOUND
    );
}

#[tokio::test]
async fn upsets_day_winner_and_arrows() {
    let s = setup().await;
    let db = s.t.state.db.clone();
    let anna = participant(&s, "anna@example.nl", "Anna").await;
    let bram = participant(&s, "bram@example.nl", "Bram").await;
    // Same twelve players; Anna's captain Speler 1, Bram's Speler 2.
    submit_team(&s, &anna, 0).await;
    submit_team(&s, &bram, 1).await;
    let (m1, _, u1) = match_at(&db, 1, 1).await; // Speler 1 (1) – Uitdager 1 (E)
    let (m2, _, u2) = match_at(&db, 1, 2).await; // Speler 2 (2) – Uitdager 2 (E, unseeded)

    // Session 1: Bram predicts the upset, Anna nothing.
    let form = format!("csrf={}&m{m1}=1&w{m1}={u1}", bram.csrf);
    send(&s.t.app, post("/voorspellen", &bram.cookies, &form)).await;
    // Session 2: Anna predicts the second upset exactly, with her joker.
    let form = format!("csrf={}&m{m2}=1&w{m2}={u2}&s{m2}=3-0&j{m2}=1", anna.csrf);
    let reply = send(&s.t.app, post("/voorspellen", &anna.cookies, &form)).await;
    assert!(reply.body.contains("opgeslagen"), "{}", reply.body);
    close_deadline(&db).await;

    // Session 1 (wo 11 dec, evening): Uitdager 1 (E) wins. Both get 5 × 2,
    // Bram 2 more for the prediction.
    result(&s, m1, "2030-12-11T20%3A00", 1, 3).await;
    let home = send(&s.t.app, get("/", &anna.cookies)).await;
    assert!(
        home.body
            .contains("<strong>Stunt!</strong> Uitdager 1 wint 3-1 van reekshoofd 1 Speler 1"),
        "{}",
        home.body
    );
    assert!(home.body.contains("Punten voor: Anna, Bram"));
    assert!(
        home.body
            .contains("Dagwinnaar wo 11 dec · avond:</strong> Bram met 12 punten"),
        "{}",
        home.body
    );

    // Session 2 (do 12 dec, evening): Uitdager 2 (E) wins 3-0. Both get
    // 5 × 2; Anna (2 + 3) × 2 = 10 for the joker. Anna overtakes Bram.
    result(&s, m2, "2030-12-12T20%3A00", 0, 3).await;
    let rows: Vec<(String, f64, i64, Option<i64>, f64)> = sqlx::query_as(
        "SELECT u.name, c.points, c.rank, c.previous_rank, c.session_points
         FROM standings_cache c JOIN users u ON u.id = c.user_id ORDER BY c.rank",
    )
    .fetch_all(&db)
    .await
    .expect("standings");
    assert_eq!(
        rows,
        vec![
            ("Anna".to_owned(), 30.0, 1, Some(2), 20.0),
            ("Bram".to_owned(), 22.0, 2, Some(1), 10.0),
        ]
    );
    let home = send(&s.t.app, get("/", &anna.cookies)).await;
    assert!(home.body.contains("▲1"));
    assert!(home.body.contains("▼1"));
    assert!(
        home.body
            .contains("Dagwinnaar do 12 dec · avond:</strong> Anna met 20 punten")
    );
    // Only the latest session's upsets are announced.
    assert!(home.body.contains("Uitdager 2 wint 3-0"));
    assert!(!home.body.contains("Uitdager 1 wint"));

    let page = send(&s.t.app, get("/schema", &anna.cookies)).await;
    assert!(page.body.contains("Ronde 1"));
    assert!(page.body.contains("Uitdager 2"));
}

#[tokio::test]
async fn admin_answers_and_round_bonus() {
    let s = setup().await;
    let db = s.t.state.db.clone();
    let anna = participant(&s, "anna@example.nl", "Anna").await;
    let surprise: i64 =
        sqlx::query_scalar("SELECT id FROM bonus_questions WHERE code = 'surprise'")
            .fetch_one(&db)
            .await
            .expect("question");
    let (_, _, u1) = match_at(&db, 1, 1).await;
    let form = format!("csrf={}&q{surprise}={u1}", anna.csrf);
    let reply = send(&s.t.app, post("/bonus", &anna.cookies, &form)).await;
    assert!(reply.body.contains("opgeslagen"));
    close_deadline(&db).await;

    // The admin sets the biggest surprise: Anna gets 10 points.
    let form = format!("csrf={}&action=save&answer={u1}", s.csrf);
    let reply = send(
        &s.t.app,
        post(&format!("/admin/bonus/{surprise}"), &s.admin, &form),
    )
    .await;
    assert!(reply.body.contains("Antwoord opgeslagen"), "{}", reply.body);
    let bonus: f64 =
        sqlx::query_scalar("SELECT bonus_points FROM standings_cache WHERE user_id = ?")
            .bind(anna.id)
            .fetch_one(&db)
            .await
            .expect("bonus");
    assert_eq!(bonus, 10.0);

    // A round bonus question, open after the tournament deadline.
    let form = format!(
        "csrf={}&question=Hoeveel+180%27s+in+ronde+2%3F&round=2&kind=number&rule=closest&points=5&closes_at=2030-12-20T13%3A00",
        s.csrf
    );
    let reply = send(&s.t.app, post("/admin/bonus/nieuw", &s.admin, &form)).await;
    assert!(
        reply.body.contains("Rondebonusvraag toegevoegd"),
        "{}",
        reply.body
    );
    let round_q: i64 = sqlx::query_scalar("SELECT id FROM bonus_questions WHERE round = 2")
        .fetch_one(&db)
        .await
        .expect("round question");
    let page = send(&s.t.app, get("/bonus", &anna.cookies)).await;
    assert!(page.body.contains("Rondebonus · Ronde 2"));
    let form = format!("csrf={}&q{round_q}=40&q{surprise}=1", anna.csrf);
    let reply = send(&s.t.app, post("/bonus", &anna.cookies, &form)).await;
    assert!(
        reply.body.contains("Je antwoorden zijn opgeslagen"),
        "{}",
        reply.body
    );
    assert!(
        reply.body.contains("al gesloten"),
        "the closed surprise answer is not changed"
    );

    let form = format!("csrf={}&action=save&answer=37", s.csrf);
    send(
        &s.t.app,
        post(&format!("/admin/bonus/{round_q}"), &s.admin, &form),
    )
    .await;
    let bonus: f64 =
        sqlx::query_scalar("SELECT bonus_points FROM standings_cache WHERE user_id = ?")
            .bind(anna.id)
            .fetch_one(&db)
            .await
            .expect("bonus");
    assert_eq!(bonus, 15.0, "closest answer gets the round bonus");

    // Built-in questions cannot be deleted; round questions can.
    let form = format!("csrf={}", s.csrf);
    let reply = send(
        &s.t.app,
        post(
            &format!("/admin/bonus/{surprise}/verwijderen"),
            &s.admin,
            &form,
        ),
    )
    .await;
    assert!(reply.body.contains("kun je niet verwijderen"));
    let reply = send(
        &s.t.app,
        post(
            &format!("/admin/bonus/{round_q}/verwijderen"),
            &s.admin,
            &form,
        ),
    )
    .await;
    assert!(reply.body.contains("Vraag verwijderd"));
}

#[tokio::test]
async fn csv_export_leaves_out_secrets() {
    let s = setup().await;
    let users = send(&s.t.app, get("/admin/export/users.csv", &s.admin)).await;
    assert_eq!(users.status, StatusCode::OK);
    let header = users
        .body
        .trim_start_matches('\u{feff}')
        .lines()
        .next()
        .unwrap_or_default()
        .to_owned();
    assert_eq!(header, "id;name;email;is_admin;created_at;last_seen_at");
    assert!(!users.body.contains("argon2"));
    let invites = send(&s.t.app, get("/admin/export/invites.csv", &s.admin)).await;
    assert!(!invites.body.contains("token_hash"));
    let standings = send(&s.t.app, get("/admin/export/klassement.csv", &s.admin)).await;
    assert!(
        standings
            .body
            .contains("plaats;naam;team;voorspellingen;bonus;totaal")
    );
    for missing in [
        "/admin/export/sessions.csv",
        "/admin/export/users",
        "/admin/export/x;drop.csv",
    ] {
        assert_eq!(
            send(&s.t.app, get(missing, &s.admin)).await.status,
            StatusCode::NOT_FOUND,
            "{missing}"
        );
    }
}
