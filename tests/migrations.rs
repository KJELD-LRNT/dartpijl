//! Data migrations, run against a database in the state before them.

use std::borrow::Cow;

use sqlx::SqlitePool;
use sqlx::migrate::Migrator;
use sqlx::sqlite::SqlitePoolOptions;

/// All migrations up to (not including) the one whose description contains `name`.
fn migrator_before(name: &str) -> Migrator {
    let all = &dartpijl::db::MIGRATOR;
    let upto = all
        .migrations
        .iter()
        .position(|m| m.description.contains(name))
        .expect("migration exists");
    let mut m = Migrator::DEFAULT;
    m.migrations = Cow::Owned(all.migrations[..upto].to_vec());
    m
}

async fn pool() -> SqlitePool {
    SqlitePoolOptions::new()
        .max_connections(1)
        .connect("sqlite::memory:")
        .await
        .expect("db")
}

async fn exec(db: &SqlitePool, sql: &'static str) {
    sqlx::query(sql).execute(db).await.expect(sql);
}

/// Tournament `id` with a deadline `deadline` (unix), players in the old
/// layout and one saved team.
async fn old_tournament(db: &SqlitePool, id: i64, deadline: i64) {
    sqlx::query(
        "INSERT INTO tournaments (id, name, start_at, deadline_at, created_at) VALUES (?, 'WK', ?, ?, 0)",
    )
    .bind(id)
    .bind(deadline)
    .bind(deadline)
    .execute(db)
    .await
    .expect("tournament");
    // Old layout: C = 17-32, D = unseeded Tour Card, E = Tour qualifiers.
    let players = [
        (1, Some(1), "A"),
        (2, Some(20), "C"),
        (3, Some(30), "C"),
        (4, None, "D"),
        (5, None, "E"),
        (6, None, "F"),
    ];
    for (n, seed, category) in players {
        sqlx::query(
            "INSERT INTO players (id, tournament_id, name, seed, category) VALUES (?, ?, ?, ?, ?)",
        )
        .bind(id * 100 + n)
        .bind(id)
        .bind(format!("Speler {n}"))
        .bind(seed)
        .bind(category)
        .execute(db)
        .await
        .expect("player");
    }
    for (key, value) in [
        ("team.category_factor.D", 2.0),
        ("team.category_factor.E", 2.5),
        ("team.category_factor.F", 3.0),
    ] {
        sqlx::query("INSERT INTO scoring (tournament_id, key, value) VALUES (?, ?, ?)")
            .bind(id)
            .bind(key)
            .bind(value)
            .execute(db)
            .await
            .expect("scoring");
    }
    sqlx::query(
        "INSERT INTO teams (id, user_id, tournament_id, captain_id, submitted_at) VALUES (?, 1, ?, ?, 0)",
    )
    .bind(id)
    .bind(id)
    .bind(id * 100 + 2)
    .execute(db)
    .await
    .expect("team");
    for n in [1, 2, 3, 4] {
        sqlx::query("INSERT INTO team_picks (team_id, player_id) VALUES (?, ?)")
            .bind(id)
            .bind(id * 100 + n)
            .execute(db)
            .await
            .expect("pick");
    }
}

async fn categories(db: &SqlitePool, tournament: i64) -> Vec<String> {
    sqlx::query_scalar("SELECT category FROM players WHERE tournament_id = ? ORDER BY id")
        .bind(tournament)
        .fetch_all(db)
        .await
        .expect("categories")
}

async fn factor(db: &SqlitePool, tournament: i64, key: &str) -> f64 {
    sqlx::query_scalar("SELECT value FROM scoring WHERE tournament_id = ? AND key = ?")
        .bind(tournament)
        .bind(key)
        .fetch_one(db)
        .await
        .expect("factor")
}

#[tokio::test]
async fn categories_2026_moves_players_and_empties_open_teams() {
    let db = pool().await;
    migrator_before("categories 2026")
        .run(&db)
        .await
        .expect("old migrations");
    exec(
        &db,
        "INSERT INTO users (id, name, email, password_hash, created_at) VALUES (1, 'Anna', 'a@example.nl', 'x', 0)",
    )
    .await;
    // 1: still open (deadline far ahead); 2: deadline passed, keeps everything.
    old_tournament(&db, 1, 4_000_000_000).await;
    old_tournament(&db, 2, 1_000).await;
    sqlx::query("UPDATE teams SET user_id = 1")
        .execute(&db)
        .await
        .expect("users");

    dartpijl::db::MIGRATOR
        .run(&db)
        .await
        .expect("new migrations");

    // Open tournament: the new layout, new default factors, no saved team.
    assert_eq!(categories(&db, 1).await, ["A", "C", "D", "E", "F", "F"]);
    assert_eq!(factor(&db, 1, "team.category_factor.D").await, 1.75);
    assert_eq!(factor(&db, 1, "team.category_factor.E").await, 2.0);
    assert_eq!(factor(&db, 1, "team.category_factor.F").await, 3.0);
    let teams: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM teams WHERE tournament_id = 1")
        .fetch_one(&db)
        .await
        .expect("teams");
    assert_eq!(teams, 0);
    let picks: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM team_picks WHERE team_id = 1")
        .fetch_one(&db)
        .await
        .expect("picks");
    assert_eq!(picks, 0);

    // Locked tournament: untouched, so no points move afterwards.
    assert_eq!(categories(&db, 2).await, ["A", "C", "C", "D", "E", "F"]);
    assert_eq!(factor(&db, 2, "team.category_factor.D").await, 2.0);
    let picks: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM team_picks WHERE team_id = 2")
        .fetch_one(&db)
        .await
        .expect("picks");
    assert_eq!(picks, 4);

    let audit: i64 =
        sqlx::query_scalar("SELECT COUNT(*) FROM audit_log WHERE action = 'categories_2026'")
            .fetch_one(&db)
            .await
            .expect("audit");
    assert_eq!(audit, 1);
}

