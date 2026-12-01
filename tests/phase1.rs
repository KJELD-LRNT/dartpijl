//! Phase 1: tournament setup, draw import, team picking and bonus questions.

mod common;

use axum::http::StatusCode;
use common::*;

fn sample_csv() -> String {
    let mut csv = String::from("ronde;slot;speler1;seed1;speler2;seed2;start_at\n");
    for slot in 1..=64 {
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
            "1;{slot};Speler {slot};{seed};Uitdager {slot};{other};2030-12-11 19:00\n"
        ));
    }
    csv
}

fn encode(value: &str) -> String {
    value
        .bytes()
        .map(|b| match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' => (b as char).to_string(),
            b' ' => "+".to_owned(),
            _ => format!("%{b:02X}"),
        })
        .collect()
}

struct Setup {
    t: TestApp,
    admin: String,
    csrf: String,
}

/// Admin on the tailnet creates a tournament with a future deadline and
/// imports the draw.
async fn setup() -> Setup {
    let t = test_app("100.100.1.1:5000").await;
    let token = invite(&t.state, true).await;
    let admin = register(&t, &token, "admin@example.nl").await;
    let csrf = csrf_value(admin.split("; ").next().expect("csrf")).to_owned();

    let form = format!(
        "csrf={csrf}&name=WK+Test&start_at=2030-12-11T13%3A30&deadline_at=2030-12-11T13%3A30"
    );
    let reply = send(&t.app, post("/admin/toernooi", &admin, &form)).await;
    assert_eq!(reply.status, StatusCode::OK);
    assert!(reply.body.contains("Toernooi aangemaakt"), "{}", reply.body);

    let form = format!("csrf={csrf}&csv={}", encode(&sample_csv()));
    let reply = send(&t.app, post("/admin/import", &admin, &form)).await;
    assert!(
        reply.body.contains("Loting geïmporteerd: 64 partijen"),
        "{}",
        reply.body
    );
    Setup { t, admin, csrf }
}

async fn players_in(t: &TestApp, category: &str) -> Vec<i64> {
    sqlx::query_scalar::<_, i64>("SELECT id FROM players WHERE category = ? ORDER BY id")
        .bind(category)
        .fetch_all(&t.state.db)
        .await
        .expect("players")
}

async fn full_team(t: &TestApp) -> Vec<i64> {
    let mut picks = Vec::new();
    for c in ["A", "B", "C", "D", "E", "F"] {
        picks.extend(players_in(t, c).await.into_iter().take(2));
    }
    picks
}

fn team_form(csrf: &str, picks: &[i64], captain: Option<i64>) -> String {
    let mut form = format!("csrf={csrf}");
    for p in picks {
        form.push_str(&format!("&player={p}"));
    }
    if let Some(c) = captain {
        form.push_str(&format!("&captain={c}"));
    }
    form
}

#[tokio::test]
async fn import_builds_the_knockout_tree() {
    let s = setup().await;
    let db = &s.t.state.db;
    let players: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM players")
        .fetch_one(db)
        .await
        .expect("count");
    assert_eq!(players, 128);
    let per_round: Vec<(i64, i64, i64)> = sqlx::query_as(
        "SELECT round, COUNT(*), MIN(best_of) FROM matches GROUP BY round ORDER BY round",
    )
    .fetch_all(db)
    .await
    .expect("rounds");
    assert_eq!(
        per_round,
        vec![
            (1, 64, 5),
            (2, 32, 5),
            (3, 16, 7),
            (4, 8, 7),
            (5, 4, 9),
            (6, 2, 11),
            (7, 1, 13)
        ]
    );
    // Slots 1 and 2 of round 1 feed slot 1 of round 2; the final has no successor.
    let next: Vec<(i64, Option<i64>)> = sqlx::query_as(
        "SELECT m.slot, n.slot FROM matches m LEFT JOIN matches n ON n.id = m.next_match_id
         WHERE m.round IN (1, 7) ORDER BY m.round, m.slot LIMIT 3",
    )
    .fetch_all(db)
    .await
    .expect("next");
    assert_eq!(next[..2], [(1, Some(1)), (2, Some(1))]);
    let final_next: Option<i64> =
        sqlx::query_scalar("SELECT next_match_id FROM matches WHERE round = 7")
            .fetch_one(db)
            .await
            .expect("final");
    assert_eq!(final_next, None);
    // Categories from seeds and letters.
    for (category, count) in [("A", 8), ("B", 8), ("C", 16), ("E", 22), ("F", 21)] {
        assert_eq!(
            players_in(&s.t, category).await.len(),
            count,
            "category {category}"
        );
    }

    // A second import without "replace" is refused.
    let form = format!("csrf={}&csv={}", s.csrf, encode(&sample_csv()));
    let reply = send(&s.t.app, post("/admin/import", &s.admin, &form)).await;
    assert!(reply.body.contains("Er is al een loting"));
    // With replace it works while no teams exist.
    let reply = send(
        &s.t.app,
        post("/admin/import", &s.admin, &format!("{form}&replace=1")),
    )
    .await;
    assert!(reply.body.contains("Loting geïmporteerd"), "{}", reply.body);
}

