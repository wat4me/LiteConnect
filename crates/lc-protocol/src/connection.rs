use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::BTreeMap;

/// Mirrors `LocalForward` in `shared/types/connection.ts`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LocalForward {
    pub local_port: u16,
    pub remote_host: String,
    pub remote_port: u16,
}

/// Mirrors `RemoteForward` in `shared/types/connection.ts`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteForward {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub remote_host: Option<String>,
    pub remote_port: u16,
    pub local_host: String,
    pub local_port: u16,
}

/// Mirrors `DynamicForward` in `shared/types/connection.ts`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DynamicForward {
    pub local_port: u16,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum X11Mode {
    #[default]
    Auto,
    Off,
    Custom,
}

/// Auth and tunnel fields needed to open an SSH session.
/// Mirrors `SshConnectProfile` in `shared/types/connection.ts`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SshConnectProfile {
    pub id: String,
    pub name: String,
    pub host: String,
    pub port: u16,
    pub username: String,
    #[serde(default)]
    pub password: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub keepalive_interval: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub x11_forwarding: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub x11_mode: Option<X11Mode>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub x11_host: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub x11_display: Option<u16>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub private_key: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub jump_host: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub jump_port: Option<u16>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub jump_username: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub jump_password: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub jump_private_key: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub use_agent: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub local_forwards: Option<Vec<LocalForward>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub remote_forwards: Option<Vec<RemoteForward>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub dynamic_forwards: Option<Vec<DynamicForward>>,
}

/// Persisted SSH connection document compatible with Electron `liteconnect.sqlite`.
/// Unknown future/legacy fields are preserved losslessly in `extra`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Connection {
    #[serde(flatten)]
    pub profile: SshConnectProfile,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub encrypted: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub private_key_encrypted: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub jump_password_encrypted: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub jump_private_key_encrypted: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub group: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub order: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub color_tag: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub pinned: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub use_count: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub last_connected_at: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub has_private_key: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub has_jump_password: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub has_jump_private_key: Option<bool>,
    pub created_at: i64,
    pub updated_at: i64,
    #[serde(flatten)]
    pub extra: BTreeMap<String, Value>,
}

impl Connection {
    /// Returns a copy safe to send to a UI list view with secret payloads stripped.
    #[must_use]
    pub fn redacted_for_list(&self) -> Self {
        let mut copy = self.clone();
        let had_private_key = copy
            .profile
            .private_key
            .as_deref()
            .is_some_and(|value| !value.is_empty());
        let had_jump_password = copy
            .profile
            .jump_password
            .as_deref()
            .is_some_and(|value| !value.is_empty());
        let had_jump_private_key = copy
            .profile
            .jump_private_key
            .as_deref()
            .is_some_and(|value| !value.is_empty());

        copy.profile.password.clear();
        copy.profile.private_key = None;
        copy.profile.jump_password = None;
        copy.profile.jump_private_key = None;
        copy.encrypted = Some(false);
        copy.private_key_encrypted = Some(false);
        copy.jump_password_encrypted = Some(false);
        copy.jump_private_key_encrypted = Some(false);
        copy.has_private_key = Some(had_private_key || copy.has_private_key.unwrap_or(false));
        copy.has_jump_password = Some(had_jump_password || copy.has_jump_password.unwrap_or(false));
        copy.has_jump_private_key =
            Some(had_jump_private_key || copy.has_jump_private_key.unwrap_or(false));
        copy
    }
}

/// Mirrors `Group` in `shared/types/connection.ts`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Group {
    pub id: String,
    pub name: String,
    pub order: i64,
    pub is_default: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub parent_id: Option<String>,
}

/// Mirrors `SavedCredential` in `shared/types/connection.ts`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SavedCredential {
    pub id: String,
    pub name: String,
    pub username: String,
    #[serde(default)]
    pub password: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub encrypted: Option<bool>,
    pub created_at: i64,
    pub updated_at: i64,
}

/// Mirrors `KnownHostEntry` in `shared/types/connection.ts`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct KnownHostEntry {
    pub host: String,
    pub port: u16,
    pub fingerprint: String,
    pub first_seen: i64,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn connection_json_matches_electron_camel_case_contract() -> Result<(), serde_json::Error> {
        let raw = r#"{
            "id": "conn-1",
            "name": "Prod Web",
            "host": "10.0.0.10",
            "port": 22,
            "username": "root",
            "password": "secret-password",
            "privateKey": "-----BEGIN KEY-----",
            "encrypted": true,
            "pinned": true,
            "createdAt": 1700000000000,
            "updatedAt": 1700000001000,
            "futureField": "preserved"
        }"#;

        let conn: Connection = serde_json::from_str(raw)?;
        assert_eq!(conn.profile.id, "conn-1");
        assert_eq!(conn.profile.port, 22);
        assert_eq!(conn.pinned, Some(true));
        assert_eq!(
            conn.extra.get("futureField"),
            Some(&Value::String("preserved".to_owned()))
        );

        let redacted = conn.redacted_for_list();
        assert!(redacted.profile.password.is_empty());
        assert!(redacted.profile.private_key.is_none());
        assert_eq!(redacted.has_private_key, Some(true));

        let roundtrip = serde_json::to_value(&redacted)?;
        assert_eq!(roundtrip["createdAt"], 1_700_000_000_000_i64);
        assert_eq!(roundtrip["futureField"], "preserved");
        Ok(())
    }
}
