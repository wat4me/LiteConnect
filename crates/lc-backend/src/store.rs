use super::{
    AiChatSegment, AiKnowledgeDoc, AiKnowledgeMode, AiProviderGroup, AiProviderProfile,
    AiToolRunItem, AiToolRunStatus, AppPreferences, GpuiBackend, LoadedAiMessage,
};
use crate::AiThreadSummary;
use lc_ai::{AiProtocol, AiRole};
use lc_db::DbConnectionConfig;
use lc_protocol::{Connection, Group, KnownHostEntry, LcError, LcResult};
use lc_store::AppDatabase;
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

const KNOWLEDGE_DOCS_COLLECTION: &str = "ai-knowledge-documents-v2";
const KNOWLEDGE_MAX_DOCS: usize = 100;
const KNOWLEDGE_MAX_BYTES: usize = 200_000;

/// Minimal dependency-free SHA-256 hex digest (matching Node `crypto.createHash('sha256')`).
#[allow(clippy::many_single_char_names, clippy::similar_names)]
pub(crate) fn sha256_hex(data: &[u8]) -> String {
    const K: [u32; 64] = [
        0x428a_2f98,
        0x7137_4491,
        0xb5c0_fbcf,
        0xe9b5_dba5,
        0x3956_c25b,
        0x59f1_11f1,
        0x923f_82a4,
        0xab1c_5ed5,
        0xd807_aa98,
        0x1283_5b01,
        0x2431_85be,
        0x550c_7dc3,
        0x72be_5d74,
        0x80de_b1fe,
        0x9bdc_06a7,
        0xc19b_f174,
        0xe49b_69c1,
        0xefbe_4786,
        0x0fc1_9dc6,
        0x240c_a1cc,
        0x2de9_2c6f,
        0x4a74_84aa,
        0x5cb0_a9dc,
        0x76f9_88da,
        0x983e_5152,
        0xa831_c66d,
        0xb003_27c8,
        0xbf59_7fc7,
        0xc6e0_0bf3,
        0xd5a7_9147,
        0x06ca_6351,
        0x1429_2967,
        0x27b7_0a85,
        0x2e1b_2138,
        0x4d2c_6dfc,
        0x5338_0d13,
        0x650a_7354,
        0x766a_0abb,
        0x81c2_c92e,
        0x9272_2c85,
        0xa2bf_e8a1,
        0xa81a_664b,
        0xc24b_8b70,
        0xc76c_51a3,
        0xd192_e819,
        0xd699_0624,
        0xf40e_3585,
        0x106a_a070,
        0x19a4_c116,
        0x1e37_6c08,
        0x2748_774c,
        0x34b0_bcb5,
        0x391c_0cb3,
        0x4ed8_aa4a,
        0x5b9c_ca4f,
        0x682e_6ff3,
        0x748f_82ee,
        0x78a5_636f,
        0x84c8_7814,
        0x8cc7_0208,
        0x90be_fffa,
        0xa450_6ceb,
        0xbef9_a3f7,
        0xc671_78f2,
    ];
    let mut h: [u32; 8] = [
        0x6a09_e667,
        0xbb67_ae85,
        0x3c6e_f372,
        0xa54f_f53a,
        0x510e_527f,
        0x9b05_688c,
        0x1f83_d9ab,
        0x5be0_cd19,
    ];
    let bit_len = (data.len() as u64).wrapping_mul(8);
    let mut msg = data.to_vec();
    msg.push(0x80);
    while (msg.len() % 64) != 56 {
        msg.push(0);
    }
    msg.extend_from_slice(&bit_len.to_be_bytes());

    for chunk in msg.as_chunks::<64>().0 {
        let mut w = [0u32; 64];
        for (i, word) in w.iter_mut().take(16).enumerate() {
            let j = i * 4;
            *word = u32::from_be_bytes([chunk[j], chunk[j + 1], chunk[j + 2], chunk[j + 3]]);
        }
        for i in 16..64 {
            let s0 = w[i - 15].rotate_right(7) ^ w[i - 15].rotate_right(18) ^ (w[i - 15] >> 3);
            let s1 = w[i - 2].rotate_right(17) ^ w[i - 2].rotate_right(19) ^ (w[i - 2] >> 10);
            w[i] = w[i - 16]
                .wrapping_add(s0)
                .wrapping_add(w[i - 7])
                .wrapping_add(s1);
        }
        let [mut a, mut b, mut c, mut d, mut e, mut f, mut g, mut hh] = h;
        for i in 0..64 {
            let s1 = e.rotate_right(6) ^ e.rotate_right(11) ^ e.rotate_right(25);
            let ch = (e & f) ^ ((!e) & g);
            let temp1 = hh
                .wrapping_add(s1)
                .wrapping_add(ch)
                .wrapping_add(K[i])
                .wrapping_add(w[i]);
            let s0 = a.rotate_right(2) ^ a.rotate_right(13) ^ a.rotate_right(22);
            let maj = (a & b) ^ (a & c) ^ (b & c);
            let temp2 = s0.wrapping_add(maj);

            hh = g;
            g = f;
            f = e;
            e = d.wrapping_add(temp1);
            d = c;
            c = b;
            b = a;
            a = temp1.wrapping_add(temp2);
        }
        h[0] = h[0].wrapping_add(a);
        h[1] = h[1].wrapping_add(b);
        h[2] = h[2].wrapping_add(c);
        h[3] = h[3].wrapping_add(d);
        h[4] = h[4].wrapping_add(e);
        h[5] = h[5].wrapping_add(f);
        h[6] = h[6].wrapping_add(g);
        h[7] = h[7].wrapping_add(hh);
    }

    let mut out = String::with_capacity(64);
    for word in h {
        use std::fmt::Write as _;
        let _ = write!(out, "{word:08x}");
    }
    out
}

