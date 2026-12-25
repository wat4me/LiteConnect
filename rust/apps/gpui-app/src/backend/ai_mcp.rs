use super::{AiProviderProfile, GpuiAiSink, GpuiBackend, UiEvent};
use lc_ai::{AiEventSink, AiMessage, AiStreamEvent, AiStreamRequest};
use lc_mcp::McpServerStatus;
use std::sync::Arc;

impl GpuiBackend {
    // --- AI ---

    pub fn discover_ai_models(&self, profile: AiProviderProfile) {
        let client = self.ai_client.clone();
        let tx = self.ui_tx.clone();
        self.rt.spawn(async move {
            match client
                .list_models(&profile.base_url, &profile.api_key, profile.protocol)
                .await
            {
                Ok(models) => {
                    let count = models.len();
                    let ids: Vec<String> = models.into_iter().take(24).map(|m| m.id).collect();
                    let _ = tx.try_send(UiEvent::AiModelsDiscovered(ids));
                    let _ =
                        tx.try_send(UiEvent::StatusNotice(format!("已拉取 {count} 个可用模型")));
                }
                Err(err) => {
                    let _ = tx.try_send(UiEvent::StatusNotice(format!("拉取模型失败: {err}")));
                }
            }
        });
    }

    pub fn test_ai_profile(&self, profile: AiProviderProfile) {
        let client = self.ai_client.clone();
        let tx = self.ui_tx.clone();
        self.rt.spawn(async move {
            match client
                .test_provider(
                    &profile.base_url,
                    &profile.api_key,
                    profile.protocol,
                    (!profile.model.trim().is_empty()).then_some(profile.model.as_str()),
                )
                .await
            {
                Ok(()) => {
                    let _ = tx.try_send(UiEvent::StatusNotice("AI 接口连通性测试通过".to_owned()));
                }
                Err(err) => {
                    let _ = tx.try_send(UiEvent::StatusNotice(format!("AI 接口测试失败: {err}")));
                }
            }
        });
    }

    pub fn send_ai_stream(
        &self,
        request_id: String,
        profile: AiProviderProfile,
        messages: Vec<AiMessage>,
    ) {
        let client = self.ai_client.clone();
        let tracker = self.ai_streams.clone();
        let tx = self.ui_tx.clone();
        self.rt.spawn(async move {
            let (cancel, _guard) = tracker.register(request_id.clone());
            let sink: Arc<dyn AiEventSink> = Arc::new(GpuiAiSink { tx: tx.clone() });
            let req = AiStreamRequest {
                request_id: request_id.clone(),
                protocol: profile.protocol,
                base_url: profile.base_url,
                api_key: profile.api_key,
                model: profile.model,
                messages,
                system_prompt: Some(
                    "You are LiteConnect SSH & DevOps assistant. Reply concisely in Markdown."
                        .to_owned(),
                ),
                max_output_tokens: Some(4096),
                reasoning_effort: None,
            };
            if let Err(err) = client.stream_chat(&req, cancel, sink).await {
                let _ = tx.try_send(UiEvent::AiStream(AiStreamEvent::Error {
                    request_id,
                    message: err.to_string(),
                }));
            }
        });
    }

    pub fn abort_ai_stream(&self, request_id: &str) {
        let _ = self.ai_streams.abort(request_id);
    }

    // --- MCP ---

    pub fn toggle_mcp(&self, enable: bool, port: u16) {
        let holder = Arc::clone(&self.mcp_server);
        let ssh = self.ssh.clone();
        let tx = self.ui_tx.clone();
        self.rt.spawn(async move {
            if !enable {
                if let Ok(mut guard) = holder.lock()
                    && let Some(h) = guard.take()
                {
                    h.stop();
                }
                let _ = tx.try_send(UiEvent::McpStatusUpdated(McpServerStatus {
                    running: false,
                    url: String::new(),
                    port,
                    token: String::new(),
                }));
                return;
            }
            match lc_mcp::start_mcp_server(port, None, ssh).await {
                Ok(handle) => {
                    let status = handle.status();
                    if let Ok(mut guard) = holder.lock() {
                        *guard = Some(handle);
                    }
                    let _ = tx.try_send(UiEvent::McpStatusUpdated(status));
                }
                Err(err) => {
                    let _ = tx.try_send(UiEvent::StatusNotice(format!("启动 MCP 服务失败: {err}")));
                }
            }
        });
    }
}
