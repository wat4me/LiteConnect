use super::{AiProviderProfile, AppPreferences, GpuiBackend};
use crate::views_ai::AiThreadSummary;
use lc_ai::{AiProtocol, AiRole};
use lc_db::DbConnectionConfig;
use lc_protocol::{Connection, Group, KnownHostEntry, LcError, LcResult};
use lc_store::{ElectronCompatibleProtector, SecretProtector};
use serde_json::{Value, json};
use std::collections::HashSet;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};
use uuid::Uuid;

fn epoch_ms_now() -> i64 {
    i64::try_from(
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_millis(),
    )
    .unwrap_or(0)
}

/// Matches Electron's `aiHistoryIdForHost` (`electron/ai/history/historyScope.ts`).
pub fn ai_history_id_for_host(host: &str, port: u16) -> Option<String> {
    let mut normalized = host.trim().to_ascii_lowercase();
    if normalized.starts_with('[') && normalized.ends_with(']') && normalized.len() >= 2 {
        normalized = normalized[1..normalized.len() - 1].to_owned();
    }
    if normalized.ends_with('.') {
        normalized.pop();
    }
    if normalized.is_empty() {
        return None;
    }
    let normalized_port = if port > 0 { port } else { 22 };
    Some(format!("host-v1:{normalized_port}:{normalized}"))
}

/// Matches Electron's `workspaceHistoryId` (`electron/ai/workspace/workspaceScopes.ts`).
pub fn workspace_history_id(workspace_id: &str) -> String {
    format!("workspace-v1:{workspace_id}")
}

/// Matches Electron's v2 message document collection (`documents.collection`).
pub fn ai_msg_v2_collection(scope_id: &str, thread_id: &str) -> String {
    format!("ai-msg-v2:{scope_id}:{thread_id}")
}

fn parse_message_values(arr: &[Value]) -> Vec<(AiRole, String, String)> {
    arr.iter()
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
                .get("reasoningContent")
                .or_else(|| item.get("reasoning"))
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_owned();
            Some((role, content, reasoning))
        })
        .collect()
}

fn parse_electron_threads(
    raw: &Value,
    scope_id: &str,
    host_label: &str,
    connection_ids: &[String],
) -> Vec<AiThreadSummary> {
    let Some(threads) = raw.get("threads").and_then(Value::as_array) else {
        // Legacy GPUI flat-array fallback for `global`.
        if let Some(arr) = raw.as_array()
            && !arr.is_empty()
        {
            return vec![AiThreadSummary {
                scope_id: scope_id.to_owned(),
                id: "global".to_owned(),
                title: "默认对话".to_owned(),
                host_label: host_label.to_owned(),
                connection_ids: connection_ids.to_vec(),
                updated_at: 0,
                message_count: arr.len(),
                pinned: false,
                archived: false,
            }];
        }
        return Vec::new();
    };
    let mut out = Vec::new();
    for thread in threads {
        let Some(id) = thread.get("id").and_then(Value::as_str).filter(|s| !s.is_empty()) else {
            continue;
        };
        let msg_count = thread
            .get("messages")
            .and_then(Value::as_array)
            .map_or(0, Vec::len);
        if msg_count == 0 {
            continue;
        }
        let custom_title = thread
            .get("customTitle")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty());
        let raw_title = thread
            .get("title")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty());
        let title: String = custom_title
            .or(raw_title)
            .unwrap_or(host_label)
            .chars()
            .take(80)
            .collect();
        let updated_at = thread
            .get("updatedAt")
            .and_then(Value::as_i64)
            .filter(|&v| v > 0)
            .or_else(|| thread.get("createdAt").and_then(Value::as_i64))
            .unwrap_or(0);
        let pinned = thread.get("pinned").and_then(Value::as_bool).unwrap_or(false);
        let archived = thread
            .get("archived")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        out.push(AiThreadSummary {
            scope_id: scope_id.to_owned(),
            id: id.to_owned(),
            title,
            host_label: host_label.to_owned(),
            connection_ids: connection_ids.to_vec(),
            updated_at,
            message_count: msg_count,
            pinned,
            archived,
        });
    }
    out
}

