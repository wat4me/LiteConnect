use axum::Router;
use axum::body::Body;
use axum::http::header::CONTENT_TYPE;
use axum::response::Response;
use axum::routing::post;
use lc_ai::{
    AiEventSink, AiMessage, AiProtocol, AiRole, AiStreamEvent, AiStreamRequest, HttpAiClient,
};
use std::sync::{Arc, Mutex};
use tokio::net::TcpListener;
use tokio_util::sync::CancellationToken;

#[derive(Debug, Default)]
struct CollectingSink {
    events: Mutex<Vec<AiStreamEvent>>,
}

impl CollectingSink {
    fn events(&self) -> Vec<AiStreamEvent> {
        self.events
            .lock()
            .map(|guard| guard.clone())
            .unwrap_or_default()
    }
}

impl AiEventSink for CollectingSink {
    fn send(&self, event: AiStreamEvent) {
        if let Ok(mut guard) = self.events.lock() {
            guard.push(event);
        }
    }
}

fn sse_response(payload: &'static str) -> Response {
    Response::builder()
        .status(200)
        .header(CONTENT_TYPE, "text/event-stream")
        .body(Body::from(payload))
        .unwrap_or_else(|_| Response::new(Body::empty()))
}

async fn start_mock_ai_server()
-> Result<(String, tokio::task::JoinHandle<()>), Box<dyn std::error::Error>> {
    let app = Router::new()
        .route(
            "/v1/chat/completions",
            post(|| async {
                sse_response(concat!(
                    "data: {\"choices\":[{\"delta\":{\"reasoning_content\":\"think \"}}]}\n\n",
                    "data: {\"choices\":[{\"delta\":{\"content\":\"Hello \"}}]}\n\n",
                    "data: {\"choices\":[{\"delta\":{\"content\":\"Rust!\"},\"finish_reason\":\"stop\"}]}\n\n",
                    "data: {\"usage\":{\"prompt_tokens\":10,\"completion_tokens\":5,\"total_tokens\":15}}\n\n",
                    "data: [DONE]\n\n"
                ))
            }),
        )
        .route(
            "/v1/responses",
            post(|| async {
                sse_response(concat!(
                    "event: response.reasoning_summary_text.delta\n",
                    "data: {\"delta\":\"plan\"}\n\n",
                    "event: response.output_text.delta\n",
                    "data: {\"delta\":\"Responses OK\"}\n\n",
                    "event: response.completed\n",
                    "data: {\"response\":{\"status\":\"completed\",\"usage\":{\"input_tokens\":8,\"output_tokens\":4,\"total_tokens\":12}}}\n\n"
                ))
            }),
        )
        .route(
            "/v1/messages",
            post(|| async {
                sse_response(concat!(
                    "event: message_start\n",
                    "data: {\"type\":\"message_start\",\"message\":{\"usage\":{\"input_tokens\":12}}}\n\n",
                    "event: content_block_delta\n",
                    "data: {\"type\":\"content_block_delta\",\"delta\":{\"type\":\"thinking_delta\",\"thinking\":\"step1\"}}\n\n",
                    "event: content_block_delta\n",
                    "data: {\"type\":\"content_block_delta\",\"delta\":{\"type\":\"text_delta\",\"text\":\"Claude OK\"}}\n\n",
                    "event: message_delta\n",
                    "data: {\"type\":\"message_delta\",\"delta\":{\"stop_reason\":\"end_turn\"},\"usage\":{\"output_tokens\":6}}\n\n"
                ))
            }),
        );

    let listener = TcpListener::bind(("127.0.0.1", 0)).await?;
    let addr = listener.local_addr()?;
    let handle = tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });
    Ok((format!("http://{addr}/v1"), handle))
}

fn make_request(protocol: AiProtocol, base_url: &str) -> AiStreamRequest {
    AiStreamRequest {
        request_id: format!("req-{protocol:?}"),
        protocol,
        base_url: base_url.to_owned(),
        api_key: "test-key".to_owned(),
        model: "test-model".to_owned(),
        messages: vec![AiMessage {
            role: AiRole::User,
            content: "hi".to_owned(),
        }],
        system_prompt: Some("be concise".to_owned()),
        max_output_tokens: Some(256),
        reasoning_effort: Some("medium".to_owned()),
    }
}

#[tokio::test]
async fn streams_all_three_protocols_with_reasoning_and_usage()
-> Result<(), Box<dyn std::error::Error>> {
    let (base_url, server_task) = start_mock_ai_server().await?;
    let client = HttpAiClient::new()?;

    // 1. OpenAI Chat Completions
    let sink1 = Arc::new(CollectingSink::default());
    let s1 = client
        .stream_chat(
            &make_request(AiProtocol::OpenAiChat, &base_url),
            CancellationToken::new(),
            Arc::clone(&sink1) as Arc<dyn AiEventSink>,
        )
        .await?;
    assert_eq!(s1.content, "Hello Rust!");
    assert_eq!(s1.reasoning.as_deref(), Some("think "));
    assert_eq!(s1.finish_reason.as_deref(), Some("stop"));
    assert_eq!(s1.usage.as_ref().and_then(|u| u.total_tokens), Some(15));
    assert!(
        sink1
            .events()
            .iter()
            .any(|e| matches!(e, AiStreamEvent::Done { .. }))
    );

    // 2. OpenAI Responses API
    let sink2 = Arc::new(CollectingSink::default());
    let s2 = client
        .stream_chat(
            &make_request(AiProtocol::OpenAiResponses, &base_url),
            CancellationToken::new(),
            Arc::clone(&sink2) as Arc<dyn AiEventSink>,
        )
        .await?;
    assert_eq!(s2.content, "Responses OK");
    assert_eq!(s2.reasoning.as_deref(), Some("plan"));
    assert_eq!(s2.finish_reason.as_deref(), Some("completed"));
    assert_eq!(s2.usage.as_ref().and_then(|u| u.total_tokens), Some(12));

    // 3. Anthropic Messages API
    let sink3 = Arc::new(CollectingSink::default());
    let s3 = client
        .stream_chat(
            &make_request(AiProtocol::Anthropic, &base_url),
            CancellationToken::new(),
            Arc::clone(&sink3) as Arc<dyn AiEventSink>,
        )
        .await?;
    assert_eq!(s3.content, "Claude OK");
    assert_eq!(s3.reasoning.as_deref(), Some("step1"));
    assert_eq!(s3.finish_reason.as_deref(), Some("end_turn"));
    assert_eq!(s3.usage.as_ref().and_then(|u| u.total_tokens), Some(18));

    server_task.abort();
    Ok(())
}
