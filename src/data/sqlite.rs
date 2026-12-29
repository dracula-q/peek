//! Read-only SQLite browsing through optional `sqlite3` (no bundled C library).

use std::path::Path;

use super::cmd::{find_in_path, run_capture, safe_cli_path};
use super::limits::{MAX_SQLITE_OUTPUT_BYTES, SQLITE_PAGE_ROWS};

#[derive(Debug, Clone)]
pub struct SqliteObject {
    pub name: String,
    pub kind: String,
}

#[derive(Debug, Clone)]
pub struct SqliteColumn {
    pub cid: i64,
    pub name: String,
    pub decl_type: String,
    pub notnull: bool,
    pub pk: bool,
}

#[derive(Debug, Clone, Default)]
pub struct QueryResult {
    pub headers: Vec<String>,
    pub rows: Vec<Vec<String>>,
}

pub fn sqlite3_available() -> bool {
    find_in_path("sqlite3").is_some()
}

fn sqlite3_bin() -> Result<String, String> {
    if sqlite3_available() {
        Ok("sqlite3".into())
    } else {
        Err("sqlite3 is not installed (optional; needed to browse SQLite databases)".into())
    }
}

/// Allow only a single read-only statement.
pub fn is_readonly_sql(sql: &str) -> Result<(), String> {
    let trimmed = sql.trim().trim_end_matches(';').trim();
    if trimmed.is_empty() {
        return Err("empty SQL".into());
    }
    if trimmed.contains(';') {
        return Err("multiple SQL statements are not allowed".into());
    }
    let upper = trimmed.to_ascii_uppercase();
    let allowed = upper.starts_with("SELECT")
        || upper.starts_with("WITH")
        || upper.starts_with("EXPLAIN")
        || upper.starts_with("PRAGMA TABLE_INFO")
        || upper.starts_with("PRAGMA TABLE_XINFO")
        || upper.starts_with("PRAGMA INDEX_LIST")
        || upper.starts_with("PRAGMA INDEX_INFO")
        || upper.starts_with("PRAGMA DATABASE_LIST")
        || upper.starts_with("PRAGMA FOREIGN_KEY_LIST");
    if !allowed {
        return Err("only read-only SELECT / WITH / EXPLAIN / schema PRAGMA are allowed".into());
    }
    const FORBIDDEN: &[&str] = &[
        " INSERT ",
        " UPDATE ",
        " DELETE ",
        " DROP ",
        " ALTER ",
        " CREATE ",
        " REPLACE ",
        " ATTACH ",
        " DETACH ",
        " VACUUM",
        " REINDEX",
        " INTO ",
    ];
    let padded = format!(" {upper} ");
    for word in FORBIDDEN {
        if padded.contains(word) {
            return Err(format!(
                "SQL rejected as potentially writable ({})",
                word.trim()
            ));
        }
    }
    Ok(())
}

fn quote_ident(name: &str) -> String {
    format!("\"{}\"", name.replace('"', "\"\""))
}

fn run_sql(path: &Path, sql: &str) -> Result<QueryResult, String> {
    is_readonly_sql(sql)?;
    let bin = sqlite3_bin()?;
    let db = safe_cli_path(path);
    let db_s = db.to_string_lossy();
    let out = run_capture(
        &bin,
        &[
            "-readonly",
            "-batch",
            "-csv",
            "-header",
            "--",
            db_s.as_ref(),
            sql,
        ],
        MAX_SQLITE_OUTPUT_BYTES,
    )?;
    if !out.status_ok {
        return Err(if out.stderr.is_empty() {
            "sqlite3 query failed".into()
        } else {
            out.stderr
        });
    }
    parse_csv_table(&out.stdout)
}

fn parse_csv_table(bytes: &[u8]) -> Result<QueryResult, String> {
    let text = String::from_utf8_lossy(bytes);
    let mut reader = csv::ReaderBuilder::new()
        .has_headers(false)
        .flexible(true)
        .from_reader(text.as_bytes());
    let mut rows_raw: Vec<Vec<String>> = Vec::new();
    for rec in reader.records() {
        let rec = rec.map_err(|e| format!("sqlite csv parse: {e}"))?;
        rows_raw.push(rec.iter().map(ToString::to_string).collect());
    }
    if rows_raw.is_empty() {
        return Ok(QueryResult::default());
    }
    let headers = rows_raw[0].clone();
    let rows = rows_raw.into_iter().skip(1).collect();
    Ok(QueryResult { headers, rows })
}

pub fn list_objects(path: &Path) -> Result<Vec<SqliteObject>, String> {
    let q = run_sql(
        path,
        "SELECT name, type FROM sqlite_master WHERE type IN ('table','view') AND name NOT LIKE 'sqlite_%' ORDER BY name",
    )?;
    Ok(q.rows
        .into_iter()
        .map(|r| SqliteObject {
            name: r.first().cloned().unwrap_or_default(),
            kind: r.get(1).cloned().unwrap_or_default(),
        })
        .collect())
}

pub fn table_info(path: &Path, table: &str) -> Result<Vec<SqliteColumn>, String> {
    let sql = format!("PRAGMA table_info({})", quote_ident(table));
    let q = run_sql(path, &sql)?;
    Ok(q.rows
        .into_iter()
        .map(|r| SqliteColumn {
            cid: r.first().and_then(|s| s.parse().ok()).unwrap_or(0),
            name: r.get(1).cloned().unwrap_or_default(),
            decl_type: r.get(2).cloned().unwrap_or_default(),
            notnull: r.get(3).map(|s| s == "1").unwrap_or(false),
            pk: r.get(5).map(|s| s != "0").unwrap_or(false),
        })
        .collect())
}

pub fn table_page(path: &Path, table: &str, page: usize) -> Result<QueryResult, String> {
    let offset = page.saturating_mul(SQLITE_PAGE_ROWS);
    let sql = format!(
        "SELECT * FROM {} LIMIT {} OFFSET {}",
        quote_ident(table),
        SQLITE_PAGE_ROWS,
        offset
    );
    run_sql(path, &sql)
}

pub fn table_count(path: &Path, table: &str) -> Result<u64, String> {
    let sql = format!("SELECT COUNT(*) FROM {}", quote_ident(table));
    let q = run_sql(path, &sql)?;
    Ok(q.rows
        .first()
        .and_then(|r| r.first())
        .and_then(|s| s.parse().ok())
        .unwrap_or(0))
}

pub fn exec_readonly(path: &Path, sql: &str) -> Result<QueryResult, String> {
    // Cap rows by wrapping SELECT when the user did not already limit.
    let trimmed = sql.trim().trim_end_matches(';').trim();
    is_readonly_sql(trimmed)?;
    let upper = trimmed.to_ascii_uppercase();
    let limited = if (upper.starts_with("SELECT") || upper.starts_with("WITH"))
        && !upper.contains(" LIMIT ")
    {
        format!("SELECT * FROM ({trimmed}) LIMIT {SQLITE_PAGE_ROWS}")
    } else {
        trimmed.to_string()
    };
    run_sql(path, &limited)
}