/// Exact match for Electron's `knowledgeStorageKey` (`electron/ai/knowledge/knowledgeIdentity.ts`).
pub fn knowledge_storage_key(connection_id: &str, host: &str, port: u16, username: &str) -> String {
    let identity = json!([host.trim().to_ascii_lowercase(), port, username]).to_string();
    format!(
        "ai-knowledge:{connection_id}:{}",
        sha256_hex(identity.as_bytes())
    )
}

fn knowledge_record_id(scope: &str, doc_id: &str) -> String {
    json!([scope, doc_id]).to_string()
}

fn parse_knowledge_history(v: &Value) -> Vec<crate::AiKnowledgeHistoryEntry> {
    v.get("historyRevisions")
        .and_then(Value::as_array)
        .map(|arr| {
            arr.iter()
                .filter_map(|item| {
                    let revision = item.get("revision").and_then(Value::as_u64)?;
                    let content = item
                        .get("content")
                        .and_then(Value::as_str)
                        .unwrap_or("")
                        .to_owned();
                    let updated_at = item.get("updatedAt").and_then(Value::as_i64).unwrap_or(0);
                    Some(crate::AiKnowledgeHistoryEntry {
                        revision,
                        content,
                        updated_at,
                    })
                })
                .collect()
        })
        .unwrap_or_default()
}

fn parse_knowledge_doc_value(v: &Value) -> Option<AiKnowledgeDoc> {
    let id = v.get("id").and_then(Value::as_str)?.to_owned();
    let title = v
        .get("title")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_owned();
    let content = v
        .get("content")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_owned();
    let revision = v.get("revision").and_then(Value::as_u64).unwrap_or(1);
    let updated_at = v.get("updatedAt").and_then(Value::as_i64).unwrap_or(0);
    let always_include = v
        .get("alwaysInclude")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let history = parse_knowledge_history(v);
    Some(AiKnowledgeDoc {
        id,
        title,
        content,
        revision,
        updated_at,
        always_include,
        history,
    })
}

fn read_knowledge_mode_from_obj(obj: &Value) -> AiKnowledgeMode {
    if let Some(m) = obj.get("mode").and_then(Value::as_str) {
        return AiKnowledgeMode::from_str_lossy(m);
    }
    if obj.get("enabled").and_then(Value::as_bool).unwrap_or(false) {
        AiKnowledgeMode::Read
    } else {
        AiKnowledgeMode::Off
    }
}

pub(crate) fn load_knowledge_state_in_db(
    db: &AppDatabase,
    scope: &str,
) -> (AiKnowledgeMode, Vec<AiKnowledgeDoc>) {
    let index_key = format!("index:{scope}");
    let index_val: Option<Value> = db.get_singleton(&index_key).ok().flatten();
    let marker_val: Option<Value> = db.get_singleton(scope).ok().flatten();

    let mode = index_val
        .as_ref()
        .or(marker_val.as_ref())
        .map_or(AiKnowledgeMode::Off, read_knowledge_mode_from_obj);

    let mut doc_ids: Vec<String> = Vec::new();
    if let Some(arr) = index_val
        .as_ref()
        .and_then(|v| v.get("documents"))
        .and_then(Value::as_array)
    {
        for item in arr {
            if let Some(id) = item.get("id").and_then(Value::as_str) {
                doc_ids.push(id.to_owned());
            }
        }
    } else if let Some(arr) = marker_val
        .as_ref()
        .and_then(|v| v.get("documentIds"))
        .and_then(Value::as_array)
    {
        for item in arr {
            if let Some(id) = item.as_str() {
                doc_ids.push(id.to_owned());
            }
        }
    }

    let mut docs = Vec::with_capacity(doc_ids.len());
    for doc_id in doc_ids {
        let rec_id = knowledge_record_id(scope, &doc_id);
        if let Ok(Some(val)) = db.get_document::<Value>(KNOWLEDGE_DOCS_COLLECTION, &rec_id)
            && let Some(doc) = parse_knowledge_doc_value(&val)
        {
            docs.push(doc);
        }
    }
    if docs.is_empty()
        && let Some(arr) = marker_val
            .as_ref()
            .and_then(|v| v.get("documents"))
            .and_then(Value::as_array)
    {
        for item in arr {
            if let Some(doc) = parse_knowledge_doc_value(item) {
                docs.push(doc);
            }
        }
    }
    (mode, docs)
}

fn persist_knowledge_meta_in_db(
    db: &AppDatabase,
    scope: &str,
    mode: AiKnowledgeMode,
    docs: &[AiKnowledgeDoc],
) {
    let enabled = mode != AiKnowledgeMode::Off;
    let doc_ids: Vec<Value> = docs.iter().map(|d| Value::String(d.id.clone())).collect();
    let marker = json!({
        "storageVersion": 2,
        "enabled": enabled,
        "mode": mode.as_str(),
        "documentIds": doc_ids,
    });
    let infos: Vec<Value> = docs
        .iter()
        .map(|d| {
            json!({
                "id": d.id,
                "title": d.title,
                "revision": d.revision,
                "updatedAt": d.updated_at,
                "chars": d.content.chars().count(),
                "alwaysInclude": d.always_include,
            })
        })
        .collect();
    let included: Vec<Value> = docs
        .iter()
        .filter(|d| d.id != "memory" && d.always_include)
        .map(|d| {
            let preview: String = d.content.chars().take(4000).collect();
            json!({
                "id": d.id,
                "title": d.title,
                "content": preview,
                "totalChars": d.content.chars().count(),
            })
        })
        .collect();
    let mem_doc = docs.iter().find(|d| d.id == "memory");
    let summary = mem_doc
        .map(|d| d.content.chars().take(4000).collect::<String>())
        .unwrap_or_default();
    let summary_len = mem_doc.map_or(0, |d| d.content.chars().count());
    let index = json!({
        "storageVersion": 2,
        "enabled": enabled,
        "mode": mode.as_str(),
        "documents": infos,
        "includedDocuments": included,
        "summary": summary,
        "summaryLength": summary_len,
    });
    let _ = db.set_singleton(scope, &marker);
    let _ = db.set_singleton(&format!("index:{scope}"), &index);
}