#[tokio::test]
async fn login_log_entries_keeps_rows_and_adds_recent_registrations() {
    let db = pool().await;
    migrator_before("login log entries")
        .run(&db)
        .await
        .expect("old migrations");
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .expect("clock")
        .as_secs() as i64;
    exec(
        &db,
        "INSERT INTO users (id, name, email, password_hash, created_at) VALUES (1, 'Anna', 'a@example.nl', 'x', 0), (2, 'Bram', 'b@example.nl', 'x', 0)",
    )
    .await;
    for (user, at) in [(1, now - 3600), (2, now - 60 * 86400)] {
        sqlx::query(
            "INSERT INTO audit_log (user_id, action, entity, entity_id, created_at) VALUES (?, 'register', 'user', ?, ?)",
        )
        .bind(user)
        .bind(user.to_string())
        .bind(at)
        .execute(&db)
        .await
        .expect("audit");
    }
    exec(
        &db,
        "INSERT INTO login_log (created_at, email, user_id, ip, outcome) VALUES (5, 'a@example.nl', 1, '198.51.100.7', 'failed')",
    )
    .await;

    dartpijl::db::MIGRATOR
        .run(&db)
        .await
        .expect("new migrations");

    let rows: Vec<(String, String, String)> =
        sqlx::query_as("SELECT email, ip, outcome FROM login_log ORDER BY id")
            .fetch_all(&db)
            .await
            .expect("rows");
    // Bram registered 60 days ago: older than the log's retention.
    assert_eq!(
        rows,
        [
            (
                "a@example.nl".into(),
                "198.51.100.7".into(),
                "failed".into()
            ),
            ("a@example.nl".into(), "".into(), "registered".into()),
        ]
    );
}

#[tokio::test]
async fn switching_to_thesportsdb_keeps_everything_of_the_participants() {
    let db = pool().await;
    migrator_before("sync thesportsdb")
        .run(&db)
        .await
        .expect("old migrations");
    exec(
        &db,
        "INSERT INTO users (id, name, email, password_hash, created_at) VALUES (1, 'Anna', 'a@example.nl', 'x', 0)",
    )
    .await;
    old_tournament(&db, 1, 4_000_000_000).await;
    exec(&db, "UPDATE players SET external_id = id + 5000").await;
    exec(
        &db,
        "INSERT INTO matches (id, tournament_id, round, slot, player1_id, player2_id, best_of, status, sets1, sets2, winner_id, result_source, external_id)
         VALUES (1, 1, 1, 1, 101, 102, 5, 'finished', 3, 1, 101, 'sync', 777)",
    )
    .await;
    exec(
        &db,
        "INSERT INTO predictions (user_id, match_id, winner_id, sets_winner, sets_loser, updated_at) VALUES (1, 1, 101, 3, 1, 0)",
    )
    .await;
    exec(
        &db,
        "INSERT INTO sync_state (key, value) VALUES ('stopped', '5'), ('remaining', '0')",
    )
    .await;
    let count = |sql: &'static str| {
        let db = db.clone();
        async move {
            sqlx::query_scalar::<_, i64>(sql)
                .fetch_one(&db)
                .await
                .expect(sql)
        }
    };
    let before = (
        count("SELECT COUNT(*) FROM users").await,
        count("SELECT COUNT(*) FROM team_picks").await,
        count("SELECT COUNT(*) FROM predictions").await,
        count("SELECT COUNT(*) FROM matches WHERE status = 'finished'").await,
    );

    dartpijl::db::MIGRATOR
        .run(&db)
        .await
        .expect("new migrations");

    let after = (
        count("SELECT COUNT(*) FROM users").await,
        count("SELECT COUNT(*) FROM team_picks").await,
        count("SELECT COUNT(*) FROM predictions").await,
        count("SELECT COUNT(*) FROM matches WHERE status = 'finished'").await,
    );
    assert_eq!(before, (1, 4, 1, 1));
    assert_eq!(after, before);
    // The old provider's ids and state are gone; the result itself stays.
    assert_eq!(count("SELECT COUNT(external_id) FROM players").await, 0);
    assert_eq!(count("SELECT COUNT(external_id) FROM matches").await, 0);
    assert_eq!(count("SELECT COUNT(*) FROM sync_state").await, 0);
    assert_eq!(
        count("SELECT COUNT(*) FROM matches WHERE result_source = 'sync' AND sets1 = 3").await,
        1
    );
}
