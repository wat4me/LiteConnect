//! Where the app keeps its data, and the one-time import from earlier installs.
//!
//! The data directory is `<data_dir>/com.liteconnect.app` (`%APPDATA%` on Windows).
//! It is separate from the Electron directory, so the two apps never share a live
//! database. On first start, when that directory has no database yet, the Electron
//! data is copied in; the experimental Rust directory is used only when no Electron
//! data exists. Sources are opened read-only and never
//! modified, so the import can be repeated by deleting the new directory.
use lc_protocol::LcResult;
use lc_store::{DB_FILE_NAME, snapshot_database};
use std::path::{Path, PathBuf};

pub const DATA_DIR_NAME: &str = "com.liteconnect.app";
/// Experimental directory used by Rust builds before the switch to `main`.
const LEGACY_RUST_DIR_NAME: &str = "com.liteconnect.rust-exp";
/// Electron `userData` directory names: package name, then product name.
const ELECTRON_DIR_NAMES: [&str; 2] = ["lite-connect", "LiteConnect"];
/// Chromium file holding the DPAPI-wrapped key for Electron `safeStorage` secrets.
pub const LOCAL_STATE_FILE: &str = "Local State";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ImportSource {
    LegacyRustBuild,
    Electron,
}

impl ImportSource {
    pub const fn label(self) -> &'static str {
        match self {
            Self::LegacyRustBuild => "早期 Rust 测试版",
            Self::Electron => "Electron 版",
        }
    }
}

#[derive(Debug)]
pub struct PreparedDataDir {
    pub dir: PathBuf,
    pub db_path: PathBuf,
    /// `Local State` file to load Electron-encrypted secrets with, if one exists.
    pub local_state: Option<PathBuf>,
    /// Set when this start imported data from an earlier install.
    pub imported: Option<(ImportSource, PathBuf)>,
}

fn electron_dirs(base: &Path) -> impl Iterator<Item = PathBuf> + '_ {
    ELECTRON_DIR_NAMES.iter().map(move |n| base.join(n))
}

/// Resolves the data directory under `base` and performs the first-start import.
/// Import failures are logged and fall back to an empty database; they never stop startup.
pub fn prepare(base: &Path) -> PreparedDataDir {
    let dir = base.join(DATA_DIR_NAME);
    let db_path = dir.join(DB_FILE_NAME);

    let mut imported = None;
    if !db_path.exists() {
        // Electron is the released product, so its data wins. The experimental Rust
        // directory only exists on developer and tester machines and is a fallback.
        let candidates = electron_dirs(base)
            .map(|d| (ImportSource::Electron, d))
            .chain(std::iter::once((
                ImportSource::LegacyRustBuild,
                base.join(LEGACY_RUST_DIR_NAME),
            )));
        for (source, src_dir) in candidates {
            let src_db = src_dir.join(DB_FILE_NAME);
            if !src_db.is_file() {
                continue;
            }
            match snapshot_database(&src_db, &db_path) {
                Ok(()) => {
                    tracing::info!(source = ?source, from = %src_db.display(), "imported data");
                    imported = Some((source, src_dir));
                    break;
                }
                Err(err) => {
                    tracing::error!(from = %src_db.display(), "data import failed: {err}");
                }
            }
        }
    }

    // Keep a private copy of the Electron key file so secrets stay readable after
    // Electron is uninstalled. Copy only once; never overwrite.
    let own_local_state = dir.join(LOCAL_STATE_FILE);
    if !own_local_state.exists()
        && let Some(src) = electron_dirs(base)
            .map(|d| d.join(LOCAL_STATE_FILE))
            .find(|p| p.is_file())
        && let Err(err) = copy_new(&src, &own_local_state)
    {
        tracing::error!(from = %src.display(), "copying Local State failed: {err}");
    }
    let local_state = std::iter::once(own_local_state)
        .chain(electron_dirs(base).map(|d| d.join(LOCAL_STATE_FILE)))
        .find(|p| p.is_file());

    PreparedDataDir {
        dir,
        db_path,
        local_state,
        imported,
    }
}

