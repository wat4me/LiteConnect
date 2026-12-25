use super::{AiProviderProfile, AppPreferences, GpuiBackend};
use lc_ai::{AiProtocol, AiRole};
use lc_db::DbConnectionConfig;
use lc_protocol::{Connection, Group, KnownHostEntry, LcError, LcResult};
use lc_store::{ElectronCompatibleProtector, SecretProtector};
use serde_json::{Value, json};
use std::path::PathBuf;
use std::sync::Arc;

impl GpuiBackend {
    // --- SSH Connections & Groups ---

    pub fn list_connections(&self) -> Vec<Connection> {
        self.db
            .lock()
            .ok()
            .and_then(|db| db.list_connections_redacted().ok())
            .unwrap_or_default()
    }

    pub fn list_groups(&self) -> Vec<Group> {
        self.db
            .lock()
            .ok()
            .and_then(|db| db.list_groups().ok())
            .unwrap_or_default()
    }

    pub fn save_group(&self, group: &Group) -> LcResult<()> {
        let db = self
            .db
            .lock()
            .map_err(|_| LcError::Internal("db lock poisoned".to_owned()))?;
        db.save_group(group)
    }

    pub fn delete_group(&self, id: &str) -> LcResult<()> {
        let db = self
            .db
            .lock()
            .map_err(|_| LcError::Internal("db lock poisoned".to_owned()))?;
        db.delete_group(id).map(|_| ())
    }

    pub fn save_connection(&self, conn: &Connection) -> LcResult<()> {
        let db = self
            .db
            .lock()
            .map_err(|_| LcError::Internal("db lock poisoned".to_owned()))?;
        db.save_connection_sealed(conn, self.secrets.as_ref())
    }

    pub fn toggle_pin(&self, conn: &Connection) -> LcResult<()> {
        let mut next = conn.clone();
        next.pinned = Some(!conn.pinned.unwrap_or(false));
        next.profile.password.clear();
        self.save_connection(&next)
    }

    pub fn delete_connection(&self, id: &str) -> LcResult<bool> {
        let db = self
            .db
            .lock()
            .map_err(|_| LcError::Internal("db lock poisoned".to_owned()))?;
        db.delete_connection(id)
    }

    pub fn trust_host_key(&self, host: &str, port: u16, fingerprint: &str) -> LcResult<()> {
        let db = self
            .db
            .lock()
            .map_err(|_| LcError::Internal("db lock poisoned".to_owned()))?;
        let _ = db.trust_known_host(host, port, fingerprint)?;
        Ok(())
    }

    // --- SFTP Bookmarks ---

    pub fn load_sftp_bookmarks(&self, connection_id: &str) -> Vec<String> {
        let key = format!("sftp-bookmarks:{connection_id}");
        self.db
            .lock()
            .ok()
            .and_then(|db| db.get_singleton::<Value>(&key).ok().flatten())
            .and_then(|v| v.as_array().cloned())
            .map(|arr| {
                arr.into_iter()
                    .filter_map(|v| v.as_str().map(str::to_owned))
                    .collect()
            })
            .unwrap_or_default()
    }

    pub fn save_sftp_bookmarks(&self, connection_id: &str, paths: &[String]) {
        let key = format!("sftp-bookmarks:{connection_id}");
        let arr: Vec<Value> = paths.iter().map(|p| Value::String(p.clone())).collect();
        if let Ok(db) = self.db.lock() {
            let _ = db.set_singleton(&key, &Value::Array(arr));
        }
    }

    pub fn load_sftp_global_bookmarks(&self) -> Vec<String> {
        self.load_sftp_bookmarks("__global__")
    }

    pub fn save_sftp_global_bookmarks(&self, paths: &[String]) {
        self.save_sftp_bookmarks("__global__", paths);
    }

    // --- Preferences, Known Hosts & Snippets persistence ---

    pub fn load_preferences(&self) -> AppPreferences {
        let mut prefs = AppPreferences::default();
        let Some(v) = self.db.lock().ok().and_then(|db| {
            db.get_singleton::<Value>(lc_store::Singletons::SETTINGS)
                .ok()
                .flatten()
        }) else {
            return prefs;
        };
        if let Some(theme) = v.get("theme").and_then(Value::as_str) {
            theme.clone_into(&mut prefs.theme);
        }
        if let Some(fs) = v.get("terminalFontSize").and_then(Value::as_f64) {
            #[allow(clippy::cast_possible_truncation)]
            let clamped = (fs as f32).clamp(10.0, 24.0);
            prefs.terminal_font_size = clamped;
        }
        if let Some(spacing @ (140 | 160 | 180)) = v.get("gpuiLineSpacing").and_then(Value::as_u64) {
            prefs.line_spacing = u16::try_from(spacing).unwrap_or(160);
        }
        prefs.compact_connections = v.get("gpuiCompactConnections").and_then(Value::as_bool).unwrap_or(false);
        if let Some(ka) = v.get("keepaliveInterval").and_then(Value::as_u64) {
            prefs.keepalive_secs = u32::try_from(ka).unwrap_or(30);
        }
        if let Some(dl) = v.get("downloadPath").and_then(Value::as_str) {
            dl.clone_into(&mut prefs.download_dir);
        }
        prefs
    }