#[tokio::test]
async fn invalid_draw_shows_dutch_errors() {
    let s = setup().await;
    let form = format!(
        "csrf={}&csv={}",
        s.csrf,
        encode("1;1;A;1;B;;\n1;3;C;1;D;;nu\n")
    );
    let reply = send(&s.t.app, post("/admin/import", &s.admin, &form)).await;
    assert!(reply.body.contains("ongeldige starttijd"), "{}", reply.body);
}

#[tokio::test]
async fn admin_can_change_a_category() {
    let s = setup().await;
    let id = players_in(&s.t, "D").await[0];
    let form = format!("csrf={}&name=Nieuwe+Naam&country=NED&category=F", s.csrf);
    let reply = send(
        &s.t.app,
        post(&format!("/admin/spelers/{id}"), &s.admin, &form),
    )
    .await;
    assert_eq!(reply.status, StatusCode::SEE_OTHER);
    let (name, category): (String, String) =
        sqlx::query_as("SELECT name, category FROM players WHERE id = ?")
            .bind(id)
            .fetch_one(&s.t.state.db)
            .await
            .expect("player");
    assert_eq!((name.as_str(), category.as_str()), ("Nieuwe Naam", "F"));
    let page = send(&s.t.app, get("/admin/spelers", &s.admin)).await;
    assert!(page.body.contains("Nieuwe Naam"));
}

#[tokio::test]
async fn participant_picks_a_team_until_the_deadline() {
    let s = setup().await;
    let token = invite(&s.t.state, false).await;
    let user = register(&s.t, &token, "piet@example.nl").await;
    let csrf = csrf_value(user.split("; ").next().expect("csrf")).to_owned();

    let page = send(&s.t.app, get("/team", &user)).await;
    assert_eq!(page.status, StatusCode::OK);
    assert!(page.body.contains("Categorie F"));
    assert!(page.body.contains("Speler 1"));

    // Incomplete team: errors, nothing saved.
    let mut picks = full_team(&s.t).await;
    let captain = picks[0];
    let short = &picks[..11];
    let reply = send(
        &s.t.app,
        post("/team", &user, &team_form(&csrf, short, Some(captain))),
    )
    .await;
    assert!(
        reply
            .body
            .contains("Categorie F: kies precies 2 spelers (nu 1)"),
        "{}",
        reply.body
    );

    // Captain outside the team.
    let outsider = players_in(&s.t, "A").await[5];
    let reply = send(
        &s.t.app,
        post("/team", &user, &team_form(&csrf, &picks, Some(outsider))),
    )
    .await;
    assert!(reply.body.contains("Je aanvoerder moet in je team zitten"));

    // Complete team.
    let reply = send(
        &s.t.app,
        post("/team", &user, &team_form(&csrf, &picks, Some(captain))),
    )
    .await;
    assert!(
        reply.body.contains("Je team is opgeslagen"),
        "{}",
        reply.body
    );
    let count: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM team_picks")
        .fetch_one(&s.t.state.db)
        .await
        .expect("count");
    assert_eq!(count, 12);
    let home = send(&s.t.app, get("/", &user)).await;
    assert!(home.body.contains("Je team is ingediend"));

    // The draw can no longer be replaced.
    let form = format!("csrf={}&csv={}&replace=1", s.csrf, encode(&sample_csv()));
    let reply = send(&s.t.app, post("/admin/import", &s.admin, &form)).await;
    assert!(reply.body.contains("Er zijn al teams gekozen"));

    // After the deadline nothing changes, whatever is posted.
    sqlx::query("UPDATE tournaments SET deadline_at = 0")
        .execute(&s.t.state.db)
        .await
        .expect("deadline");
    picks[0] = outsider;
    let reply = send(
        &s.t.app,
        post("/team", &user, &team_form(&csrf, &picks, Some(outsider))),
    )
    .await;
    assert!(
        reply
            .body
            .contains("De deadline is voorbij; je team staat vast")
    );
    let captain_now: Option<i64> = sqlx::query_scalar("SELECT captain_id FROM teams")
        .fetch_one(&s.t.state.db)
        .await
        .expect("team");
    assert_eq!(captain_now, Some(captain));

    // Scoring is locked too.
    let reply = send(
        &s.t.app,
        post(
            "/admin/scoring",
            &s.admin,
            &format!("csrf={}&team.round_points.1=50", s.csrf),
        ),
    )
    .await;
    assert!(reply.body.contains("de puntentelling ligt vast"));
}

