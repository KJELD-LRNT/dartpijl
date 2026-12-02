//! Hourly database snapshots with `VACUUM INTO`, keeping the newest N.

use std::path::{Path, PathBuf};

use anyhow::Context;
use sqlx::SqlitePool;
use time::OffsetDateTime;

const PREFIX: &str = "dartpijl-";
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

/// The newest snapshot in `dir`, if any.
pub async fn latest(dir: &Path) -> anyhow::Result<Option<PathBuf>> {
    let mut newest: Option<String> = None;
    let mut entries = tokio::fs::read_dir(dir)
        .await
        .with_context(|| format!("cannot read backup directory {}", dir.display()))?;
    while let Some(entry) = entries.next_entry().await? {
        let name = entry.file_name().to_string_lossy().into_owned();
        if name.starts_with(PREFIX)
            && name.ends_with(SUFFIX)
            && newest.as_ref().is_none_or(|n| name > *n)
        {
            newest = Some(name);
        }
    }
    Ok(newest.map(|n| dir.join(n)))
}

#[derive(Debug)]
pub struct RestoreReport {
    pub users: i64,
    pub matches: i64,
    pub finished: i64,
    pub teams: i64,
    pub participants: usize,
}

/// Restore `snapshot` into a scratch copy with *this* binary: apply its
/// migrations, check integrity and recompute the standings. The snapshot
/// and the live database are never touched.
pub async fn restore_test(snapshot: &Path) -> anyhow::Result<RestoreReport> {
    let scratch = std::env::temp_dir().join(format!(
        "dartpijl-restore-test-{}-{}",
        std::process::id(),
        OffsetDateTime::now_utc().unix_timestamp()
    ));
    tokio::fs::create_dir_all(&scratch).await?;
    let copy = scratch.join("dartpijl.db");
    let result = async {
        tokio::fs::copy(snapshot, &copy)
            .await
            .with_context(|| format!("cannot copy {}", snapshot.display()))?;
        let db = crate::db::connect(&copy)
            .await
            .context("migrations failed")?;
        let check: String = sqlx::query_scalar("PRAGMA integrity_check")
            .fetch_one(&db)
            .await?;
        anyhow::ensure!(check == "ok", "integrity check failed: {check}");
        let users = sqlx::query_scalar!("SELECT COUNT(*) FROM users")
            .fetch_one(&db)
            .await?;
        let matches = sqlx::query_scalar!("SELECT COUNT(*) FROM matches")
            .fetch_one(&db)
            .await?;
        let finished =
            sqlx::query_scalar!("SELECT COUNT(*) FROM matches WHERE status = 'finished'")
                .fetch_one(&db)
                .await?;
        let teams = sqlx::query_scalar!("SELECT COUNT(*) FROM teams")
            .fetch_one(&db)
            .await?;
        let participants = match crate::tournament::current(&db).await? {
            Some(t) => crate::standings::refresh(&db, t.id).await?.len(),
            None => 0,
        };
        db.close().await;
        Ok(RestoreReport {
            users,
            matches,
            finished,
            teams,
            participants,
        })
    }
    .await;
    let _ = tokio::fs::remove_dir_all(&scratch).await;
    result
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
        assert_eq!(a, "dartpijl-20261211-123000.db");
        assert!(a < b);
    }

    #[tokio::test]
    async fn snapshot_and_prune() {
        let dir = std::env::temp_dir().join(format!("dartpijl-backup-test-{}", std::process::id()));
        let _ = tokio::fs::remove_dir_all(&dir).await;
        tokio::fs::create_dir_all(&dir).await.expect("dir");
        for name in [
            "dartpijl-20200101-000000.db",
            "dartpijl-20200101-010000.db",
            "other.txt",
        ] {
            tokio::fs::write(dir.join(name), b"x").await.expect("write");
        }
        // A file database, like production (VACUUM INTO from `:memory:` is
        // not what we run).
        let source_dir = dir.with_extension("src");
        let _ = tokio::fs::remove_dir_all(&source_dir).await;
        tokio::fs::create_dir_all(&source_dir).await.expect("dir");
        let db = crate::db::connect(&source_dir.join("dartpijl.db"))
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
        assert_eq!(left[0], "dartpijl-20200101-010000.db");
        assert!(dir.join("other.txt").exists());

        // The newest snapshot restores cleanly with this binary.
        let newest = latest(&dir).await.expect("latest").expect("a snapshot");
        assert_eq!(newest, path);
        let report = restore_test(&newest).await.expect("restore test");
        assert_eq!(report.users, 0);
        // A broken file does not.
        tokio::fs::write(dir.join("dartpijl-29990101-000000.db"), b"not a database")
            .await
            .expect("write");
        let broken = latest(&dir).await.expect("latest").expect("a snapshot");
        assert!(restore_test(&broken).await.is_err());
        db.close().await;
        let _ = tokio::fs::remove_dir_all(&dir).await;
        let _ = tokio::fs::remove_dir_all(&source_dir).await;
    }
}
