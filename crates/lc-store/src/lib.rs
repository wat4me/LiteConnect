pub mod db;
pub mod dpapi;
pub mod safe_storage;
pub mod secret;
pub mod snapshot;

pub use db::{
    AppDatabase, CURRENT_SCHEMA_VERSION, Collections, DB_FILE_NAME, Singletons, known_host_key,
};
pub use safe_storage::{ElectronCompatibleProtector, load_electron_master_key};
pub use secret::{EncryptedSecret, NoopUnavailableProtector, SecretProtector, seal_secret};
pub use snapshot::snapshot_database;
