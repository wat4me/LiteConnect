use crate::provider::{
    AiChatSummary, AiEventSink, AiProtocol, AiRole, AiStreamEvent, AiStreamRequest, AiToolCall,
    AiUsage,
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
                item = tokio::time::timeout(Duration::from_secs(90), byte_stream.next()) => {
                    if let Ok(v) = item {
                        v
                    } else {
                        let msg = "AI stream idle timeout (no data for 90s)".to_owned();
                        sink.send(AiStreamEvent::Error {
                            request_id: req.request_id.clone(),
                            message: msg.clone(),
                        });
                        return Err(LcError::Internal(msg));
                    }
                }
            };

            let Some(chunk_res) = next_chunk else {
                break;
            };
            let chunk = match chunk_res {
                Ok(c) => c,
                Err(err) => {
                    let msg = format!("AI stream read error: {err}");
                    sink.send(AiStreamEvent::Error {
                        request_id: req.request_id.clone(),
                        message: msg.clone(),
                    });
                    return Err(LcError::Internal(msg));
                }
            };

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
                messages: vec![crate::provider::AiMessage::user("ping")],
                system_prompt: None,
                max_output_tokens: Some(8),
                reasoning_effort: None,
                tools: Vec::new(),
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
    tool_calls: Vec<AiToolCall>,
    active_tool_idx: Option<usize>,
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
            tool_calls: Vec::new(),
            active_tool_idx: None,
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
                if let Some(tcs) = delta.get("tool_calls").and_then(Value::as_array) {
                    for tc in tcs {
                        let idx =
                            usize::try_from(tc.get("index").and_then(Value::as_u64).unwrap_or(0))
                                .unwrap_or(0);
                        if idx < 256 {
                            while self.tool_calls.len() <= idx {
                                self.tool_calls.push(AiToolCall {
                                    id: String::new(),
                                    name: String::new(),
                                    arguments: String::new(),
                                });
                            }
                            let slot = &mut self.tool_calls[idx];
                            if let Some(id) = tc.get("id").and_then(Value::as_str)
                                && !id.is_empty()
                            {
                                id.clone_into(&mut slot.id);
                            }
                            if let Some(func) = tc.get("function") {
                                if let Some(name) = func.get("name").and_then(Value::as_str)
                                    && !name.is_empty()
                                {
                                    name.clone_into(&mut slot.name);
                                }
                                if let Some(args) = func.get("arguments").and_then(Value::as_str) {
                                    slot.arguments.push_str(args);
                                }
                            }
                        }
                    }
                }
            }
            if let Some(reason) = choice.get("finish_reason").and_then(Value::as_str) {
                self.finish_reason = Some(reason.to_owned());
            }
        }

        if let Some(u) = v.get("usage").and_then(Value::as_object) {
            let usage = openai_chat_usage(u);
            if usage.input_tokens.is_some()
                || usage.output_tokens.is_some()
                || usage.total_tokens.is_some()
            {
                self.emit_usage(usage, sink);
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
            Some("response.output_item.added") => {
                if let Some(item) = v.get("item")
                    && item.get("type").and_then(Value::as_str) == Some("function_call")
                {
                    let id = item
                        .get("call_id")
                        .or_else(|| item.get("id"))
                        .and_then(Value::as_str)
                        .unwrap_or_default()
                        .to_owned();
                    let name = item
                        .get("name")
                        .and_then(Value::as_str)
                        .unwrap_or_default()
                        .to_owned();
                    let args = item
                        .get("arguments")
                        .and_then(Value::as_str)
                        .unwrap_or_default()
                        .to_owned();
                    self.tool_calls.push(AiToolCall {
                        id,
                        name,
                        arguments: args,
                    });
                    self.active_tool_idx = Some(self.tool_calls.len() - 1);
                }
            }
            Some("response.function_call_arguments.delta") => {
                if let Some(delta) = v.get("delta").and_then(Value::as_str)
                    && let Some(idx) = self.active_tool_idx
                    && let Some(slot) = self.tool_calls.get_mut(idx)
                {
                    slot.arguments.push_str(delta);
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
                    self.emit_usage(openai_responses_usage(u), sink);
                }
            }
            _ => {}
        }
    }

    fn consume_anthropic(&mut self, event_name: Option<&str>, v: &Value, sink: &dyn AiEventSink) {
        let kind = event_name.or_else(|| v.get("type").and_then(Value::as_str));
        match kind {
            Some("message_start") => {
                if let Some(u) = v
                    .get("message")
                    .and_then(|m| m.get("usage"))
                    .and_then(Value::as_object)
                {
                    let mut usage = self.usage.clone().unwrap_or_default();
                    apply_anthropic_input(&mut usage, u);
                    self.emit_usage(usage, sink);
                }
            }
            Some("content_block_start") => {
                if let Some(block) = v.get("content_block")
                    && block.get("type").and_then(Value::as_str) == Some("tool_use")
                {
                    let id = block
                        .get("id")
                        .and_then(Value::as_str)
                        .unwrap_or_default()
                        .to_owned();
                    let name = block
                        .get("name")
                        .and_then(Value::as_str)
                        .unwrap_or_default()
                        .to_owned();
                    self.tool_calls.push(AiToolCall {
                        id,
                        name,
                        arguments: String::new(),
                    });
                    self.active_tool_idx = Some(self.tool_calls.len() - 1);
                } else {
                    self.active_tool_idx = None;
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
                        Some("input_json_delta") => {
                            if let Some(partial) = delta.get("partial_json").and_then(Value::as_str)
                                && let Some(idx) = self.active_tool_idx
                                && let Some(slot) = self.tool_calls.get_mut(idx)
                            {
                                slot.arguments.push_str(partial);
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
                if let Some(u) = v.get("usage").and_then(Value::as_object)
                    && let Some(output) = u.get("output_tokens").and_then(Value::as_u64)
                {
                    let mut usage = self.usage.clone().unwrap_or_default();
                    // Some gateways repeat the cumulative input counts here.
                    if u.contains_key("input_tokens") || u.contains_key("cache_read_input_tokens") {
                        apply_anthropic_input(&mut usage, u);
                    }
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
        let tool_calls: Vec<AiToolCall> = self
            .tool_calls
            .into_iter()
            .filter(|tc| !tc.name.is_empty())
            .collect();
        AiChatSummary {
            request_id: self.request_id,
            content: self.content,
            reasoning: (!self.reasoning.is_empty()).then_some(self.reasoning),
            usage: self.usage,
            finish_reason: self.finish_reason,
            tool_calls,
        }
    }
}

#[allow(clippy::too_many_lines)]
fn build_request_payload(req: &AiStreamRequest) -> (String, Value) {
    let base = req.base_url.trim().trim_end_matches('/');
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
                match msg.role {
                    AiRole::Assistant if !msg.tool_calls.is_empty() => {
                        let tcs: Vec<Value> = msg
                            .tool_calls
                            .iter()
                            .map(|tc| {
                                json!({
                                    "id": tc.id,
                                    "type": "function",
                                    "function": {
                                        "name": tc.name,
                                        "arguments": if tc.arguments.is_empty() { "{}" } else { &tc.arguments },
                                    }
                                })
                            })
                            .collect();
                        let mut entry = json!({
                            "role": "assistant",
                            "content": msg.content,
                            "tool_calls": tcs,
                        });
                        if let Some(rc) = &msg.reasoning_content {
                            entry["reasoning_content"] = json!(rc);
                        }
                        messages.push(entry);
                    }
                    AiRole::Tool => {
                        messages.push(json!({
                            "role": "tool",
                            "tool_call_id": msg.tool_call_id.clone().unwrap_or_default(),
                            "content": msg.content,
                        }));
                    }
                    _ => {
                        messages
                            .push(json!({ "role": role_str(msg.role), "content": msg.content }));
                    }
                }
            }
            let mut body = json!({
                "model": req.model,
                "messages": messages,
                "stream": true,
                "stream_options": { "include_usage": true },
            });
            if !req.tools.is_empty() {
                let tools: Vec<Value> = req
                    .tools
                    .iter()
                    .map(|t| {
                        json!({
                            "type": "function",
                            "function": {
                                "name": t.name,
                                "description": t.description,
                                "parameters": t.parameters,
                            }
                        })
                    })
                    .collect();
                body["tools"] = json!(tools);
            }
            if let Some(max_tokens) = req.max_output_tokens {
                body["max_tokens"] = json!(max_tokens);
            }
            if let Some(effort) = req.reasoning_effort.as_deref().filter(|s| !s.is_empty()) {
                body["reasoning_effort"] = json!(effort);
            }
            (format!("{base}/chat/completions"), body)
        }
        AiProtocol::OpenAiResponses => {
            let mut input: Vec<Value> = Vec::new();
            for msg in &req.messages {
                match msg.role {
                    AiRole::Assistant if !msg.tool_calls.is_empty() => {
                        if !msg.content.is_empty() {
                            input.push(json!({ "role": "assistant", "content": msg.content }));
                        }
                        for tc in &msg.tool_calls {
                            input.push(json!({
                                "type": "function_call",
                                "call_id": tc.id,
                                "name": tc.name,
                                "arguments": if tc.arguments.is_empty() { "{}" } else { &tc.arguments },
                            }));
                        }
                    }
                    AiRole::Tool => {
                        input.push(json!({
                            "type": "function_call_output",
                            "call_id": msg.tool_call_id.clone().unwrap_or_default(),
                            "output": msg.content,
                        }));
                    }
                    _ => {
                        input.push(json!({ "role": role_str(msg.role), "content": msg.content }));
                    }
                }
            }
            let mut body = json!({
                "model": req.model,
                "input": input,
                "stream": true,
            });
            if !req.tools.is_empty() {
                let tools: Vec<Value> = req
                    .tools
                    .iter()
                    .map(|t| {
                        json!({
                            "type": "function",
                            "name": t.name,
                            "description": t.description,
                            "parameters": t.parameters,
                        })
                    })
                    .collect();
                body["tools"] = json!(tools);
            }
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
            let mut messages: Vec<Value> = Vec::new();
            for msg in &req.messages {
                if msg.role == AiRole::System {
                    continue;
                }
                match msg.role {
                    AiRole::Assistant if !msg.tool_calls.is_empty() => {
                        let mut blocks = Vec::new();
                        if !msg.content.is_empty() {
                            blocks.push(json!({ "type": "text", "text": msg.content }));
                        }
                        for tc in &msg.tool_calls {
                            let parsed_input: Value =
                                serde_json::from_str(&tc.arguments).unwrap_or_else(|_| json!({}));
                            blocks.push(json!({
                                "type": "tool_use",
                                "id": tc.id,
                                "name": tc.name,
                                "input": parsed_input,
                            }));
                        }
                        messages.push(json!({ "role": "assistant", "content": blocks }));
                    }
                    AiRole::Tool => {
                        let block = json!({
                            "type": "tool_result",
                            "tool_use_id": msg.tool_call_id.clone().unwrap_or_default(),
                            "content": msg.content,
                        });
                        let merged = if let Some(last_obj) =
                            messages.last_mut().and_then(Value::as_object_mut)
                            && last_obj.get("role").and_then(Value::as_str) == Some("user")
                            && let Some(arr) =
                                last_obj.get_mut("content").and_then(Value::as_array_mut)
                        {
                            arr.push(block.clone());
                            true
                        } else {
                            false
                        };
                        if !merged {
                            messages.push(json!({
                                "role": "user",
                                "content": [block]
                            }));
                        }
                    }
                    _ => {
                        messages
                            .push(json!({ "role": role_str(msg.role), "content": msg.content }));
                    }
                }
            }
            let mut body = json!({
                "model": req.model,
                "messages": messages,
                "max_tokens": req.max_output_tokens.unwrap_or(DEFAULT_ANTHROPIC_MAX_TOKENS),
                "stream": true,
            });
            if !req.tools.is_empty() {
                let tools: Vec<Value> = req
                    .tools
                    .iter()
                    .map(|t| {
                        json!({
                            "name": t.name,
                            "description": t.description,
                            "input_schema": t.parameters,
                        })
                    })
                    .collect();
                body["tools"] = json!(tools);
            }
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
        AiRole::Tool => "tool",
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::provider::{AiMessage, AiToolDefinition, NoopAiSink};

    #[test]
    fn builds_openai_and_anthropic_tool_payloads() {
        let tool = AiToolDefinition {
            name: "exec".to_owned(),
            description: "Run command".to_owned(),
            parameters: json!({
                "type": "object",
                "properties": { "command": { "type": "string" } },
                "required": ["command"]
            }),
        };
        let tc = AiToolCall {
            id: "call_1".to_owned(),
            name: "exec".to_owned(),
            arguments: "{\"command\":\"df -h\"}".to_owned(),
        };
        let req_openai = AiStreamRequest {
            request_id: "r1".to_owned(),
            protocol: AiProtocol::OpenAiChat,
            base_url: "https://api.example.com/v1".to_owned(),
            api_key: "k".to_owned(),
            model: "m".to_owned(),
            messages: vec![
                AiMessage::user("check disk"),
                AiMessage::assistant_with_tools("", vec![tc.clone()]),
                AiMessage::tool("call_1", "/dev/sda1 50%"),
            ],
            system_prompt: Some("sys".to_owned()),
            max_output_tokens: Some(128),
            reasoning_effort: None,
            tools: vec![tool.clone()],
        };
        let (_, body) = build_request_payload(&req_openai);
        assert_eq!(body["tools"][0]["function"]["name"], "exec");
        assert_eq!(body["messages"][2]["tool_calls"][0]["id"], "call_1");
        assert!(body["messages"][2].get("reasoning_content").is_none());
        assert_eq!(body["messages"][3]["role"], "tool");
        assert_eq!(body["messages"][3]["tool_call_id"], "call_1");

        let mut req_thinking = req_openai.clone();
        req_thinking.messages[1] = AiMessage::assistant_with_tools("", vec![tc.clone()])
            .with_reasoning_content(Some("let me check disk".to_owned()));
        let (_, tbody) = build_request_payload(&req_thinking);
        assert_eq!(
            tbody["messages"][2]["reasoning_content"],
            "let me check disk"
        );

        let mut req_anth = req_openai;
        req_anth.protocol = AiProtocol::Anthropic;
        let (_, abody) = build_request_payload(&req_anth);
        assert_eq!(abody["tools"][0]["name"], "exec");
        assert_eq!(abody["messages"][1]["content"][0]["type"], "tool_use");
        assert_eq!(abody["messages"][2]["content"][0]["type"], "tool_result");
    }

    #[test]
    fn accumulates_streaming_openai_tool_call_deltas() {
        let mut acc = StreamAccumulator::new("r1".to_owned(), AiProtocol::OpenAiChat);
        let sink = NoopAiSink;
        acc.consume_event(
            &SseEvent {
                event: None,
                data: r#"{"choices":[{"delta":{"tool_calls":[{"index":0,"id":"call_9","function":{"name":"exec","arguments":"{\"comm"}}]}}]}"#.to_owned(),
            },
            &sink,
        );
        acc.consume_event(
            &SseEvent {
                event: None,
                data: r#"{"choices":[{"delta":{"tool_calls":[{"index":0,"function":{"arguments":"and\":\"uptime\"}"}}]},"finish_reason":"tool_calls"}]}"#.to_owned(),
            },
            &sink,
        );
        let summary = acc.into_summary();
        assert_eq!(summary.finish_reason.as_deref(), Some("tool_calls"));
        assert_eq!(summary.tool_calls.len(), 1);
        assert_eq!(summary.tool_calls[0].id, "call_9");
        assert_eq!(summary.tool_calls[0].name, "exec");
        assert_eq!(summary.tool_calls[0].arguments, "{\"command\":\"uptime\"}");
    }
}

fn u64_at(u: &serde_json::Map<String, Value>, path: &[&str]) -> Option<u64> {
    let (first, rest) = path.split_first()?;
    let mut cur = u.get(*first)?;
    for key in rest {
        cur = cur.get(*key)?;
    }
    cur.as_u64()
}

/// Chat Completions usage. `prompt_tokens` includes cached tokens; `DeepSeek` reports
/// `prompt_cache_hit_tokens` instead of `prompt_tokens_details.cached_tokens`.
fn openai_chat_usage(u: &serde_json::Map<String, Value>) -> AiUsage {
    AiUsage {
        input_tokens: u64_at(u, &["prompt_tokens"]),
        cached_input_tokens: u64_at(u, &["prompt_tokens_details", "cached_tokens"])
            .or_else(|| u64_at(u, &["prompt_cache_hit_tokens"])),
        cache_write_tokens: None,
        reasoning_tokens: u64_at(u, &["completion_tokens_details", "reasoning_tokens"])
            .or_else(|| u64_at(u, &["reasoning_tokens"])),
        output_tokens: u64_at(u, &["completion_tokens"]),
        total_tokens: u64_at(u, &["total_tokens"]),
    }
}

/// Responses API usage; `input_tokens` includes cached tokens.
fn openai_responses_usage(u: &serde_json::Map<String, Value>) -> AiUsage {
    AiUsage {
        input_tokens: u64_at(u, &["input_tokens"]),
        cached_input_tokens: u64_at(u, &["input_tokens_details", "cached_tokens"]),
        cache_write_tokens: None,
        reasoning_tokens: u64_at(u, &["output_tokens_details", "reasoning_tokens"]),
        output_tokens: u64_at(u, &["output_tokens"]),
        total_tokens: u64_at(u, &["total_tokens"]),
    }
}

/// `Anthropic` reports uncached input, cache reads and cache writes separately; the
/// total prompt is their sum, matching the `OpenAI` meaning of `input_tokens`.
fn apply_anthropic_input(usage: &mut AiUsage, u: &serde_json::Map<String, Value>) {
    let uncached = u64_at(u, &["input_tokens"]).unwrap_or(0);
    let read = u64_at(u, &["cache_read_input_tokens"]);
    let write = u64_at(u, &["cache_creation_input_tokens"]);
    usage.input_tokens = Some(uncached + read.unwrap_or(0) + write.unwrap_or(0));
    usage.cached_input_tokens = read.or(Some(0));
    usage.cache_write_tokens = write;
    if let Some(output) = usage.output_tokens {
        usage.total_tokens = usage.input_tokens.map(|i| i.saturating_add(output));
    }
}

#[cfg(test)]
mod usage_tests {
    use super::*;
    use serde_json::json;

    fn obj(v: &Value) -> serde_json::Map<String, Value> {
        v.as_object().cloned().unwrap_or_default()
    }

    #[test]
    fn openai_chat_reports_cached_and_reasoning_tokens() {
        let u = openai_chat_usage(&obj(&json!({
            "prompt_tokens": 1000, "completion_tokens": 200, "total_tokens": 1200,
            "prompt_tokens_details": { "cached_tokens": 800 },
            "completion_tokens_details": { "reasoning_tokens": 50 }
        })));
        assert_eq!(u.input_tokens, Some(1000));
        assert_eq!(u.cached_input_tokens, Some(800));
        assert_eq!(u.uncached_input_tokens(), Some(200));
        assert_eq!(u.reasoning_tokens, Some(50));
        assert!((u.cache_hit_rate().unwrap_or(0.0) - 0.8).abs() < 1e-9);
    }

    #[test]
    fn deepseek_cache_hit_field_is_understood() {
        let u = openai_chat_usage(&obj(&json!({
            "prompt_tokens": 100, "prompt_cache_hit_tokens": 60, "prompt_cache_miss_tokens": 40,
            "completion_tokens": 5
        })));
        assert_eq!(u.cached_input_tokens, Some(60));
        assert_eq!(u.uncached_input_tokens(), Some(40));
    }

    #[test]
    fn responses_usage_reads_input_details() {
        let u = openai_responses_usage(&obj(&json!({
            "input_tokens": 500, "output_tokens": 20, "total_tokens": 520,
            "input_tokens_details": { "cached_tokens": 128 },
            "output_tokens_details": { "reasoning_tokens": 8 }
        })));
        assert_eq!(u.cached_input_tokens, Some(128));
        assert_eq!(u.reasoning_tokens, Some(8));
    }

    #[test]
    fn anthropic_prompt_is_sum_of_uncached_read_and_write() {
        let mut u = AiUsage::default();
        apply_anthropic_input(
            &mut u,
            &obj(&json!({
                "input_tokens": 10, "cache_read_input_tokens": 100, "cache_creation_input_tokens": 20
            })),
        );
        assert_eq!(u.input_tokens, Some(130));
        assert_eq!(u.cached_input_tokens, Some(100));
        assert_eq!(u.cache_write_tokens, Some(20));
        assert_eq!(u.uncached_input_tokens(), Some(30));
    }
}
