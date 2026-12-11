//! The result sync against a fake provider, through the real database code.

mod common;

use std::collections::HashMap;

use axum::http::StatusCode;
use common::*;
use dartpijl::results::StatInput;
use dartpijl::sync::{self, ApiFixture, ApiPlayer, ApiStats, Source, SyncError};
use sqlx::SqlitePool;

#[derive(Default)]
struct Fake {
    days: HashMap<String, Vec<ApiFixture>>,
    stats: HashMap<i64, ApiStats>,
    /// Answer every fixtures call with HTTP 402.
    refuse: bool,
}

impl Source for Fake {
    async fn fixtures(&self, day: &str) -> Result<Vec<ApiFixture>, SyncError> {
        if self.refuse {
            return Err(SyncError::Refused {
                status: 402,
                message: "Your free trial ended.".to_owned(),
            });
        }
        Ok(self.days.get(day).cloned().unwrap_or_default())
    }
    async fn statistics(&self, id: i64) -> Result<Option<ApiStats>, SyncError> {
        Ok(Some(self.stats.get(&id).cloned().unwrap_or_default()))
    }
    fn remaining(&self) -> Option<i64> {
        Some(90)
    }
}

fn p(id: i64, name: &str) -> ApiPlayer {
    ApiPlayer {
        id,
        name: name.to_owned(),
        slug: String::new(),
    }
}

fn fx(
    id: i64,
    status: &str,
    start: i64,
    home: ApiPlayer,
    away: ApiPlayer,
    score: Option<(i64, i64)>,
) -> ApiFixture {
    ApiFixture {
        id,
        status: status.to_owned(),
        start_at: Some(start),
        start_is_session: false,
        round: "Round of 128".to_owned(),
        home,
        away,
        home_score: score.map(|s| s.0),
        away_score: score.map(|s| s.1),
    }
}

async fn row(
    db: &SqlitePool,
    slot: i64,
) -> (
    String,
    Option<i64>,
    Option<i64>,
    Option<i64>,
    Option<String>,
    Option<i64>,
) {
    sqlx::query_as(
        "SELECT status, sets1, sets2, start_at, result_source, external_id FROM matches WHERE round = 1 AND slot = ?",
    )
    .bind(slot)
    .fetch_one(db)
    .await
    .expect("match")
}

async fn logs(db: &SqlitePool) -> Vec<(String, String)> {
    sqlx::query_as("SELECT level, message FROM sync_log ORDER BY id")
        .fetch_all(db)
        .await
        .expect("log")
}

// 2030-12-11 20:00 UTC: during the evening session.
const NOW: i64 = 1_923_249_600;