#[tokio::test]
async fn bonus_answers_are_validated_and_locked() {
    let s = setup().await;
    let token = invite(&s.t.state, false).await;
    let user = register(&s.t, &token, "kees@example.nl").await;
    let csrf = csrf_value(user.split("; ").next().expect("csrf")).to_owned();
    let db = &s.t.state.db;
    let id = |code: &'static str| async move {
        sqlx::query_scalar::<_, i64>("SELECT id FROM bonus_questions WHERE code = ?")
            .bind(code)
            .fetch_one(db)
            .await
            .expect("question")
    };
    let champion = id("champion").await;
    let finish = id("highest_finish").await;
    let nine = id("nine_darter").await;
    let finalists = id("finalists").await;
    let a = players_in(&s.t, "A").await;

    let page = send(&s.t.app, get("/bonus", &user)).await;
    assert!(page.body.contains("Wie wordt wereldkampioen?"));

    let bad = format!("csrf={csrf}&q{champion}={}&q{finish}=169&q{nine}=yes", a[0]);
    let reply = send(&s.t.app, post("/bonus", &user, &bad)).await;
    assert!(
        reply.body.contains("169 is geen mogelijke uitgooi"),
        "{}",
        reply.body
    );
    let saved: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM bonus_answers")
        .fetch_one(db)
        .await
        .expect("count");
    assert_eq!(saved, 0, "nothing is saved when one answer is invalid");

    let good = format!(
        "csrf={csrf}&q{champion}={}&q{finish}=170&q{nine}=yes&q{finalists}={}&q{finalists}_b={}",
        a[0], a[2], a[1]
    );
    let reply = send(&s.t.app, post("/bonus", &user, &good)).await;
    assert!(
        reply.body.contains("Je antwoorden zijn opgeslagen"),
        "{}",
        reply.body
    );
    let stored: String =
        sqlx::query_scalar("SELECT answer FROM bonus_answers WHERE question_id = ?")
            .bind(finalists)
            .fetch_one(db)
            .await
            .expect("answer");
    assert_eq!(stored, format!("{},{}", a[1], a[2]));
    let home = send(&s.t.app, get("/", &user)).await;
    assert!(
        home.body.contains("4 van 7 bonusvragen beantwoord"),
        "{}",
        home.body
    );

    // Closed questions keep their answer.
    sqlx::query("UPDATE bonus_questions SET closes_at = 0")
        .execute(db)
        .await
        .expect("close");
    let change = format!("csrf={csrf}&q{champion}={}", a[3]);
    let reply = send(&s.t.app, post("/bonus", &user, &change)).await;
    assert!(reply.body.contains("al gesloten"));
    let stored: String =
        sqlx::query_scalar("SELECT answer FROM bonus_answers WHERE question_id = ?")
            .bind(champion)
            .fetch_one(db)
            .await
            .expect("answer");
    assert_eq!(stored, a[0].to_string());
    let page = send(&s.t.app, get("/bonus", &user)).await;
    assert!(
        page.body
            .contains("Jouw antwoord: <strong>Speler 1</strong>"),
        "{}",
        page.body
    );
}

#[tokio::test]
async fn deadline_moves_bonus_questions_along() {
    let s = setup().await;
    let form = format!(
        "csrf={}&name=WK+Test&start_at=2030-12-11T13%3A30&deadline_at=2030-12-12T20%3A00",
        s.csrf
    );
    let reply = send(&s.t.app, post("/admin/toernooi", &s.admin, &form)).await;
    assert!(reply.body.contains("Toernooi opgeslagen"));
    let closes: Vec<i64> = sqlx::query_scalar("SELECT DISTINCT closes_at FROM bonus_questions")
        .fetch_all(&s.t.state.db)
        .await
        .expect("closes");
    // 2030-12-12 20:00 CET = 19:00 UTC
    assert_eq!(closes, vec![1_923_332_400]);
}
