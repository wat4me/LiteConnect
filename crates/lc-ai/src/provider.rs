use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::fmt;
use std::sync::{Arc, Mutex};
use tokio_util::sync::CancellationToken;

/// Wire protocol family matching `shared/types/ai.ts`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum AiProtocol {
    #[default]
    #[serde(rename = "openai")]
    OpenAiChat,
    #[serde(rename = "openai-responses")]
    OpenAiResponses,
    #[serde(rename = "anthropic")]
    Anthropic,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum AiRole {
    System,
    User,
    Assistant,
    Tool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AiToolDefinition {
    pub name: String,
    pub description: String,
    pub parameters: serde_json::Value,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AiToolCall {
    pub id: String,
    pub name: String,
    pub arguments: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AiMessage {
    pub role: AiRole,
    pub content: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tool_calls: Vec<AiToolCall>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tool_call_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reasoning_content: Option<String>,
}

impl AiMessage {
    pub fn user(content: impl Into<String>) -> Self {
        Self {
            role: AiRole::User,
            content: content.into(),
            tool_calls: Vec::new(),
            tool_call_id: None,
            reasoning_content: None,
        }
    }

    pub fn assistant(content: impl Into<String>) -> Self {
        Self {
            role: AiRole::Assistant,
            content: content.into(),
            tool_calls: Vec::new(),
            tool_call_id: None,
            reasoning_content: None,
        }
    }

    pub fn assistant_with_tools(content: impl Into<String>, tool_calls: Vec<AiToolCall>) -> Self {
        Self {
            role: AiRole::Assistant,
            content: content.into(),
            tool_calls,
            tool_call_id: None,
            reasoning_content: None,
        }
    }

    pub fn with_reasoning_content(mut self, reasoning_content: Option<String>) -> Self {
        self.reasoning_content = reasoning_content;
        self
    }

    pub fn tool(tool_call_id: impl Into<String>, content: impl Into<String>) -> Self {
        Self {
            role: AiRole::Tool,
            content: content.into(),
            tool_calls: Vec::new(),
            tool_call_id: Some(tool_call_id.into()),
            reasoning_content: None,
        }
    }
}

/// Request payload for streaming an AI chat completion.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AiStreamRequest {
    pub request_id: String,
    pub protocol: AiProtocol,
    pub base_url: String,
    pub api_key: String,
    pub model: String,
    pub messages: Vec<AiMessage>,
    #[serde(default)]
    pub system_prompt: Option<String>,
    #[serde(default)]
    pub max_output_tokens: Option<u32>,
    #[serde(default)]
    pub reasoning_effort: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tools: Vec<AiToolDefinition>,
}

impl fmt::Debug for AiStreamRequest {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("AiStreamRequest")
            .field("request_id", &self.request_id)
            .field("protocol", &self.protocol)
            .field("base_url", &self.base_url)
            .field("has_api_key", &(!self.api_key.is_empty()))
            .field("model", &self.model)
            .field("message_count", &self.messages.len())
            .field("has_system_prompt", &self.system_prompt.is_some())
            .field("max_output_tokens", &self.max_output_tokens)
            .field("reasoning_effort", &self.reasoning_effort)
            .field("tool_count", &self.tools.len())
            .finish()
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AiUsage {
    /// All prompt tokens, cached or not (Electron `promptTokens`).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub input_tokens: Option<u64>,
    /// Prompt tokens served from the provider's cache; a subset of `input_tokens`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cached_input_tokens: Option<u64>,
    /// Prompt tokens written to the cache (Anthropic); a subset of the uncached part.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cache_write_tokens: Option<u64>,
    /// Reasoning tokens, already included in `output_tokens`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reasoning_tokens: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub output_tokens: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub total_tokens: Option<u64>,
}

impl AiUsage {
    /// Prompt tokens not served from cache.
    pub fn uncached_input_tokens(&self) -> Option<u64> {
        let input = self.input_tokens?;
        Some(input.saturating_sub(self.cached_input_tokens.unwrap_or(0)))
    }

    /// Share of prompt tokens served from cache, `0.0..=1.0`.
    pub fn cache_hit_rate(&self) -> Option<f64> {
        let input = self.input_tokens.filter(|&n| n > 0)?;
        let cached = self.cached_input_tokens?;
        #[allow(clippy::cast_precision_loss)]
        Some((cached.min(input) as f64) / (input as f64))
    }
}

/// Incremental streaming events pushed to UI adapters (e.g. Tauri `ipc::Channel`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum AiStreamEvent {
    Delta {
        #[serde(rename = "requestId")]
        request_id: String,
        text: String,
    },
    Reasoning {
        #[serde(rename = "requestId")]
        request_id: String,
        text: String,
    },
    Usage {
        #[serde(rename = "requestId")]
        request_id: String,
        usage: AiUsage,
    },
    Done {
        #[serde(rename = "requestId")]
        request_id: String,
        #[serde(rename = "finishReason", skip_serializing_if = "Option::is_none")]
        finish_reason: Option<String>,
    },
    Error {
        #[serde(rename = "requestId")]
        request_id: String,
        message: String,
    },
}

/// Final accumulated summary returned when `stream_chat` completes.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AiChatSummary {
    pub request_id: String,
    pub content: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reasoning: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub usage: Option<AiUsage>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub finish_reason: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tool_calls: Vec<AiToolCall>,
}

/// Dependency-inverted sink for streaming AI events out of `lc-ai`.
pub trait AiEventSink: Send + Sync + fmt::Debug + 'static {
    fn send(&self, event: AiStreamEvent);
}

#[derive(Debug, Default, Clone, Copy)]
pub struct NoopAiSink;

impl AiEventSink for NoopAiSink {
    fn send(&self, _event: AiStreamEvent) {}
}

/// Tracks active AI stream cancellation tokens keyed by `request_id`.
#[derive(Debug, Default, Clone)]
pub struct AiStreamTracker {
    active: Arc<Mutex<HashMap<String, CancellationToken>>>,
}

impl AiStreamTracker {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn register(&self, request_id: impl Into<String>) -> (CancellationToken, AiStreamGuard) {
        let id = request_id.into();
        let token = CancellationToken::new();
        if let Ok(mut guard) = self.active.lock() {
            guard.insert(id.clone(), token.clone());
        }
        (
            token,
            AiStreamGuard {
                id,
                active: Arc::clone(&self.active),
            },
        )
    }

    pub fn abort(&self, request_id: &str) -> bool {
        if let Ok(guard) = self.active.lock()
            && let Some(token) = guard.get(request_id)
        {
            token.cancel();
            return true;
        }
        false
    }

    pub fn abort_all(&self) {
        if let Ok(guard) = self.active.lock() {
            for token in guard.values() {
                token.cancel();
            }
        }
    }
}

#[derive(Debug)]
pub struct AiStreamGuard {
    id: String,
    active: Arc<Mutex<HashMap<String, CancellationToken>>>,
}

impl Drop for AiStreamGuard {
    fn drop(&mut self) {
        if let Ok(mut guard) = self.active.lock() {
            guard.remove(&self.id);
        }
    }
}