#[tokio::test]
async fn results_start_times_and_safety_nets() {
    let s = setup().await;
    let db = s.t.state.db.clone();

    // Admin enters slot 6 by hand first.
    let m6: i64 = sqlx::query_scalar("SELECT id FROM matches WHERE round = 1 AND slot = 6")
        .fetch_one(&db)
        .await
        .expect("m6");
    let form = format!("csrf={}&round=1&p1_sets=3&p2_sets=2", s.csrf);
    let reply = send(
        &s.t.app,
        post(&format!("/admin/uitslagen/{m6}"), &s.admin, &form),
    )
    .await;
    assert_eq!(reply.status, StatusCode::SEE_OTHER);

    // Slot 4 has no start time yet (order of play not published).
    sqlx::query("UPDATE matches SET start_at = NULL WHERE round = 1 AND slot = 4")
        .execute(&db)
        .await
        .expect("clear start");

    let mut fake = Fake::default();
    fake.days.insert(
        "2030-12-11".to_owned(),
        vec![
            // Our order.
            fx(
                101,
                "finished",
                NOW - 7200,
                p(1, "Speler 1"),
                p(2, "Uitdager 1"),
                Some((3, 1)),
            ),
            // Home/away swapped relative to our match.
            fx(
                102,
                "finished",
                NOW - 5400,
                p(3, "Uitdager 2"),
                p(4, "Speler 2"),
                Some((3, 0)),
            ),
            fx(
                103,
                "notstarted",
                NOW + 3600,
                p(5, "Speler 3"),
                p(6, "Uitdager 3"),
                None,
            ),
            fx(
                104,
                "inprogress",
                NOW - 600,
                p(7, "Speler 4"),
                p(8, "Uitdager 4"),
                None,
            ),
            // Legs instead of sets: impossible in a best of 5.
            fx(
                105,
                "finished",
                NOW - 9000,
                p(9, "Speler 5"),
                p(10, "Uitdager 5"),
                Some((2, 1)),
            ),
            // Differs from the admin's 3-2.
            fx(
                106,
                "finished",
                NOW - 9000,
                p(11, "Speler 6"),
                p(12, "Uitdager 6"),
                Some((3, 0)),
            ),
            fx(
                107,
                "notstarted",
                NOW,
                p(13, "Niemand Bekend"),
                p(14, "Uitdager 7"),
                None,
            ),
        ],
    );
    fake.stats.insert(
        101,
        ApiStats {
            home: StatInput {
                count_180: 5,
                highest_finish: Some(121),
                average: Some(101.4),
                nine_darter: false,
            },
            away: StatInput {
                count_180: 2,
                highest_finish: None,
                average: Some(92.0),
                nine_darter: false,
            },
        },
    );

    let summary = sync::run_once(&db, &fake, NOW, false).await.expect("sync");
    assert_eq!(summary.results, 2, "{summary:?}");
    assert_eq!(summary.start_times, 2, "{summary:?}");

    // Slot 1: saved as is, with stats, winner moved on.
    let r1 = row(&db, 1).await;
    assert_eq!(
        (r1.0.as_str(), r1.1, r1.2, r1.4.as_deref(), r1.5),
        ("finished", Some(3), Some(1), Some("sync"), Some(101))
    );
    let (c180, fin): (i64, Option<i64>) = sqlx::query_as(
        "SELECT s.count_180, s.highest_finish FROM match_stats s JOIN players p ON p.id = s.player_id
         WHERE p.name = 'Speler 1'",
    )
    .fetch_one(&db)
    .await
    .expect("stats");
    assert_eq!((c180, fin), (5, Some(121)));
    let next: String = sqlx::query_scalar(
        "SELECT p.name FROM matches m JOIN players p ON p.id = m.player1_id WHERE m.round = 2 AND m.slot = 1",
    )
    .fetch_one(&db)
    .await
    .expect("round 2");
    assert_eq!(next, "Speler 1");

    // Slot 2: turned around to our perspective (Uitdager 2 is our player 2).
    let r2 = row(&db, 2).await;
    assert_eq!((r2.1, r2.2), (Some(0), Some(3)));

    // Slot 3: start time from the order of play; slot 4 locked now.
    assert_eq!(row(&db, 3).await.3, Some(NOW + 3600));
    assert_eq!(row(&db, 4).await.3, Some(NOW));

    // Slot 5: not saved, reported. Slot 6: the admin's result stays.
    assert_eq!(row(&db, 5).await.0, "scheduled");
    let r6 = row(&db, 6).await;
    assert_eq!(
        (r6.1, r6.2, r6.4.as_deref()),
        (Some(3), Some(2), Some("admin"))
    );
    let messages = logs(&db).await;
    let warns: Vec<&str> = messages
        .iter()
        .filter(|(l, _)| l == "warn")
        .map(|(_, m)| m.as_str())
        .collect();
    assert!(
        warns.iter().any(|m| m.contains("past niet bij best of 5")),
        "{warns:?}"
    );
    assert!(
        warns
            .iter()
            .any(|m| m.contains("Jouw uitslag blijft staan")),
        "{warns:?}"
    );
    assert!(
        warns.iter().any(|m| m.contains("Niemand Bekend")),
        "{warns:?}"
    );
    assert!(
        messages
            .iter()
            .any(|(l, m)| l == "info" && m.contains("Speler 1 – Uitdager 1: 3-1"))
    );

    // A second run changes nothing and repeats no warning.
    let before = logs(&db).await.len();
    let again = sync::run_once(&db, &fake, NOW + 60, false)
        .await
        .expect("sync again");
    assert_eq!((again.results, again.start_times), (0, 0), "{again:?}");
    assert_eq!(logs(&db).await.len(), before);

    // The source corrects a synced result: it follows.
    if let Some(list) = fake.days.get_mut("2030-12-11") {
        list[0].home_score = Some(3);
        list[0].away_score = Some(2);
    }
    let fixed = sync::run_once(&db, &fake, NOW + 120, false)
        .await
        .expect("sync fix");
    assert_eq!(fixed.results, 1);
    assert_eq!(row(&db, 1).await.2, Some(2));

    // The status page renders (sync is off in tests: no key).
    let page = send(&s.t.app, get("/admin/sync", &s.admin)).await;
    assert_eq!(page.status, StatusCode::OK);
    assert!(page.body.contains("Automatische uitslagen"));
    assert!(page.body.contains("Jouw uitslag blijft staan"));
}