    pub fn save_preferences(&self, prefs: &AppPreferences) {
        if let Ok(db) = self.db.lock() {
            let mut settings = db
                .get_singleton::<Value>(lc_store::Singletons::SETTINGS)
                .ok()
                .flatten()
                .unwrap_or_else(|| json!({}));
            if let Some(obj) = settings.as_object_mut() {
                obj.insert("theme".to_owned(), Value::String(prefs.theme.clone()));
                obj.insert(
                    "terminalFontSize".to_owned(),
                    json!(f64::from(prefs.terminal_font_size)),
                );
                obj.insert("gpuiLineSpacing".to_owned(), json!(prefs.line_spacing));
                obj.insert("gpuiCompactConnections".to_owned(), json!(prefs.compact_connections));
                obj.insert("keepaliveInterval".to_owned(), json!(prefs.keepalive_secs));
                obj.insert(
                    "downloadPath".to_owned(),
                    Value::String(prefs.download_dir.clone()),
                );
            }
            let _ = db.set_singleton(lc_store::Singletons::SETTINGS, &settings);
        }
    }

    pub fn list_known_hosts(&self) -> Vec<KnownHostEntry> {
        self.db
            .lock()
            .ok()
            .and_then(|db| db.list_known_hosts().ok())
            .unwrap_or_default()
    }

    pub fn remove_known_host(&self, host: &str, port: u16) -> Result<(), String> {
        let db = self.db.lock().map_err(|e| e.to_string())?;
        db.remove_known_host(host, port)
            .map(|_| ())
            .map_err(|e| e.to_string())
    }

    pub fn load_snippets(&self) -> Vec<(String, String, String)> {
        let stored = self
            .db
            .lock()
            .ok()
            .and_then(|db| db.get_singleton::<Value>("command-snippets").ok().flatten());
        let Some(arr) = stored.and_then(|v| v.as_array().cloned()) else {
            return vec![
                (
                    "preset-1".to_owned(),
                    "查看磁盘空间".to_owned(),
                    "df -h".to_owned(),
                ),
                (
                    "preset-2".to_owned(),
                    "查看内存使用".to_owned(),
                    "free -h".to_owned(),
                ),
                (
                    "preset-3".to_owned(),
                    "查看监听端口".to_owned(),
                    "ss -tulpn".to_owned(),
                ),
            ];
        };
        arr.into_iter()
            .filter_map(|v| {
                let id = v.get("id").and_then(Value::as_str)?.to_owned();
                let name = v.get("name").and_then(Value::as_str)?.to_owned();
                let command = v.get("command").and_then(Value::as_str)?.to_owned();
                Some((id, name, command))
            })
            .collect()
    }

    pub fn save_snippets(&self, items: &[(String, String, String)]) {
        let arr: Vec<Value> = items
            .iter()
            .map(|(id, name, command)| json!({ "id": id, "name": name, "command": command }))
            .collect();
        if let Ok(db) = self.db.lock() {
            let _ = db.set_singleton("command-snippets", &Value::Array(arr));
        }
    }

    // --- AI Profile & History persistence ---

    pub fn load_ai_profile(&self) -> AiProviderProfile {
        let stored = self.db.lock().ok().and_then(|db| {
            db.get_ai_settings_unsealed(self.secrets.as_ref())
                .ok()
                .flatten()
        });
        let Some(val) = stored else {
            return AiProviderProfile::default();
        };
        let active_id = val.get("activeProviderId").and_then(Value::as_str);
        let active_model = val
            .get("activeModel")
            .and_then(Value::as_str)
            .unwrap_or_default();
        let provider = val
            .get("providers")
            .and_then(Value::as_array)
            .and_then(|arr| {
                arr.iter()
                    .find(|p| p.get("id").and_then(Value::as_str) == active_id)
                    .or_else(|| arr.first())
            });
        let Some(p) = provider else {
            return AiProviderProfile::default();
        };
        let protocol = match p.get("protocol").and_then(Value::as_str) {
            Some("openai-responses") => AiProtocol::OpenAiResponses,
            Some("anthropic") => AiProtocol::Anthropic,
            _ => AiProtocol::OpenAiChat,
        };
        let model = if active_model.is_empty() {
            p.get("models")
                .and_then(Value::as_array)
                .and_then(|m| m.first())
                .and_then(|m| m.get("id"))
                .and_then(Value::as_str)
                .unwrap_or("gpt-4o-mini")
                .to_owned()
        } else {
            active_model.to_owned()
        };
        AiProviderProfile {
            protocol,
            base_url: p
                .get("baseUrl")
                .and_then(Value::as_str)
                .unwrap_or("https://api.openai.com/v1")
                .to_owned(),
            api_key: p
                .get("apiKey")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_owned(),
            model,
        }
    }

