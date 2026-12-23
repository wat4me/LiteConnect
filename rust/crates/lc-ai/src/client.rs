use crate::provider::{
    AiChatSummary, AiEventSink, AiProtocol, AiRole, AiStreamEvent, AiStreamRequest, AiUsage,
};
use crate::sse::{SseDecoder, SseEvent};
use futures_util::StreamExt;
use lc_protocol::{LcError, LcResult};
use reqwest::Client;
use serde::Serialize;
use serde_json::{Value, json};
use std::sync::Arc;
use std::time::Duration;
use tokio_util::sync::CancellationToken;
use tracing::debug;

const ANTHROPIC_API_VERSION: &str = "2023-06-01";
const DEFAULT_ANTHROPIC_MAX_TOKENS: u32 = 4096;

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AiDiscoveredModel {
    pub id: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub context_window_tokens: Option<u64>,
}

/// Multi-protocol streaming AI HTTP client supporting `OpenAI` Chat Completions,
/// `OpenAI` Responses API, and Anthropic Messages API.
#[derive(Debug, Clone)]
pub struct HttpAiClient {
    http: Client,
}

impl HttpAiClient {
    pub fn new() -> LcResult<Self> {
        let http = Client::builder()
            .connect_timeout(Duration::from_secs(20))
            .build()
            .map_err(|err| LcError::Internal(format!("failed to build HTTP client: {err}")))?;
        Ok(Self { http })
    }

    /// Streams a chat completion and emits incremental [`AiStreamEvent`]s into `sink`.
    pub async fn stream_chat(
        &self,
        req: &AiStreamRequest,
        cancel: CancellationToken,
        sink: Arc<dyn AiEventSink>,
    ) -> LcResult<AiChatSummary> {
        if req.base_url.trim().is_empty() {
            return Err(LcError::InvalidInput(
                "AI baseUrl must not be empty".to_owned(),
            ));
        }
        if req.model.trim().is_empty() {
            return Err(LcError::InvalidInput(
                "AI model must not be empty".to_owned(),
            ));
        }

        let (url, body) = build_request_payload(req);
        debug!(request_id = %req.request_id, protocol = ?req.protocol, %url, model = %req.model, "starting AI stream");

        let mut builder = self
            .http
            .post(&url)
            .header("content-type", "application/json")
            .header("accept", "text/event-stream");

        match req.protocol {
            AiProtocol::OpenAiChat | AiProtocol::OpenAiResponses => {
                if !req.api_key.is_empty() {
                    builder = builder.bearer_auth(&req.api_key);
                }
            }
            AiProtocol::Anthropic => {
                if !req.api_key.is_empty() {
                    builder = builder.header("x-api-key", &req.api_key);
                }
                builder = builder.header("anthropic-version", ANTHROPIC_API_VERSION);
            }
        }

        let response = tokio::select! {
            () = cancel.cancelled() => {
                return Err(LcError::TransferCancelled(req.request_id.clone()));
            }
            resp = builder.json(&body).send() => {
                resp.map_err(|err| LcError::Internal(format!("AI request failed: {err}")))?
            }
        };

        let status = response.status();
        if !status.is_success() {
            let err_text = response.text().await.unwrap_or_default();
            let msg = format!("AI provider returned HTTP {status}: {err_text}");
            sink.send(AiStreamEvent::Error {
                request_id: req.request_id.clone(),
                message: msg.clone(),
            });
            return Err(LcError::Internal(msg));
        }

        let mut acc = StreamAccumulator::new(req.request_id.clone(), req.protocol);
        let mut decoder = SseDecoder::new();
        let mut byte_stream = response.bytes_stream();

        loop {
            let next_chunk = tokio::select! {
                () = cancel.cancelled() => {
                    return Err(LcError::TransferCancelled(req.request_id.clone()));
                }
                item = byte_stream.next() => item,
            };

            let Some(chunk_res) = next_chunk else {
                break;
            };
            let chunk = chunk_res
                .map_err(|err| LcError::Internal(format!("AI stream read error: {err}")))?;

            for ev in decoder.push_bytes(&chunk) {
                acc.consume_event(&ev, sink.as_ref());
            }
        }

        if let Some(tail) = decoder.finish() {
            acc.consume_event(&tail, sink.as_ref());
        }

        sink.send(AiStreamEvent::Done {
            request_id: req.request_id.clone(),
            finish_reason: acc.finish_reason.clone(),
        });

        Ok(acc.into_summary())
    }