#[tokio::test]
async fn nothing_happens_before_the_playing_window() {
    let s = setup().await;
    let fake = Fake::default();
    // 2030-12-11 08:00 UTC, ahead days fetched just now: no calls needed.
    sync::state_set(&s.t.state.db, "last_ahead", &(NOW - 12 * 3600).to_string())
        .await
        .expect("state");
    let summary = sync::run_once(&s.t.state.db, &fake, NOW - 12 * 3600, false)
        .await
        .expect("sync");
    assert!(summary.days.is_empty(), "{summary:?}");
}

#[tokio::test]
async fn a_refused_key_stops_the_sync_until_a_manual_run_works() {
    let s = setup().await;
    let db = &s.t.state.db;
    let refusing = Fake {
        refuse: true,
        ..Fake::default()
    };

    // The automatic run fails and stops; repeating it calls nothing.
    let err = sync::run_once(db, &refusing, NOW, false)
        .await
        .expect_err("refused");
    let message = sync::record_failure(db, &err, NOW).await.expect("log");
    assert!(message.contains("wil betaling"), "{message}");
    assert!(message.contains("Your free trial ended."), "{message}");
    let again = sync::run_once(db, &refusing, NOW + 1800, false)
        .await
        .expect("skipped while stopped");
    assert!(again.days.is_empty());

    // A manual run still tries; the same failure stays one line in the log.
    let err = sync::run_once(db, &refusing, NOW + 3600, true)
        .await
        .expect_err("still refused");
    sync::record_failure(db, &err, NOW + 3600)
        .await
        .expect("log");
    let errors: Vec<_> = logs(db)
        .await
        .into_iter()
        .filter(|(level, _)| level == "error")
        .collect();
    assert_eq!(errors.len(), 1, "{errors:?}");

    // The admin sees it on both pages.
    let page = send(&s.t.app, get("/admin/sync", &s.admin)).await;
    assert!(page.body.contains("Staat stil sinds"), "{}", page.body);
    let overview = send(&s.t.app, get("/admin", &s.admin)).await;
    assert!(overview.body.contains("Staan stil"), "{}", overview.body);

    // Paid again: a manual run works and the automatic runs resume.
    sync::run_once(db, &Fake::default(), NOW + 7200, true)
        .await
        .expect("works again");
    assert_eq!(sync::state_get(db, "stopped").await.expect("state"), None);
}

