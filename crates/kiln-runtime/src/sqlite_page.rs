//! Shared byte/count-bounded raw JSON page selection from SQLite.
use crate::Result;
use kiln_protocol::workspace::{ErrorCode, WorkspaceError};
use std::sync::atomic::AtomicBool;

const PAGE_JSON_BYTES: usize = 4 * 1024 * 1024;
type PageRows = Vec<(String, String)>;

/// Retain a bounded page and a tiny sentinel for the existing cursor builder.
/// Borrow SQLite's lookahead text before deciding whether to copy it into Rust.
pub(crate) fn query_page_rows(
    statement: &mut rusqlite::Statement<'_>,
    params: impl rusqlite::Params,
    size: u32,
    cancel: &AtomicBool,
) -> Result<(PageRows, u32)> {
    crate::cancel::check(cancel)?;
    let mut rows = statement.query(params)?;
    let mut page = Vec::new();
    let mut bytes = 0usize;
    let mut returned_size = size;
    while let Some(row) = rows.next()? {
        crate::cancel::check(cancel)?;
        if page.len() == size as usize {
            page.push((String::new(), String::new()));
            break;
        }
        let text = match row.get_ref(0)? {
            rusqlite::types::ValueRef::Text(bytes) => std::str::from_utf8(bytes)
                .map_err(|_| invalid("stored page row JSON is not UTF-8"))?,
            _ => return Err(invalid("stored page row JSON is not text")),
        };
        let key = match row.get_ref(1)? {
            rusqlite::types::ValueRef::Text(bytes) => std::str::from_utf8(bytes)
                .map_err(|_| invalid("stored page row key is not UTF-8"))?,
            _ => return Err(invalid("stored page row key is not text")),
        };
        if key.len() > 128 {
            return Err(WorkspaceError::new(
                ErrorCode::ArtifactCorrupt,
                "stored page row key exceeds its canonical bound",
            )
            .into());
        }
        let remaining = PAGE_JSON_BYTES - bytes;
        if text.len() > remaining || key.len() > remaining - text.len() {
            if page.is_empty() {
                return Err(WorkspaceError::new(
                    ErrorCode::ResourceLimit,
                    "individual stored row exceeds the initial 4 MiB query limit",
                )
                .into());
            }
            returned_size = page.len() as u32;
            page.push((String::new(), String::new()));
            break;
        }
        bytes += text.len() + key.len();
        page.push((text.to_owned(), key.to_owned()));
    }
    crate::cancel::check(cancel)?;
    Ok((page, returned_size))
}

fn invalid(message: &str) -> crate::Error {
    WorkspaceError::new(ErrorCode::ArtifactCorrupt, message).into()
}

#[cfg(test)]
mod tests {
    use super::*;
    use rusqlite::{Connection, params};

    fn code(result: Result<(PageRows, u32)>) -> ErrorCode {
        match result.expect_err("must fail") {
            crate::Error::Command(error) => error.code,
            error => panic!("unexpected error: {error}"),
        }
    }

    #[test]
    fn byte_shortened_utf8_pages_continue_after_last_accepted_key() {
        let db = Connection::open_in_memory().expect("SQLite");
        db.execute_batch("CREATE TABLE rows(data TEXT,key TEXT PRIMARY KEY)")
            .expect("schema");
        let text = "策略".repeat(250_000);
        for key in ["a", "b", "c", "d", "e"] {
            db.execute("INSERT INTO rows VALUES(?1,?2)", params![text, key])
                .expect("row");
        }
        let cancel = AtomicBool::new(false);
        let mut statement = db
            .prepare("SELECT data,key FROM rows WHERE key>?1 ORDER BY key")
            .expect("query");
        let mut after = String::new();
        let mut observed = Vec::new();
        loop {
            let (page, size) =
                query_page_rows(&mut statement, [&after], 500, &cancel).expect("page");
            let continued = page.len() > size as usize;
            for (data, key) in page.into_iter().take(size as usize) {
                assert_eq!(data, text);
                after.clone_from(&key);
                observed.push(key);
            }
            if !continued {
                break;
            }
        }
        assert_eq!(observed, ["a", "b", "c", "d", "e"]);
        assert_eq!(
            code(query_page_rows(
                &mut statement,
                ["z"],
                1,
                &AtomicBool::new(true)
            )),
            ErrorCode::OperationCancelled
        );
    }

    #[test]
    fn exact_budget_lookahead_and_invalid_rows_fail_without_skipping() {
        let db = Connection::open_in_memory().expect("SQLite");
        db.execute_batch("CREATE TABLE rows(data,key TEXT PRIMARY KEY)")
            .expect("schema");
        db.execute(
            "INSERT INTO rows VALUES(?1,'a')",
            ["x".repeat(PAGE_JSON_BYTES - 1)],
        )
        .expect("exact row");
        db.execute(
            "INSERT INTO rows VALUES(?1,'b')",
            ["x".repeat(PAGE_JSON_BYTES)],
        )
        .expect("oversized row");
        let cancel = AtomicBool::new(false);
        let mut statement = db
            .prepare("SELECT data,key FROM rows WHERE key>?1 ORDER BY key")
            .expect("query");
        let (page, size) =
            query_page_rows(&mut statement, [""], 1, &cancel).expect("exact budget plus sentinel");
        assert_eq!(size, 1);
        assert_eq!(page.len(), 2);
        assert_eq!(page[0].0.len() + page[0].1.len(), PAGE_JSON_BYTES);
        assert!(page[1].0.is_empty() && page[1].1.is_empty());
        assert_eq!(
            code(query_page_rows(&mut statement, ["a"], 1, &cancel)),
            ErrorCode::ResourceLimit
        );
        drop(statement);
        for bad in [
            "INSERT INTO rows VALUES(x'ff','a')",
            "INSERT INTO rows VALUES(CAST(x'ff' AS TEXT),'a')",
            "INSERT INTO rows VALUES('ok',printf('%0130d',1))",
        ] {
            db.execute("DELETE FROM rows", []).expect("clear");
            db.execute(bad, []).expect("malformed stored row");
            let mut statement = db.prepare("SELECT data,key FROM rows").expect("query");
            assert_eq!(
                code(query_page_rows(&mut statement, [], 1, &cancel)),
                ErrorCode::ArtifactCorrupt
            );
        }
    }
}