pub(crate) fn set_knowledge_mode_in_db(db: &AppDatabase, scope: &str, mode: AiKnowledgeMode) {
    let (_, docs) = load_knowledge_state_in_db(db, scope);
    persist_knowledge_meta_in_db(db, scope, mode, &docs);
}

pub(crate) fn save_knowledge_doc_in_db(
    db: &AppDatabase,
    scope: &str,
    doc_id: Option<&str>,
    title: &str,
    content: &str,
    always_include: bool,
) -> Result<AiKnowledgeDoc, String> {
    let clean_title = title.trim();
    if clean_title.is_empty() {
        return Err("KNOWLEDGE_INVALID_INPUT: title is required".to_owned());
    }
    if content.len() > KNOWLEDGE_MAX_BYTES {
        return Err(format!(
            "KNOWLEDGE_LIMIT: content exceeds {KNOWLEDGE_MAX_BYTES} bytes"
        ));
    }
    let (mode, mut docs) = load_knowledge_state_in_db(db, scope);
    let now = epoch_ms_now();
    let target_id = doc_id
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map_or_else(|| Uuid::new_v4().to_string(), str::to_owned);

    let (rev, pos) = if let Some(idx) = docs.iter().position(|d| d.id == target_id) {
        (docs[idx].revision + 1, Some(idx))
    } else {
        if docs.len() >= KNOWLEDGE_MAX_DOCS {
            return Err(format!(
                "KNOWLEDGE_LIMIT: maximum {KNOWLEDGE_MAX_DOCS} documents per host"
            ));
        }
        (1, None)
    };

    let rec_id = knowledge_record_id(scope, &target_id);
    let existing_val = db
        .get_document::<Value>(KNOWLEDGE_DOCS_COLLECTION, &rec_id)
        .ok()
        .flatten();
    let mut history = existing_val
        .as_ref()
        .map(parse_knowledge_history)
        .unwrap_or_default();
    if let Some(prev) = existing_val.as_ref() {
        let prev_content = prev
            .get("content")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_owned();
        if prev_content != content {
            let prev_rev = prev.get("revision").and_then(Value::as_u64).unwrap_or(1);
            let prev_ts = prev.get("updatedAt").and_then(Value::as_i64).unwrap_or(0);
            history.push(crate::AiKnowledgeHistoryEntry {
                revision: prev_rev,
                content: prev_content,
                updated_at: prev_ts,
            });
            if history.len() > 10 {
                let drop_n = history.len() - 10;
                history.drain(0..drop_n);
            }
        }
    }
    let history_revs: Vec<Value> = history
        .iter()
        .map(|h| {
            json!({
                "revision": h.revision,
                "content": h.content,
                "updatedAt": h.updated_at,
            })
        })
        .collect();

    let doc = AiKnowledgeDoc {
        id: target_id.clone(),
        title: clean_title.to_owned(),
        content: content.to_owned(),
        revision: rev,
        updated_at: now,
        always_include,
        history,
    };

    let stored = json!({
        "id": doc.id,
        "title": doc.title,
        "content": doc.content,
        "revision": doc.revision,
        "updatedAt": doc.updated_at,
        "alwaysInclude": doc.always_include,
        "historyRevisions": history_revs,
    });
    let sort_order = i64::try_from(pos.unwrap_or(docs.len())).unwrap_or(0);
    db.set_document(KNOWLEDGE_DOCS_COLLECTION, &rec_id, &stored, sort_order)
        .map_err(|e| format!("KNOWLEDGE_UNAVAILABLE: {e}"))?;

    if let Some(idx) = pos {
        docs[idx] = doc.clone();
    } else {
        docs.push(doc.clone());
    }
    persist_knowledge_meta_in_db(db, scope, mode, &docs);
    Ok(doc)
}

pub(crate) fn delete_knowledge_doc_in_db(db: &AppDatabase, scope: &str, doc_id: &str) {
    let (mode, mut docs) = load_knowledge_state_in_db(db, scope);
    let rec_id = knowledge_record_id(scope, doc_id);
    let _ = db.delete_document(KNOWLEDGE_DOCS_COLLECTION, &rec_id);
    docs.retain(|d| d.id != doc_id);
    persist_knowledge_meta_in_db(db, scope, mode, &docs);
}

fn parse_tool_runs(item: &Value) -> Vec<AiToolRunItem> {
    let Some(arr) = item.get("toolRuns").and_then(Value::as_array) else {
        return Vec::new();
    };
    arr.iter()
        .filter_map(|r| {
            let name = r.get("name").and_then(Value::as_str)?.to_owned();
            let id = r
                .get("id")
                .and_then(Value::as_str)
                .unwrap_or(&name)
                .to_owned();
            let args = match r.get("args") {
                Some(Value::String(s)) => s.clone(),
                Some(v) => v.to_string(),
                None => String::new(),
            };
            let output = r
                .get("content")
                .or_else(|| r.get("output"))
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_owned();
            let is_error = r.get("isError").and_then(Value::as_bool).unwrap_or(false);
            let status = if is_error || r.get("status").and_then(Value::as_str) == Some("error") {
                AiToolRunStatus::Error
            } else {
                AiToolRunStatus::Done
            };
            let host_label = r
                .get("targetLabel")
                .or_else(|| r.get("hostLabel"))
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_owned();
            Some(AiToolRunItem {
                id,
                name,
                args,
                host_label,
                output,
                status,
                is_error,
            })
        })
        .collect()
}

fn slice_utf16(s: &str, start_u16: usize, len_u16: usize) -> String {
    if len_u16 == 0 {
        return String::new();
    }
    let end_u16 = start_u16.saturating_add(len_u16);
    let mut pos_u16 = 0usize;
    let mut start_byte = s.len();
    let mut end_byte = s.len();
    let mut started = false;

    for (byte_idx, ch) in s.char_indices() {
        if !started && pos_u16 >= start_u16 {
            start_byte = byte_idx;
            started = true;
        }
        let next_u16 = pos_u16.saturating_add(ch.len_utf16());
        if next_u16 > end_u16 {
            end_byte = byte_idx;
            break;
        }
        pos_u16 = next_u16;
        if pos_u16 == end_u16 {
            end_byte = byte_idx + ch.len_utf8();
            break;
        }
    }
    if !started || start_byte >= end_byte {
        return String::new();
    }
    s[start_byte..end_byte].to_owned()
}