    /// Queries the provider's `/models` endpoint (`OpenAI` or Anthropic compatible).
    pub async fn list_models(
        &self,
        base_url: &str,
        api_key: &str,
        protocol: AiProtocol,
    ) -> LcResult<Vec<AiDiscoveredModel>> {
        let base = base_url.trim().trim_end_matches('/');
        if base.is_empty() {
            return Err(LcError::InvalidInput(
                "AI baseUrl must not be empty".to_owned(),
            ));
        }
        let url = match protocol {
            AiProtocol::Anthropic if !base.ends_with("/v1") => format!("{base}/v1/models"),
            _ => format!("{base}/models"),
        };

        let mut builder = self.http.get(&url);
        match protocol {
            AiProtocol::OpenAiChat | AiProtocol::OpenAiResponses => {
                if !api_key.is_empty() {
                    builder = builder.bearer_auth(api_key);
                }
            }
            AiProtocol::Anthropic => {
                if !api_key.is_empty() {
                    builder = builder.header("x-api-key", api_key);
                }
                builder = builder.header("anthropic-version", ANTHROPIC_API_VERSION);
            }
        }

        let resp = builder
            .timeout(Duration::from_secs(15))
            .send()
            .await
            .map_err(|err| LcError::Internal(format!("list models request failed: {err}")))?;
        let status = resp.status();
        if !status.is_success() {
            let text = resp.text().await.unwrap_or_default();
            return Err(LcError::Internal(format!(
                "list models returned HTTP {status}: {text}"
            )));
        }

        let json: Value = resp
            .json()
            .await
            .map_err(|err| LcError::Internal(format!("invalid models JSON: {err}")))?;
        let items = json
            .get("data")
            .and_then(Value::as_array)
            .or_else(|| json.as_array())
            .cloned()
            .unwrap_or_default();

        let mut models: Vec<AiDiscoveredModel> = items
            .into_iter()
            .filter_map(|item| {
                let id = item.get("id").and_then(Value::as_str)?.trim().to_owned();
                if id.is_empty() {
                    return None;
                }
                let context_window_tokens = item
                    .get("context_length")
                    .or_else(|| item.get("context_window"))
                    .or_else(|| item.get("max_context_length"))
                    .and_then(Value::as_u64);
                Some(AiDiscoveredModel {
                    id,
                    context_window_tokens,
                })
            })
            .collect();
        models.sort_by(|a, b| a.id.cmp(&b.id));
        Ok(models)
    }

    /// Tests provider reachability & credentials using either a tiny chat ping or `/models`.
    pub async fn test_provider(
        &self,
        base_url: &str,
        api_key: &str,
        protocol: AiProtocol,
        model: Option<&str>,
    ) -> LcResult<()> {
        if let Some(m) = model.map(str::trim).filter(|s| !s.is_empty()) {
            let req = AiStreamRequest {
                request_id: "provider-test".to_owned(),
                protocol,
                base_url: base_url.to_owned(),
                api_key: api_key.to_owned(),
                model: m.to_owned(),
                messages: vec![crate::provider::AiMessage {
                    role: AiRole::User,
                    content: "ping".to_owned(),
                }],
                system_prompt: None,
                max_output_tokens: Some(8),
                reasoning_effort: None,
            };
            let _ = self
                .stream_chat(
                    &req,
                    CancellationToken::new(),
                    Arc::new(crate::provider::NoopAiSink),
                )
                .await?;
            return Ok(());
        }
        let _ = self.list_models(base_url, api_key, protocol).await?;
        Ok(())
    }
}

struct StreamAccumulator {
    request_id: String,
    protocol: AiProtocol,
    content: String,
    reasoning: String,
    usage: Option<AiUsage>,
    finish_reason: Option<String>,
}

impl StreamAccumulator {
    fn new(request_id: String, protocol: AiProtocol) -> Self {
        Self {
            request_id,
            protocol,
            content: String::new(),
            reasoning: String::new(),
            usage: None,
            finish_reason: None,
        }
    }

    fn consume_event(&mut self, ev: &SseEvent, sink: &dyn AiEventSink) {
        let trimmed = ev.data.trim();
        if trimmed.is_empty() || trimmed == "[DONE]" {
            return;
        }
        let Ok(value) = serde_json::from_str::<Value>(trimmed) else {
            return;
        };

        match self.protocol {
            AiProtocol::OpenAiChat => self.consume_openai_chat(&value, sink),
            AiProtocol::OpenAiResponses => {
                self.consume_openai_responses(ev.event.as_deref(), &value, sink);
            }
            AiProtocol::Anthropic => self.consume_anthropic(ev.event.as_deref(), &value, sink),
        }
    }