fn copy_new(src: &Path, dest: &Path) -> LcResult<()> {
    if let Some(parent) = dest.parent() {
        std::fs::create_dir_all(parent)
            .map_err(|e| lc_protocol::LcError::Storage(format!("create dir: {e}")))?;
    }
    std::fs::copy(src, dest)
        .map(|_| ())
        .map_err(|e| lc_protocol::LcError::Storage(format!("copy: {e}")))
}

#[cfg(test)]
#[allow(clippy::expect_used)]
mod tests {
    use super::*;

    fn seed_db(dir: &Path, marker: &str) {
        std::fs::create_dir_all(dir).expect("mkdir");
        let conn = rusqlite::Connection::open(dir.join(DB_FILE_NAME)).expect("open");
        conn.execute_batch(&format!(
            "CREATE TABLE marker (v TEXT); INSERT INTO marker VALUES ('{marker}');"
        ))
        .expect("seed");
    }

    fn marker(db: &Path) -> String {
        rusqlite::Connection::open(db)
            .expect("open")
            .query_row("SELECT v FROM marker", [], |r| r.get(0))
            .expect("marker")
    }

    #[test]
    fn fresh_machine_gets_empty_dir_without_import() {
        let base = tempfile::tempdir().expect("tempdir");
        let p = prepare(base.path());
        assert_eq!(p.dir, base.path().join(DATA_DIR_NAME));
        assert!(p.imported.is_none());
        assert!(p.local_state.is_none());
        assert!(!p.db_path.exists());
    }

    #[test]
    fn imports_electron_data_and_key_without_touching_source() {
        let base = tempfile::tempdir().expect("tempdir");
        let electron = base.path().join("lite-connect");
        seed_db(&electron, "electron");
        std::fs::write(electron.join(LOCAL_STATE_FILE), b"{}").expect("local state");

        let p = prepare(base.path());
        assert_eq!(
            p.imported.as_ref().map(|i| i.0),
            Some(ImportSource::Electron)
        );
        assert_eq!(marker(&p.db_path), "electron");
        assert_eq!(p.local_state, Some(p.dir.join(LOCAL_STATE_FILE)));
        assert_eq!(marker(&electron.join(DB_FILE_NAME)), "electron");
    }

    #[test]
    fn electron_wins_over_legacy_rust_build() {
        let base = tempfile::tempdir().expect("tempdir");
        seed_db(&base.path().join(LEGACY_RUST_DIR_NAME), "rust-exp");
        let electron = base.path().join("LiteConnect");
        seed_db(&electron, "electron");
        std::fs::write(electron.join(LOCAL_STATE_FILE), b"{}").expect("local state");

        let p = prepare(base.path());
        assert_eq!(
            p.imported.as_ref().map(|i| i.0),
            Some(ImportSource::Electron)
        );
        assert_eq!(marker(&p.db_path), "electron");
        assert!(p.dir.join(LOCAL_STATE_FILE).is_file());
    }

    #[test]
    fn legacy_rust_build_is_the_fallback_without_electron_data() {
        let base = tempfile::tempdir().expect("tempdir");
        seed_db(&base.path().join(LEGACY_RUST_DIR_NAME), "rust-exp");

        let p = prepare(base.path());
        assert_eq!(
            p.imported.as_ref().map(|i| i.0),
            Some(ImportSource::LegacyRustBuild)
        );
        assert_eq!(marker(&p.db_path), "rust-exp");
    }

    #[test]
    fn existing_database_is_never_replaced() {
        let base = tempfile::tempdir().expect("tempdir");
        seed_db(&base.path().join(DATA_DIR_NAME), "current");
        seed_db(&base.path().join("lite-connect"), "electron");

        let p = prepare(base.path());
        assert!(p.imported.is_none());
        assert_eq!(marker(&p.db_path), "current");
    }
}
