//! Hourly database snapshots with `VACUUM INTO`, keeping the newest N.

use std::path::{Path, PathBuf};

use anyhow::Context;
use sqlx::SqlitePool;
use time::OffsetDateTime;

const PREFIX: &str = "oche-";
const SUFFIX: &str = ".db";

fn file_name(at: OffsetDateTime) -> String {
    format!(
        "{PREFIX}{:04}{:02}{:02}-{:02}{:02}{:02}{SUFFIX}",
        at.year(),
        u8::from(at.month()),
        at.day(),
        at.hour(),
        at.minute(),
        at.second()
    )
}

/// Write a consistent snapshot into `dir` and prune old ones. Returns the
/// path of the new snapshot.
pub async fn run(db: &SqlitePool, dir: &Path, keep: usize) -> anyhow::Result<PathBuf> {
    tokio::fs::create_dir_all(dir)
        .await
        .with_context(|| format!("cannot create backup directory {}", dir.display()))?;
    let path = dir.join(file_name(OffsetDateTime::now_utc()));
    let target = path
        .to_str()
        .context("backup path is not valid UTF-8")?
        .to_owned();
    // VACUUM INTO refuses to overwrite; a second backup within the same
    // second is simply skipped.
    if !tokio::fs::try_exists(&path).await.unwrap_or(false) {
        sqlx::query("VACUUM INTO ?")
            .bind(target)
            .execute(db)
            .await?;
    }
    prune(dir, keep).await?;
    Ok(path)
}

/// Delete all but the newest `keep` snapshots. File names sort by time.
pub async fn prune(dir: &Path, keep: usize) -> anyhow::Result<()> {
    let mut names = Vec::new();
    let mut entries = tokio::fs::read_dir(dir).await?;
    while let Some(entry) = entries.next_entry().await? {
        let name = entry.file_name().to_string_lossy().into_owned();
        if name.starts_with(PREFIX) && name.ends_with(SUFFIX) {
            names.push(name);
        }
    }
    names.sort_unstable();
    let excess = names.len().saturating_sub(keep.max(1));
    for name in names.into_iter().take(excess) {
        tokio::fs::remove_file(dir.join(&name)).await?;
        tracing::debug!(%name, "old backup removed");
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_sort_by_time() {
        let a = file_name(OffsetDateTime::from_unix_timestamp(1_796_992_200).expect("ts"));
        let b = file_name(OffsetDateTime::from_unix_timestamp(1_797_015_600).expect("ts"));
        assert_eq!(a, "oche-20261211-123000.db");
        assert!(a < b);
    }

    #[tokio::test]
    async fn snapshot_and_prune() {
        let dir = std::env::temp_dir().join(format!("oche-backup-test-{}", std::process::id()));
        let _ = tokio::fs::remove_dir_all(&dir).await;
        tokio::fs::create_dir_all(&dir).await.expect("dir");
        for name in [
            "oche-20200101-000000.db",
            "oche-20200101-010000.db",
            "other.txt",
        ] {
            tokio::fs::write(dir.join(name), b"x").await.expect("write");
        }
        // A file database, like production (VACUUM INTO from `:memory:` is
        // not what we run).
        let source_dir = dir.with_extension("src");
        let _ = tokio::fs::remove_dir_all(&source_dir).await;
        tokio::fs::create_dir_all(&source_dir).await.expect("dir");
        let db = crate::db::connect(&source_dir.join("oche.db"))
            .await
            .expect("db");
        let path = run(&db, &dir, 2).await.expect("backup");
        assert!(path.exists());

        // The snapshot is a working database with the schema.
        let copy = crate::db::connect(&path).await.expect("open copy");
        let tables: i64 =
            sqlx::query_scalar("SELECT COUNT(*) FROM sqlite_master WHERE name = 'users'")
                .fetch_one(&copy)
                .await
                .expect("query");
        assert_eq!(tables, 1);
        copy.close().await;

        let mut left: Vec<String> = std::fs::read_dir(&dir)
            .expect("read")
            .map(|e| e.expect("entry").file_name().to_string_lossy().into_owned())
            .filter(|n| n.ends_with(".db"))
            .collect();
        left.sort();
        assert_eq!(left.len(), 2, "{left:?}");
        assert_eq!(left[0], "oche-20200101-010000.db");
        assert!(dir.join("other.txt").exists());
        db.close().await;
        let _ = tokio::fs::remove_dir_all(&dir).await;
        let _ = tokio::fs::remove_dir_all(&source_dir).await;
    }
}
