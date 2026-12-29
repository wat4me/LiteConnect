//! Consistent copies of an application database, used to import data from another
//! install (Electron, earlier Rust builds) without touching the source.
use lc_protocol::{LcError, LcResult};
use rusqlite::{Connection, OpenFlags};
use std::path::Path;

/// Writes a consistent snapshot of the SQLite database at `src` to `dest`.
///
/// The source is opened read-only and copied with `VACUUM INTO`, which includes
/// committed WAL content and works while another process has the database open.
/// The copy is written next to `dest` and renamed into place, so `dest` is either
/// absent or complete. Fails if `dest` already exists.
pub fn snapshot_database(src: &Path, dest: &Path) -> LcResult<()> {
    if dest.exists() {
        return Err(LcError::Storage(format!(
            "snapshot target `{}` already exists",
            dest.display()
        )));
    }
    if let Some(parent) = dest.parent()
        && !parent.as_os_str().is_empty()
    {
        std::fs::create_dir_all(parent).map_err(|err| {
            LcError::Storage(format!("failed to create `{}`: {err}", parent.display()))
        })?;
    }
    let tmp = dest.with_extension("import-tmp");
    // A leftover from an interrupted import is incomplete by definition.
    let _ = std::fs::remove_file(&tmp);

    let conn = Connection::open_with_flags(
        src,
        OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )
    .map_err(|err| LcError::Storage(format!("failed to open `{}`: {err}", src.display())))?;
    conn.busy_timeout(std::time::Duration::from_secs(5))
        .map_err(|err| LcError::Storage(format!("failed to set busy timeout: {err}")))?;
    let tmp_str = tmp
        .to_str()
        .ok_or_else(|| LcError::Storage("snapshot path is not valid UTF-8".to_owned()))?;
    conn.execute("VACUUM INTO ?1", [tmp_str]).map_err(|err| {
        let _ = std::fs::remove_file(&tmp);
        LcError::Storage(format!("failed to snapshot `{}`: {err}", src.display()))
    })?;
    drop(conn);

    std::fs::rename(&tmp, dest).map_err(|err| {
        let _ = std::fs::remove_file(&tmp);
        LcError::Storage(format!("failed to move snapshot into place: {err}"))
    })
}

#[cfg(test)]
#[allow(clippy::expect_used)]
mod tests {
    use super::*;

    #[test]
    fn snapshot_copies_wal_content_and_leaves_source_unchanged() {
        let dir = tempfile::tempdir().expect("tempdir");
        let src = dir.path().join("src.sqlite");
        let dest = dir.path().join("out").join("dest.sqlite");

        let writer = Connection::open(&src).expect("open src");
        writer
            .execute_batch(
                "PRAGMA journal_mode = WAL;
                 CREATE TABLE t (v TEXT);
                 INSERT INTO t VALUES ('a'), ('b');",
            )
            .expect("seed");
        // Keep `writer` open so the rows may still live only in the WAL file.
        let before = std::fs::metadata(&src).expect("meta").len();

        snapshot_database(&src, &dest).expect("snapshot");

        let copy = Connection::open(&dest).expect("open dest");
        let n: i64 = copy
            .query_row("SELECT COUNT(*) FROM t", [], |r| r.get(0))
            .expect("count");
        assert_eq!(n, 2);
        assert_eq!(std::fs::metadata(&src).expect("meta").len(), before);
        assert!(!dest.with_extension("import-tmp").exists());
        drop(writer);
    }

    #[test]
    fn snapshot_refuses_to_overwrite_existing_target() {
        let dir = tempfile::tempdir().expect("tempdir");
        let src = dir.path().join("src.sqlite");
        let dest = dir.path().join("dest.sqlite");
        Connection::open(&src)
            .expect("open")
            .execute_batch("CREATE TABLE t (v TEXT);")
            .expect("seed");
        std::fs::write(&dest, b"keep me").expect("write");
        assert!(snapshot_database(&src, &dest).is_err());
        assert_eq!(std::fs::read(&dest).expect("read"), b"keep me");
    }
}