/// TheSportsDB's day text, through the real parser, into the sync.
#[tokio::test]
async fn thesportsdb_day_text_fills_results_and_missing_times() {
    let s = setup().await;
    let db = s.t.state.db.clone();
    sqlx::query("UPDATE matches SET start_at = NULL WHERE round = 1 AND slot = 3")
        .execute(&db)
        .await
        .expect("clear start");
    let slot4_before = row(&db, 4).await.3;

    let text = "Evening Session (1900 GMT)\r\nRound One x4\r\n\
        1 Speler 1 3-1 Uitdager 1 (3-1, 3-2, 1-3, 3-0)\r\n\
        2 Uitdager 2 v Speler 2 (3-0, 3-1, 3-2)\r\n\
        3 Speler 3 v Uitdager 3\r\n\
        4 Speler 4 v Uitdager 4\r\n\
        Speler 9 2-1 Uitdager 9 (3-1, 1-3, 3-2)";
    let mut fake = Fake::default();
    fake.days.insert(
        "2030-12-11".to_owned(),
        dartpijl::thesportsdb::parse_day_text("2030-12-11", text),
    );
    let without_stats = NoStats(fake);

    let summary = sync::run_once(&db, &without_stats, NOW, false)
        .await
        .expect("sync");
    assert_eq!(summary.results, 2, "{summary:?}");

    // Results, the second from the set scores and turned to our order.
    let r1 = row(&db, 1).await;
    assert_eq!(
        (r1.0.as_str(), r1.1, r1.2, r1.4.as_deref()),
        ("finished", Some(3), Some(1), Some("sync"))
    );
    let r2 = row(&db, 2).await;
    assert_eq!((r2.1, r2.2), (Some(0), Some(3)));
    // No stats at the source: none made up.
    let c180: i64 = sqlx::query_scalar(
        "SELECT COALESCE(SUM(count_180), 0) FROM match_stats s JOIN matches m ON m.id = s.match_id
         WHERE m.round = 1 AND m.slot IN (1, 2)",
    )
    .fetch_one(&db)
    .await
    .expect("stats");
    assert_eq!(c180, 0);

    // The session time fills slot 3's gap but doesn't move slot 4.
    assert_eq!(row(&db, 3).await.3, Some(NOW - 3600), "19:00 UTC");
    assert_eq!(row(&db, 4).await.3, slot4_before);

    // 2-1 doesn't fit a best of 5: reported, not saved.
    assert_eq!(row(&db, 9).await.0, "scheduled");
    assert!(
        logs(&db)
            .await
            .iter()
            .any(|(_, m)| m.contains("past niet bij best of")),
        "{:?}",
        logs(&db).await
    );
}

/// A provider without per-match stats, like TheSportsDB.
struct NoStats(Fake);

impl Source for NoStats {
    async fn fixtures(&self, day: &str) -> Result<Vec<ApiFixture>, SyncError> {
        self.0.fixtures(day).await
    }
    async fn statistics(&self, _id: i64) -> Result<Option<ApiStats>, SyncError> {
        Ok(None)
    }
    fn remaining(&self) -> Option<i64> {
        None
    }
}

/// Records which days were asked for.
#[derive(Default)]
struct Recorder(std::sync::Mutex<Vec<String>>);

impl Source for Recorder {
    async fn fixtures(&self, day: &str) -> Result<Vec<ApiFixture>, SyncError> {
        self.0.lock().expect("lock").push(day.to_owned());
        Ok(Vec::new())
    }
    async fn statistics(&self, _id: i64) -> Result<Option<ApiStats>, SyncError> {
        Ok(None)
    }
    fn remaining(&self) -> Option<i64> {
        None
    }
}

#[tokio::test]
async fn a_manual_run_before_the_tournament_fetches_the_days_of_the_draw() {
    let s = setup().await;
    let db = s.t.state.db.clone();
    // Four days before the start: besides the two order-of-play days, the
    // days with unlinked matches (from the start of the tournament), at most
    // eight calls in one run.
    let ts = NOW - 4 * 86_400;
    let rec = Recorder::default();
    sync::run_once(&db, &rec, ts, true).await.expect("sync");
    let asked = rec.0.lock().expect("lock").clone();
    assert_eq!(&asked[..2], ["2030-12-08", "2030-12-09"], "{asked:?}");
    assert!(asked.contains(&"2030-12-11".to_owned()), "{asked:?}");
    assert!(!asked.contains(&"2030-12-10".to_owned()), "{asked:?}");
    assert!(asked.len() <= 8, "{asked:?}");

    // A day with a linked match is not asked for again.
    sqlx::query(
        "UPDATE matches SET external_id = 1, start_at = 1923249600 WHERE round = 1 AND slot = 1",
    )
    .execute(&db)
    .await
    .expect("link");
    let rec = Recorder::default();
    sync::run_once(&db, &rec, ts, true).await.expect("sync");
    let asked = rec.0.lock().expect("lock").clone();
    assert!(!asked.contains(&"2030-12-11".to_owned()), "{asked:?}");
}