    pub fn save_ai_profile(&self, profile: &AiProviderProfile) -> LcResult<()> {
        let proto_str = match profile.protocol {
            AiProtocol::OpenAiChat => "openai",
            AiProtocol::OpenAiResponses => "openai-responses",
            AiProtocol::Anthropic => "anthropic",
        };
        let payload = json!({
            "activeProviderId": "default",
            "activeModel": profile.model.trim(),
            "systemPrompt": "You are LiteConnect SSH assistant. Be concise and helpful.",
            "providers": [{
                "id": "default",
                "name": "默认接口",
                "protocol": proto_str,
                "baseUrl": profile.base_url.trim(),
                "apiKey": profile.api_key.trim(),
                "models": [{ "id": profile.model.trim() }]
            }]
        });
        let db = self
            .db
            .lock()
            .map_err(|_| LcError::Internal("db lock poisoned".to_owned()))?;
        db.save_ai_settings_sealed(&payload, self.secrets.as_ref())
    }

    pub fn load_ai_history(&self, scope_id: &str) -> Vec<(AiRole, String, String)> {
        let stored = self
            .db
            .lock()
            .ok()
            .and_then(|db| db.get_ai_session_store(scope_id).ok().flatten());
        let Some(arr) = stored.and_then(|v| v.as_array().cloned()) else {
            return Vec::new();
        };
        arr.into_iter()
            .filter_map(|item| {
                let role = match item.get("role").and_then(Value::as_str)? {
                    "user" => AiRole::User,
                    "assistant" => AiRole::Assistant,
                    _ => return None,
                };
                let content = item
                    .get("content")
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_owned();
                let reasoning = item
                    .get("reasoning")
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_owned();
                Some((role, content, reasoning))
            })
            .collect()
    }

    pub fn save_ai_history(&self, scope_id: &str, items: &[(AiRole, String, String)]) {
        let arr: Vec<Value> = items
            .iter()
            .map(|(role, content, reasoning)| {
                let r = if *role == AiRole::User {
                    "user"
                } else {
                    "assistant"
                };
                json!({ "role": r, "content": content, "reasoning": reasoning })
            })
            .collect();
        if let Ok(db) = self.db.lock() {
            let _ = db.save_ai_session_store(scope_id, &Value::Array(arr));
        }
    }

    pub fn load_ai_threads(&self) -> Vec<(String, String)> {
        let raw = self
            .db
            .lock()
            .ok()
            .and_then(|db| db.get_singleton::<Value>("ai-threads-index").ok().flatten());
        let Some(arr) = raw.and_then(|v| v.as_array().cloned()) else {
            return vec![("global".to_owned(), "默认对话".to_owned())];
        };
        let list: Vec<(String, String)> = arr
            .into_iter()
            .filter_map(|v| {
                let id = v.get("id").and_then(Value::as_str)?.to_owned();
                let title = v.get("title").and_then(Value::as_str)?.to_owned();
                Some((id, title))
            })
            .collect();
        if list.is_empty() {
            vec![("global".to_owned(), "默认对话".to_owned())]
        } else {
            list
        }
    }

    pub fn save_ai_threads(&self, threads: &[(String, String)]) {
        let arr: Vec<Value> = threads
            .iter()
            .map(|(id, title)| json!({ "id": id, "title": title }))
            .collect();
        if let Ok(db) = self.db.lock() {
            let _ = db.set_singleton("ai-threads-index", &Value::Array(arr));
        }
    }

    // --- Database Connection Configs ---

    pub fn list_db_connections(&self) -> Vec<DbConnectionConfig> {
        let list = self
            .db
            .lock()
            .ok()
            .and_then(|db| db.list_db_connections_redacted().ok())
            .unwrap_or_default();
        list.into_iter()
            .filter_map(|v| serde_json::from_value(v).ok())
            .collect()
    }

    pub fn save_db_connection(&self, cfg: &DbConnectionConfig) -> LcResult<()> {
        let val = serde_json::to_value(cfg)
            .map_err(|err| LcError::InvalidInput(format!("数据库配置无效: {err}")))?;
        let db = self
            .db
            .lock()
            .map_err(|_| LcError::Internal("db lock poisoned".to_owned()))?;
        let _ = db.save_db_connection_sealed(&val, self.secrets.as_ref())?;
        Ok(())
    }

    pub fn delete_db_connection(&self, id: &str) -> LcResult<bool> {
        let mgr = self.db_manager.clone();
        let id_owned = id.to_owned();
        self.rt.spawn(async move {
            mgr.disconnect_by_connection_id(&id_owned).await;
        });
        let db = self
            .db
            .lock()
            .map_err(|_| LcError::Internal("db lock poisoned".to_owned()))?;
        db.delete_db_connection(id)
    }
}

pub(super) fn build_secret_protector() -> Arc<dyn SecretProtector> {
    if let Ok(appdata) = std::env::var("APPDATA") {
        let electron_local_state = PathBuf::from(appdata)
            .join("lite-connect")
            .join("Local State");
        if electron_local_state.exists() {
            return Arc::new(ElectronCompatibleProtector::with_electron_local_state(
                electron_local_state,
            ));
        }
    }
    Arc::new(ElectronCompatibleProtector::new())
}
