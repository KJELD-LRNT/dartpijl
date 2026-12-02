//! The dress rehearsal must produce a complete tournament whose points the
//! independent SQL check agrees with.

use dartpijl::db;
use dartpijl::simulate::{self, Options};

fn options(seed: u64) -> Options {
    Options {
        participants: 8,
        seed,
        public_url: "http://dartpijl.test".to_owned(),
    }
}

#[tokio::test]
async fn simulation_is_complete_and_consistent() {
    let pool = db::connect_in_memory().await.expect("db");
    let summary = simulate::run(&pool, &options(7)).await.expect("simulate");
    assert_eq!(summary.finished_matches, 127);
    assert!(summary.mismatches.is_empty(), "{:?}", summary.mismatches);
    assert!(!summary.champion.is_empty());
    assert!(
        summary
            .admin_invite
            .starts_with("http://dartpijl.test/invite/")
    );
    assert!(
        summary
            .report
            .contains("komen overeen met de puntentelling")
    );
    assert_eq!(summary.report.matches("## Narekenen:").count(), 2);

    let rows: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM standings_cache")
        .fetch_one(&pool)
        .await
        .expect("count");
    assert_eq!(rows, 8);
    // The winner of every match reached the next one.
    let missing: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM matches m JOIN matches n ON n.id = m.next_match_id
         WHERE n.player1_id IS NOT m.winner_id AND n.player2_id IS NOT m.winner_id",
    )
    .fetch_one(&pool)
    .await
    .expect("tree");
    assert_eq!(missing, 0);
    // At most one joker per participant per round.
    let too_many: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM (SELECT p.user_id, m.round FROM predictions p
         JOIN matches m ON m.id = p.match_id WHERE p.joker
         GROUP BY p.user_id, m.round HAVING COUNT(*) > 1)",
    )
    .fetch_one(&pool)
    .await
    .expect("jokers");
    assert_eq!(too_many, 0);

    // Never on a database that is in use.
    assert!(simulate::run(&pool, &options(7)).await.is_err());
}

#[tokio::test]
async fn same_seed_same_standings() {
    async fn totals(seed: u64) -> Vec<(String, f64)> {
        let pool = db::connect_in_memory().await.expect("db");
        simulate::run(&pool, &options(seed))
            .await
            .expect("simulate");
        sqlx::query_as(
            "SELECT u.name, c.points FROM standings_cache c JOIN users u ON u.id = c.user_id
             ORDER BY u.name",
        )
        .fetch_all(&pool)
        .await
        .expect("standings")
    }
    assert_eq!(totals(11).await, totals(11).await);
}