    fn emit_text(&mut self, text: &str, sink: &dyn AiEventSink) {
        if text.is_empty() {
            return;
        }
        self.content.push_str(text);
        sink.send(AiStreamEvent::Delta {
            request_id: self.request_id.clone(),
            text: text.to_owned(),
        });
    }

    fn emit_reasoning(&mut self, text: &str, sink: &dyn AiEventSink) {
        if text.is_empty() {
            return;
        }
        self.reasoning.push_str(text);
        sink.send(AiStreamEvent::Reasoning {
            request_id: self.request_id.clone(),
            text: text.to_owned(),
        });
    }

    fn emit_usage(&mut self, usage: AiUsage, sink: &dyn AiEventSink) {
        self.usage = Some(usage.clone());
        sink.send(AiStreamEvent::Usage {
            request_id: self.request_id.clone(),
            usage,
        });
    }

    fn consume_openai_chat(&mut self, v: &Value, sink: &dyn AiEventSink) {
        if let Some(choice) = v
            .get("choices")
            .and_then(Value::as_array)
            .and_then(|a| a.first())
        {
            if let Some(delta) = choice.get("delta") {
                if let Some(reasoning) = delta
                    .get("reasoning_content")
                    .or_else(|| delta.get("reasoning"))
                    .and_then(Value::as_str)
                {
                    self.emit_reasoning(reasoning, sink);
                }
                if let Some(text) = delta.get("content").and_then(Value::as_str) {
                    self.emit_text(text, sink);
                }
            }
            if let Some(reason) = choice.get("finish_reason").and_then(Value::as_str) {
                self.finish_reason = Some(reason.to_owned());
            }
        }

        if let Some(u) = v.get("usage").and_then(Value::as_object) {
            let input = u.get("prompt_tokens").and_then(Value::as_u64);
            let output = u.get("completion_tokens").and_then(Value::as_u64);
            let total = u.get("total_tokens").and_then(Value::as_u64);
            if input.is_some() || output.is_some() || total.is_some() {
                self.emit_usage(
                    AiUsage {
                        input_tokens: input,
                        output_tokens: output,
                        total_tokens: total,
                    },
                    sink,
                );
            }
        }
    }

    fn consume_openai_responses(
        &mut self,
        event_name: Option<&str>,
        v: &Value,
        sink: &dyn AiEventSink,
    ) {
        let kind = event_name.or_else(|| v.get("type").and_then(Value::as_str));
        match kind {
            Some("response.output_text.delta") => {
                if let Some(delta) = v.get("delta").and_then(Value::as_str) {
                    self.emit_text(delta, sink);
                }
            }
            Some("response.reasoning_summary_text.delta" | "response.reasoning_text.delta") => {
                if let Some(delta) = v.get("delta").and_then(Value::as_str) {
                    self.emit_reasoning(delta, sink);
                }
            }
            Some("response.completed") => {
                self.finish_reason = v
                    .get("response")
                    .and_then(|r| r.get("status"))
                    .and_then(Value::as_str)
                    .map(str::to_owned);
                if let Some(u) = v
                    .get("response")
                    .and_then(|r| r.get("usage"))
                    .and_then(Value::as_object)
                {
                    self.emit_usage(
                        AiUsage {
                            input_tokens: u.get("input_tokens").and_then(Value::as_u64),
                            output_tokens: u.get("output_tokens").and_then(Value::as_u64),
                            total_tokens: u.get("total_tokens").and_then(Value::as_u64),
                        },
                        sink,
                    );
                }
            }
            _ => {}
        }
    }