fn parse_segments(item: &Value, content: &str, reasoning: &str) -> Vec<AiChatSegment> {
    let Some(arr) = item.get("segments").and_then(Value::as_array) else {
        return Vec::new();
    };
    let mut out = Vec::with_capacity(arr.len());
    let mut content_cursor = 0usize;
    let mut reasoning_cursor = 0usize;
    for seg in arr {
        let Some(kind) = seg.get("kind").and_then(Value::as_str) else {
            continue;
        };
        match kind {
            "reasoning" => {
                let text = if let Some(t) = seg.get("text").and_then(Value::as_str) {
                    t.to_owned()
                } else if let Some(len) = seg
                    .get("length")
                    .and_then(Value::as_u64)
                    .and_then(|n| usize::try_from(n).ok())
                {
                    let slice = slice_utf16(reasoning, reasoning_cursor, len);
                    reasoning_cursor = reasoning_cursor.saturating_add(len);
                    slice
                } else {
                    String::new()
                };
                if !text.is_empty() {
                    out.push(AiChatSegment::Reasoning(text));
                }
            }
            "content" => {
                let text = if let Some(t) = seg.get("text").and_then(Value::as_str) {
                    t.to_owned()
                } else if let Some(len) = seg
                    .get("length")
                    .and_then(Value::as_u64)
                    .and_then(|n| usize::try_from(n).ok())
                {
                    let slice = slice_utf16(content, content_cursor, len);
                    content_cursor = content_cursor.saturating_add(len);
                    slice
                } else {
                    String::new()
                };
                if !text.is_empty() {
                    out.push(AiChatSegment::Content(text));
                }
            }
            "tool" => {
                if let Some(run_id) = seg
                    .get("runId")
                    .and_then(Value::as_str)
                    .filter(|s| !s.is_empty())
                {
                    out.push(AiChatSegment::Tool(run_id.to_owned()));
                }
            }
            _ => {}
        }
    }
    out
}

fn serialize_tool_runs(runs: &[AiToolRunItem]) -> Value {
    let items: Vec<Value> = runs
        .iter()
        .map(|r| {
            let status = match r.status {
                AiToolRunStatus::Running => "running",
                AiToolRunStatus::Done => "done",
                AiToolRunStatus::Error => "error",
            };
            let mut obj = json!({
                "id": r.id,
                "name": r.name,
                "args": r.args,
                "content": r.output,
                "status": status,
                "isError": r.is_error,
            });
            if !r.host_label.is_empty()
                && let Some(m) = obj.as_object_mut()
            {
                m.insert(
                    "targetLabel".to_owned(),
                    Value::String(r.host_label.clone()),
                );
            }
            obj
        })
        .collect();
    Value::Array(items)
}

fn serialize_segments(segments: &[AiChatSegment]) -> Value {
    let items: Vec<Value> = segments
        .iter()
        .map(|seg| match seg {
            AiChatSegment::Reasoning(text) => json!({ "kind": "reasoning", "text": text }),
            AiChatSegment::Content(text) => json!({ "kind": "content", "text": text }),
            AiChatSegment::Tool(run_id) => json!({ "kind": "tool", "runId": run_id }),
        })
        .collect();
    Value::Array(items)
}

fn parse_message_values(arr: &[Value]) -> Vec<LoadedAiMessage> {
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
            let tool_runs = parse_tool_runs(item);
            let segments = parse_segments(item, &content, &reasoning);
            let usage = parse_usage(item);
            Some(LoadedAiMessage {
                role,
                content,
                reasoning,
                tool_runs,
                segments,
                usage,
            })
        })
        .collect()
}

fn parse_usage(item: &Value) -> Option<lc_ai::AiUsage> {
    let u = item.get("usage")?.as_object()?;
    let input_tokens = u
        .get("promptTokens")
        .or_else(|| u.get("inputTokens"))
        .and_then(Value::as_u64);
    let output_tokens = u
        .get("completionTokens")
        .or_else(|| u.get("outputTokens"))
        .and_then(Value::as_u64);
    let total_tokens = u.get("totalTokens").and_then(Value::as_u64).or_else(|| {
        match (input_tokens, output_tokens) {
            (Some(i), Some(o)) => Some(i.saturating_add(o)),
            _ => None,
        }
    });
    if input_tokens.is_none() && output_tokens.is_none() && total_tokens.is_none() {
        return None;
    }
    Some(lc_ai::AiUsage {
        input_tokens,
        output_tokens,
        total_tokens,
    })
}

