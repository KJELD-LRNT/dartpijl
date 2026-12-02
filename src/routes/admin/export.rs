//! Admin: CSV export of every table (the last safety net, and the final
//! standings). `;`-separated with a UTF-8 BOM so Dutch Excel opens it
//! directly. Secrets (password hashes, token hashes, sessions) are left out.

use askama::Template;
use axum::extract::{Path, State};
use axum::http::header;
use axum::response::{IntoResponse, Response};
use sqlx::{AssertSqlSafe, Row};

use crate::auth::{AdminUser, User};
use crate::csrf::CsrfToken;
use crate::error::{AppError, AppResult};
use crate::routes::{format_number, render};
use crate::state::AppState;
use crate::{standings, tournament};

/// Exportable tables and the columns that are never exported.
const TABLES: &[(&str, &[&str])] = &[
    ("users", &["password_hash"]),
    ("invites", &["token_hash"]),
    ("tournaments", &[]),
    ("scoring", &[]),
    ("players", &[]),
    ("matches", &[]),
    ("match_stats", &[]),
    ("teams", &[]),
    ("team_picks", &[]),
    ("predictions", &[]),
    ("bonus_questions", &[]),
    ("bonus_answers", &[]),
    ("audit_log", &[]),
    ("standings_cache", &[]),
];

#[derive(Template)]
#[template(path = "admin/export.html")]
struct ExportPage<'a> {
    user: Option<&'a User>,
    csrf: &'a str,
    tables: Vec<&'static str>,
}

pub async fn index(AdminUser(user): AdminUser, csrf: CsrfToken) -> AppResult<Response> {
    render(&ExportPage {
        user: Some(&user),
        csrf: csrf.value(),
        tables: TABLES.iter().map(|(t, _)| *t).collect(),
    })
}

fn csv_response(file: &str, records: Vec<Vec<String>>) -> AppResult<Response> {
    let mut writer = csv::WriterBuilder::new()
        .delimiter(b';')
        .from_writer(vec![0xEF, 0xBB, 0xBF]);
    for record in records {
        writer
            .write_record(&record)
            .map_err(|e| AppError::Other(e.into()))?;
    }
    let body = writer
        .into_inner()
        .map_err(|e| AppError::Other(anyhow::anyhow!("csv: {e}")))?;
    Ok((
        [
            (header::CONTENT_TYPE, "text/csv; charset=utf-8".to_owned()),
            (
                header::CONTENT_DISPOSITION,
                format!("attachment; filename=\"dartpijl-{file}\""),
            ),
        ],
        body,
    )
        .into_response())
}

pub async fn download(
    State(state): State<AppState>,
    AdminUser(_user): AdminUser,
    Path(file): Path<String>,
) -> AppResult<Response> {
    let name = file.strip_suffix(".csv").ok_or(AppError::NotFound)?;

    if name == "klassement" {
        let t = tournament::current(&state.db)
            .await?
            .ok_or(AppError::NotFound)?;
        let mut records = vec![
            [
                "plaats",
                "naam",
                "team",
                "voorspellingen",
                "bonus",
                "totaal",
            ]
            .map(str::to_owned)
            .to_vec(),
        ];
        for r in standings::cached(&state.db, t.id).await? {
            records.push(vec![
                r.rank.to_string(),
                r.name,
                format_number(r.team_points),
                format_number(r.prediction_points),
                format_number(r.bonus_points),
                format_number(r.points),
            ]);
        }
        return csv_response(&file, records);
    }

    // The table name only ever comes from the whitelist, so building the
    // (dynamic, hence runtime-checked) query from it is safe.
    let (table, excluded) = TABLES
        .iter()
        .find(|(t, _)| *t == name)
        .ok_or(AppError::NotFound)?;
    let columns: Vec<String> = sqlx::query("SELECT name FROM pragma_table_info(?) ORDER BY cid")
        .bind(*table)
        .fetch_all(&state.db)
        .await?
        .iter()
        .filter_map(|r| r.try_get::<String, _>("name").ok())
        .filter(|c| !excluded.contains(&c.as_str()))
        .collect();
    let select = columns
        .iter()
        .map(|c| format!("CAST(\"{c}\" AS TEXT)"))
        .collect::<Vec<_>>()
        .join(", ");
    // Audited: `table` is a whitelist constant and the column names come
    // from that table's own schema, each quoted.
    let rows = sqlx::query(AssertSqlSafe(format!(
        "SELECT {select} FROM {table} ORDER BY rowid"
    )))
    .fetch_all(&state.db)
    .await?;
    let mut records = vec![columns.clone()];
    for row in rows {
        records.push(
            (0..columns.len())
                .map(|i| {
                    row.try_get::<Option<String>, _>(i)
                        .ok()
                        .flatten()
                        .unwrap_or_default()
                })
                .collect(),
        );
    }
    csv_response(&file, records)
}