    fn consume_anthropic(&mut self, event_name: Option<&str>, v: &Value, sink: &dyn AiEventSink) {
        let kind = event_name.or_else(|| v.get("type").and_then(Value::as_str));
        match kind {
            Some("message_start") => {
                if let Some(input) = v
                    .get("message")
                    .and_then(|m| m.get("usage"))
                    .and_then(|u| u.get("input_tokens"))
                    .and_then(Value::as_u64)
                {
                    let mut usage = self.usage.clone().unwrap_or_default();
                    usage.input_tokens = Some(input);
                    self.emit_usage(usage, sink);
                }
            }
            Some("content_block_delta") => {
                if let Some(delta) = v.get("delta") {
                    match delta.get("type").and_then(Value::as_str) {
                        Some("text_delta") => {
                            if let Some(text) = delta.get("text").and_then(Value::as_str) {
                                self.emit_text(text, sink);
                            }
                        }
                        Some("thinking_delta") => {
                            if let Some(text) = delta.get("thinking").and_then(Value::as_str) {
                                self.emit_reasoning(text, sink);
                            }
                        }
                        _ => {}
                    }
                }
            }
            Some("message_delta") => {
                if let Some(reason) = v
                    .get("delta")
                    .and_then(|d| d.get("stop_reason"))
                    .and_then(Value::as_str)
                {
                    self.finish_reason = Some(reason.to_owned());
                }
                if let Some(output) = v
                    .get("usage")
                    .and_then(|u| u.get("output_tokens"))
                    .and_then(Value::as_u64)
                {
                    let mut usage = self.usage.clone().unwrap_or_default();
                    usage.output_tokens = Some(output);
                    if let Some(input) = usage.input_tokens {
                        usage.total_tokens = Some(input.saturating_add(output));
                    }
                    self.emit_usage(usage, sink);
                }
            }
            _ => {}
        }
    }

    fn into_summary(self) -> AiChatSummary {
        AiChatSummary {
            request_id: self.request_id,
            content: self.content,
            reasoning: (!self.reasoning.is_empty()).then_some(self.reasoning),
            usage: self.usage,
            finish_reason: self.finish_reason,
        }
    }
}

fn build_request_payload(req: &AiStreamRequest) -> (String, Value) {
    let base = req.base_url.trim_end_matches('/');
    match req.protocol {
        AiProtocol::OpenAiChat => {
            let mut messages = Vec::new();
            if let Some(sys) = req
                .system_prompt
                .as_deref()
                .filter(|s| !s.trim().is_empty())
            {
                messages.push(json!({ "role": "system", "content": sys }));
            }
            for msg in &req.messages {
                messages.push(json!({ "role": role_str(msg.role), "content": msg.content }));
            }
            let mut body = json!({
                "model": req.model,
                "messages": messages,
                "stream": true,
                "stream_options": { "include_usage": true },
            });
            if let Some(max_tokens) = req.max_output_tokens {
                body["max_tokens"] = json!(max_tokens);
            }
            if let Some(effort) = req.reasoning_effort.as_deref().filter(|s| !s.is_empty()) {
                body["reasoning_effort"] = json!(effort);
            }
            (format!("{base}/chat/completions"), body)
        }
        AiProtocol::OpenAiResponses => {
            let input: Vec<Value> = req
                .messages
                .iter()
                .map(|msg| json!({ "role": role_str(msg.role), "content": msg.content }))
                .collect();
            let mut body = json!({
                "model": req.model,
                "input": input,
                "stream": true,
            });
            if let Some(sys) = req
                .system_prompt
                .as_deref()
                .filter(|s| !s.trim().is_empty())
            {
                body["instructions"] = json!(sys);
            }
            if let Some(max_tokens) = req.max_output_tokens {
                body["max_output_tokens"] = json!(max_tokens);
            }
            if let Some(effort) = req.reasoning_effort.as_deref().filter(|s| !s.is_empty()) {
                body["reasoning"] = json!({ "effort": effort });
            }
            (format!("{base}/responses"), body)
        }
        AiProtocol::Anthropic => {
            let messages: Vec<Value> = req
                .messages
                .iter()
                .filter(|msg| msg.role != AiRole::System)
                .map(|msg| json!({ "role": role_str(msg.role), "content": msg.content }))
                .collect();
            let mut body = json!({
                "model": req.model,
                "messages": messages,
                "max_tokens": req.max_output_tokens.unwrap_or(DEFAULT_ANTHROPIC_MAX_TOKENS),
                "stream": true,
            });
            if let Some(sys) = req
                .system_prompt
                .as_deref()
                .filter(|s| !s.trim().is_empty())
            {
                body["system"] = json!(sys);
            }
            let url = if base.ends_with("/v1") {
                format!("{base}/messages")
            } else {
                format!("{base}/v1/messages")
            };
            (url, body)
        }
    }
}

const fn role_str(role: AiRole) -> &'static str {
    match role {
        AiRole::System => "system",
        AiRole::User => "user",
        AiRole::Assistant => "assistant",
    }
}