fn serialize_usage(usage: &lc_ai::AiUsage) -> Value {
    let mut map = serde_json::Map::new();
    if let Some(i) = usage.input_tokens {
        map.insert("promptTokens".to_owned(), json!(i));
    }
    if let Some(o) = usage.output_tokens {
        map.insert("completionTokens".to_owned(), json!(o));
    }
    if let Some(t) = usage.total_tokens {
        map.insert("totalTokens".to_owned(), json!(t));
    }
    Value::Object(map)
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
        let Some(id) = thread
            .get("id")
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
        else {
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
        let pinned = thread
            .get("pinned")
            .and_then(Value::as_bool)
            .unwrap_or(false);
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

fn parse_electron_messages(raw: &Value, thread_id: &str) -> Vec<LoadedAiMessage> {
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

    pub fn duplicate_connection(&self, source_id: &str) -> LcResult<Connection> {
        let db = self
            .db
            .lock()
            .map_err(|_| LcError::Internal("db lock poisoned".to_owned()))?;
        let mut copy: Connection = db
            .get_document(lc_store::Collections::SSH_CONNECTIONS, source_id)?
            .ok_or_else(|| LcError::NotFound(format!("connection {source_id} not found")))?;
        let now = epoch_ms_now();
        copy.profile.id = Uuid::new_v4().to_string();
        copy.profile.name = format!("{} (副本)", copy.profile.name);
        copy.created_at = now;
        copy.updated_at = now;
        copy.use_count = Some(0);
        copy.last_connected_at = None;
        db.save_connection(&copy)?;
        Ok(copy.redacted_for_list())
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
        if let Some(ff) = v
            .get("terminalFontFamily")
            .and_then(Value::as_str)
            .and_then(lc_protocol::appearance::normalize_font_family)
        {
            prefs.terminal_font_family = ff;
        }
        if let Some(uf) = v
            .get("uiFontFamily")
            .and_then(Value::as_str)
            .and_then(lc_protocol::appearance::normalize_font_family)
        {
            prefs.ui_font_family = uf;
        }
        if let Some(scale) = v.get("uiScale").and_then(Value::as_f64) {
            #[allow(clippy::cast_possible_truncation)]
            let s = lc_protocol::appearance::clamp_ui_scale(scale as f32);
            prefs.ui_scale = s;
        }
        if let Some(spacing @ (140 | 160 | 180)) = v.get("gpuiLineSpacing").and_then(Value::as_u64)
        {
            prefs.line_spacing = u16::try_from(spacing).unwrap_or(160);
        }
        prefs.compact_connections = v
            .get("gpuiCompactConnections")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        if let Some(ka) = v.get("keepaliveInterval").and_then(Value::as_u64) {
            prefs.keepalive_secs = u32::try_from(ka).unwrap_or(30);
        }
        if let Some(dl) = v.get("downloadPath").and_then(Value::as_str) {
            dl.clone_into(&mut prefs.download_dir);
        }
        if let Some(layout) = v.get("gpuiWorkspaceLayout") {
            prefs.workspace_layout =
                lc_protocol::workspace_layout::WorkspaceDockLayout::from_json(layout);
        }
        if let Some(b) = v.get("titlebarResourcesVisible").and_then(Value::as_bool) {
            prefs.titlebar_resources_visible = b;
        }
        if let Some(b) = v.get("titlebarShortcutsVisible").and_then(Value::as_bool) {
            prefs.titlebar_shortcuts_visible = b;
        }
        if let Some(n) = v.get("dbPageSize").and_then(Value::as_u64) {
            prefs.db_page_size = u32::try_from(n).unwrap_or(100).clamp(10, 1000);
        }
        if let Some(n) = v.get("dbDefaultMaxRows").and_then(Value::as_u64) {
            prefs.db_max_rows = u32::try_from(n).unwrap_or(1000).clamp(100, 50_000);
        }
        if let Some(n) = v
            .get("dbDefaultQueryTimeoutSec")
            .or_else(|| v.get("dbDefaultTimeoutSec"))
            .and_then(Value::as_u64)
        {
            prefs.db_timeout_secs = u32::try_from(n).unwrap_or(30).clamp(5, 300);
        }
        if let Some(b) = v.get("dbConfirmDangerousSql").and_then(Value::as_bool) {
            prefs.db_confirm_dangerous_sql = b;
        }
        if let Some(s) = v
            .get("downloadConflictStrategy")
            .or_else(|| v.get("sftpConflictStrategy"))
            .and_then(Value::as_str)
        {
            s.clone_into(&mut prefs.sftp_conflict_strategy);
        }
        if let Some(n) = v
            .get("dirTransferConcurrency")
            .or_else(|| v.get("sftpDirConcurrency"))
            .and_then(Value::as_u64)
        {
            prefs.sftp_concurrency = u8::try_from(n).unwrap_or(3).clamp(1, 8);
        }
        if let Some(b) = v
            .get("autoReconnectEnabled")
            .or_else(|| v.get("autoReconnect"))
            .and_then(Value::as_bool)
        {
            prefs.auto_reconnect = b;
        }
        if let Some(b) = v.get("monitorEnabled").and_then(Value::as_bool) {
            prefs.monitor_enabled = b;
        }
        if let Some(b) = v
            .get("x11AutoStartEnabled")
            .or_else(|| v.get("x11AutoStart"))
            .and_then(Value::as_bool)
        {
            prefs.x11_auto_start = b;
        }
        if let Some(s) = v
            .get("x11ServerPath")
            .or_else(|| v.get("x11ExecutablePath"))
            .and_then(Value::as_str)
        {
            s.clone_into(&mut prefs.x11_executable_path);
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
                obj.insert(
                    "terminalFontFamily".to_owned(),
                    Value::String(prefs.terminal_font_family.clone()),
                );
                obj.insert(
                    "uiFontFamily".to_owned(),
                    Value::String(prefs.ui_font_family.clone()),
                );
                obj.insert(
                    "uiScale".to_owned(),
                    json!(f64::from(lc_protocol::appearance::clamp_ui_scale(
                        prefs.ui_scale
                    ))),
                );
                obj.insert("gpuiLineSpacing".to_owned(), json!(prefs.line_spacing));
                obj.insert(
                    "gpuiCompactConnections".to_owned(),
                    json!(prefs.compact_connections),
                );
                obj.insert("keepaliveInterval".to_owned(), json!(prefs.keepalive_secs));
                obj.insert(
                    "downloadPath".to_owned(),
                    Value::String(prefs.download_dir.clone()),
                );
                obj.insert(
                    "gpuiWorkspaceLayout".to_owned(),
                    prefs.workspace_layout.to_json(),
                );
                obj.insert(
                    "titlebarResourcesVisible".to_owned(),
                    json!(prefs.titlebar_resources_visible),
                );
                obj.insert(
                    "titlebarShortcutsVisible".to_owned(),
                    json!(prefs.titlebar_shortcuts_visible),
                );
                obj.insert("dbPageSize".to_owned(), json!(prefs.db_page_size));
                obj.insert("dbDefaultMaxRows".to_owned(), json!(prefs.db_max_rows));
                obj.insert(
                    "dbDefaultQueryTimeoutSec".to_owned(),
                    json!(prefs.db_timeout_secs),
                );
                obj.insert(
                    "dbDefaultTimeoutSec".to_owned(),
                    json!(prefs.db_timeout_secs),
                );
                obj.insert(
                    "dbConfirmDangerousSql".to_owned(),
                    json!(prefs.db_confirm_dangerous_sql),
                );
                obj.insert(
                    "downloadConflictStrategy".to_owned(),
                    Value::String(prefs.sftp_conflict_strategy.clone()),
                );
                obj.insert(
                    "sftpConflictStrategy".to_owned(),
                    Value::String(prefs.sftp_conflict_strategy.clone()),
                );
                obj.insert(
                    "dirTransferConcurrency".to_owned(),
                    json!(prefs.sftp_concurrency),
                );
                obj.insert(
                    "sftpDirConcurrency".to_owned(),
                    json!(prefs.sftp_concurrency),
                );
                obj.insert(
                    "autoReconnectEnabled".to_owned(),
                    json!(prefs.auto_reconnect),
                );
                obj.insert("autoReconnect".to_owned(), json!(prefs.auto_reconnect));
                obj.insert("monitorEnabled".to_owned(), json!(prefs.monitor_enabled));
                obj.insert(
                    "x11AutoStartEnabled".to_owned(),
                    json!(prefs.x11_auto_start),
                );
                obj.insert("x11AutoStart".to_owned(), json!(prefs.x11_auto_start));
                obj.insert(
                    "x11ServerPath".to_owned(),
                    Value::String(prefs.x11_executable_path.clone()),
                );
                obj.insert(
                    "x11ExecutablePath".to_owned(),
                    Value::String(prefs.x11_executable_path.clone()),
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
        let Some(models) = provider
            .and_then(|p| p.get("models"))
            .and_then(Value::as_array)
        else {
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

    pub fn load_ai_provider_groups(&self) -> Vec<AiProviderGroup> {
        let Some(val) = self.load_ai_settings_value() else {
            return Vec::new();
        };
        let active_id = val.get("activeProviderId").and_then(Value::as_str);
        let Some(arr) = val.get("providers").and_then(Value::as_array) else {
            return Vec::new();
        };
        let mut groups = Vec::with_capacity(arr.len());
        for (idx, p) in arr.iter().enumerate() {
            let id = p
                .get("id")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .unwrap_or("default")
                .to_owned();
            let protocol = match p.get("protocol").and_then(Value::as_str) {
                Some("openai-responses") => AiProtocol::OpenAiResponses,
                Some("anthropic") => AiProtocol::Anthropic,
                _ => AiProtocol::OpenAiChat,
            };
            let fallback_name = match protocol {
                AiProtocol::OpenAiChat => "OpenAI",
                AiProtocol::OpenAiResponses => "OpenAI Responses",
                AiProtocol::Anthropic => "Anthropic",
            };
            let name = p
                .get("name")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .unwrap_or(fallback_name)
                .to_owned();
            let mut models = Vec::new();
            if let Some(m_arr) = p.get("models").and_then(Value::as_array) {
                for m in m_arr {
                    let mid = m
                        .as_str()
                        .or_else(|| m.get("id").and_then(Value::as_str))
                        .map(str::trim)
                        .filter(|s| !s.is_empty());
                    if let Some(mid) = mid
                        && !models.iter().any(|existing: &String| existing == mid)
                    {
                        models.push(mid.to_owned());
                    }
                }
            }
            let is_active =
                active_id.is_some_and(|aid| aid == id) || (active_id.is_none() && idx == 0);
            groups.push(AiProviderGroup {
                id,
                name,
                models,
                is_active,
            });
        }
        groups
    }

    pub fn switch_ai_provider_model(
        &self,
        provider_id: &str,
        model: &str,
    ) -> LcResult<AiProviderProfile> {
        let model_id = model.trim();
        {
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
                .or_else(|| db.get_singleton::<Value>("ai-settings").ok().flatten())
                .unwrap_or_else(|| json!({ "providers": [] }));
            if let Some(obj) = ai.as_object_mut() {
                obj.insert(
                    "activeProviderId".to_owned(),
                    Value::String(provider_id.to_owned()),
                );
                obj.insert("activeModel".to_owned(), Value::String(model_id.to_owned()));
            }
            if let Some(s_obj) = settings.as_object_mut() {
                s_obj.insert("ai".to_owned(), ai);
            }
            db.set_singleton(lc_store::Singletons::SETTINGS, &settings)?;
        }
        Ok(self.load_ai_profile())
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
            .or_else(|| db.get_singleton::<Value>("ai-settings").ok().flatten())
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
            let sealed_key = lc_store::seal_secret(api_key_plain, self.secrets.as_ref())?;
            let (stored_key, is_enc) = (sealed_key.value, sealed_key.encrypted);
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
                                m.as_str().or_else(|| m.get("id").and_then(Value::as_str))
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
                    obj.insert(
                        "activeProviderId".to_owned(),
                        Value::String("default".to_owned()),
                    );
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
                items.extend(parse_electron_threads(
                    &raw,
                    &scope_id,
                    &host_label,
                    &conn_ids,
                ));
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

    pub fn load_ai_thread_messages(&self, scope_id: &str, thread_id: &str) -> Vec<LoadedAiMessage> {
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
        items: &[LoadedAiMessage],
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
        obj.insert("storageVersion".to_owned(), json!(2));
        obj.insert(
            "activeThreadId".to_owned(),
            Value::String(thread_id.to_owned()),
        );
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
            for (i, item) in items.iter().enumerate() {
                let role_str = if item.role == AiRole::User {
                    "user"
                } else {
                    "assistant"
                };
                let old_doc = old_docs.get(i).or_else(|| old_stubs.get(i));
                let matches_old = old_doc.is_some_and(|old| {
                    old.get("role").and_then(Value::as_str) == Some(role_str)
                        && old.get("content").and_then(Value::as_str) == Some(item.content.as_str())
                        && item.tool_runs.is_empty()
                        && item.segments.is_empty()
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
                    if let Some(m_obj) = preserved.as_object_mut() {
                        if !item.reasoning.is_empty()
                            && m_obj
                                .get("reasoningContent")
                                .and_then(Value::as_str)
                                .unwrap_or("")
                                .is_empty()
                        {
                            m_obj.insert(
                                "reasoningContent".to_owned(),
                                Value::String(item.reasoning.clone()),
                            );
                        }
                        if let Some(u) = &item.usage
                            && m_obj.get("usage").is_none()
                        {
                            m_obj.insert("usage".to_owned(), serialize_usage(u));
                        }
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
                        "content": item.content,
                        "error": false,
                        "status": "completed",
                        "createdAt": cat
                    });
                    if let Some(m_obj) = msg.as_object_mut() {
                        if !item.reasoning.is_empty() {
                            m_obj.insert(
                                "reasoningContent".to_owned(),
                                Value::String(item.reasoning.clone()),
                            );
                        }
                        if !item.tool_runs.is_empty() {
                            m_obj.insert(
                                "toolRuns".to_owned(),
                                serialize_tool_runs(&item.tool_runs),
                            );
                        }
                        if !item.segments.is_empty() {
                            m_obj.insert("segments".to_owned(), serialize_segments(&item.segments));
                        }
                        if let Some(u) = &item.usage {
                            m_obj.insert("usage".to_owned(), serialize_usage(u));
                        }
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
        let coll = ai_msg_v2_collection(scope_id, thread_id);
        if let Ok(old_docs) = db.get_collection::<Value>(&coll) {
            for doc in old_docs {
                if let Some(mid) = doc.get("id").and_then(Value::as_str) {
                    let _ = db.delete_document(&coll, mid);
                }
            }
        }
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

    pub fn load_host_knowledge(&self, scope: &str) -> (AiKnowledgeMode, Vec<AiKnowledgeDoc>) {
        let Ok(db) = self.db.lock() else {
            return (AiKnowledgeMode::Off, Vec::new());
        };
        load_knowledge_state_in_db(&db, scope)
    }

    pub fn set_host_knowledge_mode(&self, scope: &str, mode: AiKnowledgeMode) {
        if let Ok(db) = self.db.lock() {
            set_knowledge_mode_in_db(&db, scope, mode);
        }
    }

    pub fn save_host_knowledge_doc(
        &self,
        scope: &str,
        doc_id: Option<&str>,
        title: &str,
        content: &str,
        always_include: bool,
    ) -> Result<AiKnowledgeDoc, String> {
        let db = self
            .db
            .lock()
            .map_err(|_| "KNOWLEDGE_UNAVAILABLE: db lock poisoned".to_owned())?;
        save_knowledge_doc_in_db(&db, scope, doc_id, title, content, always_include)
    }

    pub fn delete_host_knowledge_doc(&self, scope: &str, doc_id: &str) {
        if let Ok(db) = self.db.lock() {
            delete_knowledge_doc_in_db(&db, scope, doc_id);
        }
    }

    pub fn ensure_ai_scope_for_hosts(
        &self,
        host_ids: &[String],
        connections: &[Connection],
    ) -> String {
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
        let incoming = serde_json::to_value(cfg)
            .map_err(|err| LcError::InvalidInput(format!("数据库配置无效: {err}")))?;
        let db = self
            .db
            .lock()
            .map_err(|_| LcError::Internal("db lock poisoned".to_owned()))?;
        let merged = if let Ok(Some(mut existing)) =
            db.get_document::<Value>(lc_store::Collections::DB_CONNECTIONS, &cfg.id)
        {
            if let (Some(dst), Some(src)) = (existing.as_object_mut(), incoming.as_object()) {
                for (k, v) in src {
                    dst.insert(k.clone(), v.clone());
                }
            }
            existing
        } else {
            incoming
        };
        let _ = db.save_db_connection_sealed(&merged, self.secrets.as_ref())?;
        Ok(())
    }

    pub fn duplicate_db_connection(&self, source_id: &str) -> LcResult<DbConnectionConfig> {
        let db = self
            .db
            .lock()
            .map_err(|_| LcError::Internal("db lock poisoned".to_owned()))?;
        let mut raw: Value = db
            .get_document(lc_store::Collections::DB_CONNECTIONS, source_id)?
            .ok_or_else(|| LcError::NotFound(format!("db connection {source_id} not found")))?;
        let new_id = Uuid::new_v4().to_string();
        let new_name = raw
            .get("name")
            .and_then(Value::as_str)
            .map_or_else(|| "数据库 (副本)".to_owned(), |n| format!("{n} (副本)"));
        let order = raw.get("order").and_then(Value::as_i64).unwrap_or(0);
        if let Some(obj) = raw.as_object_mut() {
            obj.insert("id".to_owned(), Value::String(new_id.clone()));
            obj.insert("name".to_owned(), Value::String(new_name));
            obj.insert("updatedAt".to_owned(), Value::from(epoch_ms_now()));
        }
        db.set_document(lc_store::Collections::DB_CONNECTIONS, &new_id, &raw, order)?;
        if let Some(obj) = raw.as_object_mut() {
            obj.insert("password".to_owned(), Value::String(String::new()));
            obj.insert("encrypted".to_owned(), Value::Bool(false));
        }
        serde_json::from_value(raw)
            .map_err(|err| LcError::Internal(format!("复制数据库配置解析失败: {err}")))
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
        let threads =
            parse_electron_threads(&sample, "host-v1:22:10.0.0.1", "prod-1", &["c1".to_owned()]);
        assert_eq!(threads.len(), 1);
        assert_eq!(threads[0].title, "磁盘排查");
        assert!(threads[0].pinned);
        assert!(!threads[0].archived);
        assert_eq!(threads[0].message_count, 2);
        assert_eq!(threads[0].updated_at, 2500);

        let msgs = parse_electron_messages(&sample, "t1");
        assert_eq!(msgs.len(), 2);
        assert_eq!(msgs[0].role, AiRole::User);
        assert_eq!(msgs[1].role, AiRole::Assistant);
        assert_eq!(msgs[1].content, "根分区 70%");
        assert_eq!(msgs[1].reasoning, "先看磁盘占用");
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
                "reasoningContent": "列出目录",
                "toolRuns": [{ "id": "tc1", "name": "exec", "args": "{\"command\":\"ls -la\"}", "content": "ok", "isError": false, "status": "done" }]
            }),
        ];
        let parsed = parse_message_values(&docs);
        assert_eq!(parsed.len(), 2);
        assert_eq!(parsed[0].role, AiRole::User);
        assert_eq!(parsed[0].content, "ls -la");
        assert_eq!(parsed[1].role, AiRole::Assistant);
        assert_eq!(parsed[1].content, "输出如下");
        assert_eq!(parsed[1].reasoning, "列出目录");
        assert_eq!(parsed[1].tool_runs.len(), 1);
        assert_eq!(parsed[1].tool_runs[0].name, "exec");
    }

    #[test]
    fn parses_interleaved_segments_with_text_utf16_length_and_tools() {
        let reasoning = "先查状态再确认结果";
        let content = "第一段🙂完成";
        let r1_len = "先查状态".encode_utf16().count();
        let r2_len = "再确认结果".encode_utf16().count();
        let c1_len = "第一段🙂".encode_utf16().count();
        let c2_len = "完成".encode_utf16().count();
        let docs = vec![json!({
            "id": "m1",
            "role": "assistant",
            "content": content,
            "reasoningContent": reasoning,
            "toolRuns": [
                { "id": "t1", "name": "exec", "args": "{}", "content": "ok", "status": "done" },
                { "id": "t2", "name": "read_file", "args": "{}", "content": "ok", "status": "done" }
            ],
            "segments": [
                { "kind": "reasoning", "length": r1_len },
                { "kind": "tool", "runId": "t1" },
                { "kind": "content", "length": c1_len },
                { "kind": "reasoning", "length": r2_len },
                { "kind": "tool", "runId": "t2" },
                { "kind": "content", "length": c2_len }
            ]
        })];
        let parsed = parse_message_values(&docs);
        assert_eq!(
            parsed[0].segments,
            vec![
                AiChatSegment::Reasoning("先查状态".to_owned()),
                AiChatSegment::Tool("t1".to_owned()),
                AiChatSegment::Content("第一段🙂".to_owned()),
                AiChatSegment::Reasoning("再确认结果".to_owned()),
                AiChatSegment::Tool("t2".to_owned()),
                AiChatSegment::Content("完成".to_owned()),
            ]
        );

        let inline_doc = vec![json!({
            "id": "m2",
            "role": "assistant",
            "content": "",
            "segments": [
                { "kind": "tool", "runId": "t1" },
                { "kind": "reasoning", "text": "inline think" },
                { "kind": "content", "text": "inline reply" }
            ]
        })];
        let parsed_inline = parse_message_values(&inline_doc);
        assert_eq!(
            parsed_inline[0].segments,
            vec![
                AiChatSegment::Tool("t1".to_owned()),
                AiChatSegment::Reasoning("inline think".to_owned()),
                AiChatSegment::Content("inline reply".to_owned()),
            ]
        );
    }

    #[test]
    fn computes_sha256_and_persists_knowledge_docs_v2() {
        assert_eq!(
            sha256_hex(b"abc"),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
        let scope = knowledge_storage_key("conn-1", "10.0.0.1", 22, "root");
        assert!(scope.starts_with("ai-knowledge:conn-1:"));
        assert_eq!(scope.len(), "ai-knowledge:conn-1:".len() + 64);

        let Ok(db) = AppDatabase::open_in_memory() else {
            return;
        };
        set_knowledge_mode_in_db(&db, &scope, AiKnowledgeMode::ReadWrite);
        let Ok(saved) = save_knowledge_doc_in_db(
            &db,
            &scope,
            None,
            "Nginx 部署",
            "# 配置路径\n/etc/nginx/nginx.conf",
            true,
        ) else {
            return;
        };
        assert_eq!(saved.revision, 1);
        let (mode, docs) = load_knowledge_state_in_db(&db, &scope);
        assert_eq!(mode, AiKnowledgeMode::ReadWrite);
        assert_eq!(docs.len(), 1);
        assert_eq!(docs[0].title, "Nginx 部署");
        assert!(docs[0].always_include);

        let Ok(updated) = save_knowledge_doc_in_db(
            &db,
            &scope,
            Some(&saved.id),
            "Nginx 部署 v2",
            "# 更新内容",
            false,
        ) else {
            return;
        };
        assert_eq!(updated.revision, 2);
        delete_knowledge_doc_in_db(&db, &scope, &saved.id);
        let (_, remaining) = load_knowledge_state_in_db(&db, &scope);
        assert!(remaining.is_empty());
    }

    #[test]
    fn parses_and_serializes_electron_knowledge_modes() {
        assert_eq!(
            AiKnowledgeMode::from_str_lossy("readonly"),
            AiKnowledgeMode::Read
        );
        assert_eq!(
            AiKnowledgeMode::from_str_lossy("read"),
            AiKnowledgeMode::Read
        );
        assert_eq!(
            AiKnowledgeMode::from_str_lossy("readwrite"),
            AiKnowledgeMode::ReadWrite
        );
        assert_eq!(
            AiKnowledgeMode::from_str_lossy("read-write"),
            AiKnowledgeMode::ReadWrite
        );
        assert_eq!(AiKnowledgeMode::from_str_lossy("off"), AiKnowledgeMode::Off);
        assert_eq!(AiKnowledgeMode::Read.as_str(), "readonly");
        assert_eq!(AiKnowledgeMode::ReadWrite.as_str(), "readwrite");
        assert_eq!(AiKnowledgeMode::Off.as_str(), "off");
    }
}