fn parse_electron_messages(raw: &Value, thread_id: &str) -> Vec<(AiRole, String, String)> {
    let msg_array = if let Some(threads) = raw.get("threads").and_then(Value::as_array) {
        threads
            .iter()
            .find(|t| t.get("id").and_then(Value::as_str) == Some(thread_id))
            .and_then(|t| t.get("messages"))
            .and_then(Value::as_array)
    } else {
        raw.as_array()
    };
    let Some(arr) = msg_array else {
        return Vec::new();
    };
    parse_message_values(arr)
}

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

    fn load_ai_settings_value(&self) -> Option<Value> {
        let db = self.db.lock().ok()?;
        // Electron stores AI config under `singletons['settings'].ai`.
        if let Ok(Some(settings)) = db.get_singleton::<Value>(lc_store::Singletons::SETTINGS)
            && let Some(mut ai) = settings.get("ai").cloned()
        {
            if let Some(providers) = ai.get_mut("providers").and_then(Value::as_array_mut) {
                for provider in providers {
                    let encrypted = provider
                        .get("apiKeyEncrypted")
                        .and_then(Value::as_bool)
                        .unwrap_or(false);
                    if encrypted
                        && let Some(cipher) = provider
                            .get("apiKey")
                            .and_then(Value::as_str)
                            .filter(|s| !s.is_empty())
                            .map(str::to_owned)
                        && let Some(obj) = provider.as_object_mut()
                    {
                        let plain = self.secrets.decrypt(&cipher, "apiKey").unwrap_or_default();
                        obj.insert("apiKey".to_owned(), Value::String(plain));
                        obj.remove("apiKeyEncrypted");
                    }
                }
            }
            return Some(ai);
        }
        // Fallback for older GPUI standalone `ai-settings` singleton.
        db.get_ai_settings_unsealed(self.secrets.as_ref())
            .ok()
            .flatten()
    }

    pub fn load_ai_configured_models(&self) -> Vec<String> {
        let Some(val) = self.load_ai_settings_value() else {
            return Vec::new();
        };
        let active_id = val.get("activeProviderId").and_then(Value::as_str);
        let provider = val
            .get("providers")
            .and_then(Value::as_array)
            .and_then(|arr| {
                arr.iter()
                    .find(|p| p.get("id").and_then(Value::as_str) == active_id)
                    .or_else(|| arr.first())
            });
        let Some(models) = provider.and_then(|p| p.get("models")).and_then(Value::as_array) else {
            return Vec::new();
        };
        let mut out = Vec::new();
        for m in models {
            let id = m
                .as_str()
                .or_else(|| m.get("id").and_then(Value::as_str))
                .map(str::trim)
                .filter(|s| !s.is_empty());
            if let Some(id) = id {
                out.push(id.to_owned());
            }
        }
        out
    }

    pub fn load_ai_profile(&self) -> AiProviderProfile {
        let Some(val) = self.load_ai_settings_value() else {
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
                .and_then(|m| m.as_str().or_else(|| m.get("id").and_then(Value::as_str)))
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
        let model_id = profile.model.trim();
        let db = self
            .db
            .lock()
            .map_err(|_| LcError::Internal("db lock poisoned".to_owned()))?;
        let mut settings = db
            .get_singleton::<Value>(lc_store::Singletons::SETTINGS)
            .ok()
            .flatten()
            .filter(Value::is_object)
            .unwrap_or_else(|| json!({}));

        let mut ai = settings
            .get("ai")
            .cloned()
            .filter(Value::is_object)
            .or_else(|| {
                db.get_ai_settings_unsealed(self.secrets.as_ref())
                    .ok()
                    .flatten()
            })
            .unwrap_or_else(|| {
                json!({
                    "activeProviderId": "default",
                    "activeModel": model_id,
                    "systemPrompt": "You are LiteConnect SSH assistant. Be concise and helpful.",
                    "providers": []
                })
            });

        if let Some(obj) = ai.as_object_mut() {
            let active_id = obj
                .get("activeProviderId")
                .and_then(Value::as_str)
                .map(str::to_owned);
            obj.insert("activeModel".to_owned(), Value::String(model_id.to_owned()));
            let api_key_plain = profile.api_key.trim();
            let (stored_key, is_enc) = if api_key_plain.is_empty() {
                (String::new(), false)
            } else {
                match self.secrets.encrypt(api_key_plain) {
                    Ok(cipher) => (cipher, true),
                    Err(_) => (api_key_plain.to_owned(), false),
                }
            };
            let providers = obj.entry("providers").or_insert_with(|| json!([]));
            if let Some(arr) = providers.as_array_mut() {
                let target_idx = active_id
                    .as_deref()
                    .and_then(|aid| {
                        arr.iter()
                            .position(|p| p.get("id").and_then(Value::as_str) == Some(aid))
                    })
                    .or_else(|| (!arr.is_empty()).then_some(0));
                if let Some(idx) = target_idx
                    && let Some(p_obj) = arr[idx].as_object_mut()
                {
                    p_obj.insert("protocol".to_owned(), Value::String(proto_str.to_owned()));
                    p_obj.insert(
                        "baseUrl".to_owned(),
                        Value::String(profile.base_url.trim().to_owned()),
                    );
                    p_obj.insert("apiKey".to_owned(), Value::String(stored_key));
                    p_obj.insert("apiKeyEncrypted".to_owned(), Value::Bool(is_enc));
                    if !model_id.is_empty() {
                        let models = p_obj.entry("models").or_insert_with(|| json!([]));
                        if let Some(m_arr) = models.as_array_mut() {
                            let has_model = m_arr.iter().any(|m| {
                                m.as_str()
                                    .or_else(|| m.get("id").and_then(Value::as_str))
                                    == Some(model_id)
                            });
                            if !has_model {
                                m_arr.push(json!({ "id": model_id }));
                            }
                        }
                    }
                } else {
                    arr.push(json!({
                        "id": "default",
                        "name": "默认接口",
                        "protocol": proto_str,
                        "baseUrl": profile.base_url.trim(),
                        "apiKey": stored_key,
                        "apiKeyEncrypted": is_enc,
                        "models": [{ "id": model_id }]
                    }));
                    obj.insert("activeProviderId".to_owned(), Value::String("default".to_owned()));
                }
            }
        }

        if let Some(s_obj) = settings.as_object_mut() {
            s_obj.insert("ai".to_owned(), ai);
        }
        db.set_singleton(lc_store::Singletons::SETTINGS, &settings)
    }

    /// Reads Electron-compatible AI threads from `host-v1:*`, `ai-workspace-scopes-v1`
    /// (`workspace-v1:*`), and standalone `global`.
    pub fn list_ai_workspace_threads(&self, connections: &[Connection]) -> Vec<AiThreadSummary> {
        let Ok(db) = self.db.lock() else {
            return Vec::new();
        };
        let mut items = Vec::new();
        let mut seen_host_scopes = HashSet::new();

        for conn in connections {
            let Some(scope_id) = ai_history_id_for_host(&conn.profile.host, conn.profile.port)
            else {
                continue;
            };
            if !seen_host_scopes.insert(scope_id.clone()) {
                continue;
            }
            let Ok(Some(raw)) = db.get_ai_session_store(&scope_id) else {
                continue;
            };
            let host_label = if conn.profile.name.trim().is_empty() {
                format!("{}:{}", conn.profile.host, conn.profile.port)
            } else {
                conn.profile.name.clone()
            };
            items.extend(parse_electron_threads(
                &raw,
                &scope_id,
                &host_label,
                std::slice::from_ref(&conn.profile.id),
            ));
        }

        if let Ok(Some(scopes)) = db.get_singleton::<Value>("ai-workspace-scopes-v1")
            && let Some(arr) = scopes.as_array()
        {
            for scope in arr {
                let Some(ws_id) = scope.get("id").and_then(Value::as_str) else {
                    continue;
                };
                let conn_ids: Vec<String> = scope
                    .get("connectionIds")
                    .and_then(Value::as_array)
                    .map(|list| {
                        list.iter()
                            .filter_map(|v| v.as_str().map(str::to_owned))
                            .collect()
                    })
                    .unwrap_or_default();
                let scope_id = workspace_history_id(ws_id);
                let Ok(Some(raw)) = db.get_ai_session_store(&scope_id) else {
                    continue;
                };
                let label_parts: Vec<String> = conn_ids
                    .iter()
                    .map(|cid| {
                        connections
                            .iter()
                            .find(|c| &c.profile.id == cid)
                            .map_or_else(|| cid.clone(), |c| c.profile.name.clone())
                    })
                    .collect();
                let host_label = if label_parts.is_empty() {
                    "多主机对话".to_owned()
                } else {
                    label_parts.join("、")
                };
                items.extend(parse_electron_threads(&raw, &scope_id, &host_label, &conn_ids));
            }
        }

        if let Ok(Some(raw)) = db.get_ai_session_store("global") {
            items.extend(parse_electron_threads(&raw, "global", "通用对话", &[]));
        }

        items.sort_by(|a, b| {
            b.pinned
                .cmp(&a.pinned)
                .then_with(|| b.updated_at.cmp(&a.updated_at))
        });
        items
    }

    pub fn load_ai_thread_messages(
        &self,
        scope_id: &str,
        thread_id: &str,
    ) -> Vec<(AiRole, String, String)> {
        let Ok(db) = self.db.lock() else {
            return Vec::new();
        };
        // Electron v2 stores full message bodies in `documents` under `ai-msg-v2:{scope}:{thread}`.
        let coll = ai_msg_v2_collection(scope_id, thread_id);
        if let Ok(docs) = db.get_collection::<Value>(&coll)
            && !docs.is_empty()
        {
            return parse_message_values(&docs);
        }
        // Fallback for Electron v1 inline messages and legacy GPUI flat arrays.
        let Some(raw) = db.get_ai_session_store(scope_id).ok().flatten() else {
            return Vec::new();
        };
        parse_electron_messages(&raw, thread_id)
    }

    #[allow(clippy::too_many_lines)]
    pub fn save_ai_thread_messages(
        &self,
        scope_id: &str,
        thread_id: &str,
        title: &str,
        items: &[(AiRole, String, String)],
    ) {
        let Ok(db) = self.db.lock() else {
            return;
        };
        let now = epoch_ms_now();
        let coll = ai_msg_v2_collection(scope_id, thread_id);
        let old_docs: Vec<Value> = db.get_collection::<Value>(&coll).unwrap_or_default();

        let mut store = db
            .get_ai_session_store(scope_id)
            .ok()
            .flatten()
            .filter(Value::is_object)
            .unwrap_or_else(|| {
                json!({
                    "version": 1,
                    "activeThreadId": thread_id,
                    "threads": []
                })
            });
        let Some(obj) = store.as_object_mut() else {
            return;
        };
        obj.entry("version").or_insert_with(|| json!(1));
        obj.insert("activeThreadId".to_owned(), Value::String(thread_id.to_owned()));
        let threads_val = obj.entry("threads").or_insert_with(|| json!([]));
        let Some(threads) = threads_val.as_array_mut() else {
            return;
        };

        let pos = threads
            .iter()
            .position(|t| t.get("id").and_then(Value::as_str) == Some(thread_id));
        let thread_idx = if let Some(idx) = pos {
            idx
        } else {
            threads.push(json!({
                "id": thread_id,
                "title": title,
                "createdAt": now,
                "updatedAt": now,
                "messages": [],
                "contextFiles": []
            }));
            threads.len() - 1
        };

        if let Some(t_obj) = threads[thread_idx].as_object_mut() {
            let old_stubs: Vec<Value> = t_obj
                .get("messages")
                .and_then(Value::as_array)
                .cloned()
                .unwrap_or_default();
            let mut new_stubs = Vec::with_capacity(items.len());
            for (i, (role, content, reasoning)) in items.iter().enumerate() {
                let role_str = if *role == AiRole::User {
                    "user"
                } else {
                    "assistant"
                };
                let old_doc = old_docs.get(i).or_else(|| old_stubs.get(i));
                let matches_old = old_doc
                    .is_some_and(|old| {
                        old.get("role").and_then(Value::as_str) == Some(role_str)
                            && old.get("content").and_then(Value::as_str) == Some(content.as_str())
                    });
                let (msg_id, created_at, full_doc) = if let Some(old) = old_doc
                    && matches_old
                {
                    let mut preserved = old.clone();
                    let mid = preserved
                        .get("id")
                        .and_then(Value::as_str)
                        .filter(|s| !s.is_empty())
                        .map_or_else(|| format!("{now}-{i}"), str::to_owned);
                    let cat = preserved
                        .get("createdAt")
                        .and_then(Value::as_i64)
                        .unwrap_or(now);
                    if let Some(m_obj) = preserved.as_object_mut()
                        && !reasoning.is_empty()
                        && m_obj
                            .get("reasoningContent")
                            .and_then(Value::as_str)
                            .unwrap_or("")
                            .is_empty()
                    {
                        m_obj.insert("reasoningContent".to_owned(), Value::String(reasoning.clone()));
                    }
                    (mid, cat, preserved)
                } else {
                    let mid = old_doc
                        .and_then(|o| o.get("id").and_then(Value::as_str))
                        .filter(|s| !s.is_empty())
                        .map_or_else(|| format!("{now}-{i}"), str::to_owned);
                    let cat = old_doc
                        .and_then(|o| o.get("createdAt").and_then(Value::as_i64))
                        .unwrap_or(now);
                    let mut msg = json!({
                        "id": mid,
                        "role": role_str,
                        "content": content,
                        "error": false,
                        "status": "completed",
                        "createdAt": cat
                    });
                    if !reasoning.is_empty()
                        && let Some(m_obj) = msg.as_object_mut()
                    {
                        m_obj.insert("reasoningContent".to_owned(), Value::String(reasoning.clone()));
                    }
                    (mid, cat, msg)
                };
                let sort_order = i64::try_from(i).unwrap_or(i64::MAX);
                let _ = db.set_document(&coll, &msg_id, &full_doc, sort_order);
                new_stubs.push(json!({
                    "id": msg_id,
                    "createdAt": created_at,
                    "role": role_str
                }));
            }
            for old in old_docs.iter().skip(items.len()) {
                if let Some(old_id) = old.get("id").and_then(Value::as_str) {
                    let _ = db.delete_document(&coll, old_id);
                }
            }
            t_obj.insert("messages".to_owned(), Value::Array(new_stubs));
            t_obj.insert("updatedAt".to_owned(), json!(now));
            let existing_title = t_obj
                .get("title")
                .and_then(Value::as_str)
                .unwrap_or("")
                .trim();
            if existing_title.is_empty() && !title.trim().is_empty() {
                t_obj.insert("title".to_owned(), Value::String(title.trim().to_owned()));
            }
        }
        let _ = db.save_ai_session_store(scope_id, &store);
    }

    pub fn update_ai_thread_meta(
        &self,
        scope_id: &str,
        thread_id: &str,
        pinned: Option<bool>,
        archived: Option<bool>,
    ) {
        let Ok(db) = self.db.lock() else {
            return;
        };
        let Ok(Some(mut store)) = db.get_ai_session_store(scope_id) else {
            return;
        };
        let Some(threads) = store.get_mut("threads").and_then(Value::as_array_mut) else {
            return;
        };
        if let Some(t_obj) = threads
            .iter_mut()
            .find(|t| t.get("id").and_then(Value::as_str) == Some(thread_id))
            .and_then(Value::as_object_mut)
        {
            if let Some(p) = pinned {
                t_obj.insert("pinned".to_owned(), Value::Bool(p));
            }
            if let Some(a) = archived {
                t_obj.insert("archived".to_owned(), Value::Bool(a));
            }
            t_obj.insert("updatedAt".to_owned(), json!(epoch_ms_now()));
            let _ = db.save_ai_session_store(scope_id, &store);
        }
    }

    pub fn delete_ai_thread_in_scope(&self, scope_id: &str, thread_id: &str) {
        let Ok(db) = self.db.lock() else {
            return;
        };
        let Ok(Some(mut store)) = db.get_ai_session_store(scope_id) else {
            return;
        };
        if let Some(obj) = store.as_object_mut() {
            let next_active = obj
                .get_mut("threads")
                .and_then(Value::as_array_mut)
                .map(|threads| {
                    threads.retain(|t| t.get("id").and_then(Value::as_str) != Some(thread_id));
                    threads
                        .first()
                        .and_then(|t| t.get("id").and_then(Value::as_str))
                        .unwrap_or("")
                        .to_owned()
                });
            if let Some(next_id) = next_active {
                if obj.get("activeThreadId").and_then(Value::as_str) == Some(thread_id) {
                    obj.insert("activeThreadId".to_owned(), Value::String(next_id));
                }
                let _ = db.save_ai_session_store(scope_id, &store);
            }
        }
    }

    pub fn ensure_ai_scope_for_hosts(&self, host_ids: &[String], connections: &[Connection]) -> String {
        match host_ids {
            [] => "global".to_owned(),
            [single] => connections
                .iter()
                .find(|c| &c.profile.id == single)
                .and_then(|c| ai_history_id_for_host(&c.profile.host, c.profile.port))
                .unwrap_or_else(|| "global".to_owned()),
            many => {
                let mut sorted_target = many.to_vec();
                sorted_target.sort();
                sorted_target.dedup();
                let Ok(db) = self.db.lock() else {
                    return "global".to_owned();
                };
                let mut scopes: Vec<Value> = db
                    .get_singleton::<Value>("ai-workspace-scopes-v1")
                    .ok()
                    .flatten()
                    .and_then(|v| v.as_array().cloned())
                    .unwrap_or_default();
                for scope in &scopes {
                    let mut ids: Vec<String> = scope
                        .get("connectionIds")
                        .and_then(Value::as_array)
                        .map(|arr| {
                            arr.iter()
                                .filter_map(|v| v.as_str().map(str::to_owned))
                                .collect()
                        })
                        .unwrap_or_default();
                    ids.sort();
                    ids.dedup();
                    if ids == sorted_target
                        && let Some(ws_id) = scope.get("id").and_then(Value::as_str)
                    {
                        return workspace_history_id(ws_id);
                    }
                }
                let ws_id = format!("workspace:{}", Uuid::new_v4());
                scopes.push(json!({
                    "id": ws_id,
                    "connectionIds": many,
                    "createdAt": epoch_ms_now()
                }));
                let _ = db.set_singleton("ai-workspace-scopes-v1", &Value::Array(scopes));
                workspace_history_id(&ws_id)
            }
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

    // --- DB Saved Queries & History persistence ---

    pub fn load_db_saved_queries(&self) -> Vec<Value> {
        self.db
            .lock()
            .ok()
            .and_then(|db| db.get_singleton::<Value>("db-saved-queries").ok().flatten())
            .and_then(|v| v.as_array().cloned())
            .unwrap_or_default()
    }

    pub fn save_db_saved_queries(&self, items: &[Value]) {
        if let Ok(db) = self.db.lock() {
            let _ = db.set_singleton("db-saved-queries", &Value::Array(items.to_vec()));
        }
    }

    pub fn load_db_query_history(&self) -> Vec<Value> {
        self.db
            .lock()
            .ok()
            .and_then(|db| db.get_singleton::<Value>("db-query-history").ok().flatten())
            .and_then(|v| v.as_array().cloned())
            .unwrap_or_default()
    }

    pub fn save_db_query_history(&self, items: &[Value]) {
        let capped: Vec<Value> = items.iter().take(100).cloned().collect();
        if let Ok(db) = self.db.lock() {
            let _ = db.set_singleton("db-query-history", &Value::Array(capped));
        }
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalizes_ai_history_id_for_host() {
        assert_eq!(
            ai_history_id_for_host("  Example.COM. ", 22).as_deref(),
            Some("host-v1:22:example.com")
        );
        assert_eq!(
            ai_history_id_for_host("[::1]", 0).as_deref(),
            Some("host-v1:22:::1")
        );
        assert_eq!(ai_history_id_for_host("   ", 22), None);
    }

    #[test]
    fn parses_electron_threads_and_messages_with_reasoning_content() {
        let sample = json!({
            "version": 1,
            "activeThreadId": "t1",
            "threads": [
                {
                    "id": "empty",
                    "title": "skip",
                    "createdAt": 1000,
                    "updatedAt": 1000,
                    "messages": []
                },
                {
                    "id": "t1",
                    "title": "raw title",
                    "customTitle": "磁盘排查",
                    "createdAt": 1000,
                    "updatedAt": 2500,
                    "pinned": true,
                    "archived": false,
                    "messages": [
                        { "id": "m1", "role": "user", "content": "df -h" },
                        {
                            "id": "m2",
                            "role": "assistant",
                            "content": "根分区 70%",
                            "reasoningContent": "先看磁盘占用"
                        }
                    ]
                }
            ]
        });
        let threads = parse_electron_threads(&sample, "host-v1:22:10.0.0.1", "prod-1", &["c1".to_owned()]);
        assert_eq!(threads.len(), 1);
        assert_eq!(threads[0].title, "磁盘排查");
        assert!(threads[0].pinned);
        assert!(!threads[0].archived);
        assert_eq!(threads[0].message_count, 2);
        assert_eq!(threads[0].updated_at, 2500);

        let msgs = parse_electron_messages(&sample, "t1");
        assert_eq!(msgs.len(), 2);
        assert_eq!(msgs[0].0, AiRole::User);
        assert_eq!(msgs[1].0, AiRole::Assistant);
        assert_eq!(msgs[1].1, "根分区 70%");
        assert_eq!(msgs[1].2, "先看磁盘占用");
    }

    #[test]
    fn builds_v2_message_collection_and_parses_v2_docs() {
        assert_eq!(
            ai_msg_v2_collection("host-v1:22:10.0.0.1", "thread-1"),
            "ai-msg-v2:host-v1:22:10.0.0.1:thread-1"
        );
        let docs = vec![
            json!({ "id": "m1", "role": "user", "content": "ls -la" }),
            json!({
                "id": "m2",
                "role": "assistant",
                "content": "输出如下",
                "reasoningContent": "列出目录"
            }),
        ];
        let parsed = parse_message_values(&docs);
        assert_eq!(parsed.len(), 2);
        assert_eq!(parsed[0], (AiRole::User, "ls -la".to_owned(), String::new()));
        assert_eq!(
            parsed[1],
            (AiRole::Assistant, "输出如下".to_owned(), "列出目录".to_owned())
        );
    }
}
