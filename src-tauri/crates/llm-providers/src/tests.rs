use crate::anthropic::{convert_messages_to_anthropic, convert_tools_to_anthropic};
use crate::gemini::{build_gemini_payload, GeminiProvider};
use crate::ollama::OllamaProvider;
use crate::opencode_local::parse_bridged_tool_response;
use crate::provider_trait::{ProviderContext, ProviderTrait};
use crate::storage::{
    parse_config_str, EncryptedFileSecretStore, InMemorySecretStore, PersistedProvidersFile,
    SecretStore,
};
use crate::types::{
    ChatRequest, HealthStatus, ProviderConfig, ProviderKind, ProviderStreamChunk, RedactedSecret,
};
use crate::ProviderRegistry;
use base64::{engine::general_purpose::STANDARD, Engine as _};
use image::{DynamicImage, ImageFormat, Rgba, RgbaImage};
use reqwest::Client;
use serde_json::{json, Value};
use std::io::Cursor;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;

async fn read_http_request(sock: &mut tokio::net::TcpStream) -> (String, String) {
    let mut buf = Vec::new();
    let mut chunk = [0u8; 4096];
    let mut hdr_end = None;
    let mut content_len = 0usize;

    loop {
        let n = sock.read(&mut chunk).await.expect("read socket");
        if n == 0 {
            break;
        }
        buf.extend_from_slice(&chunk[..n]);
        if hdr_end.is_none() {
            if let Some(pos) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
                let end = pos + 4;
                hdr_end = Some(end);
                let hdrs = String::from_utf8_lossy(&buf[..end]);
                content_len = hdrs
                    .lines()
                    .find_map(|line| {
                        let (k, v) = line.split_once(':')?;
                        if k.trim().eq_ignore_ascii_case("content-length") {
                            v.trim().parse::<usize>().ok()
                        } else {
                            None
                        }
                    })
                    .unwrap_or(0);
            }
        }
        if let Some(end) = hdr_end {
            if buf.len() >= end + content_len {
                break;
            }
        }
    }

    let end = hdr_end.unwrap_or(buf.len());
    let headers = String::from_utf8_lossy(&buf[..end]).to_string();
    let body = String::from_utf8_lossy(&buf[end..]).to_string();
    (headers, body)
}

async fn write_http_response(
    sock: &mut tokio::net::TcpStream,
    status: &str,
    content_type: &str,
    body: &str,
) {
    let resp = format!(
        "HTTP/1.1 {status}\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    );
    sock.write_all(resp.as_bytes()).await.expect("write resp");
}

#[test]
fn converts_openai_messages_and_tools_to_anthropic() {
    let messages = vec![
        json!({ "role": "system", "content": "Be concise." }),
        json!({
            "role": "user",
            "content": [
                { "type": "text", "text": "Find Save" },
                { "type": "image_url", "image_url": { "url": "data:image/jpeg;base64,AAAA" } }
            ]
        }),
        json!({
            "role": "assistant",
            "content": null,
            "tool_calls": [{
                "id": "call_1",
                "type": "function",
                "function": { "name": "click", "arguments": "{\"x\":100,\"y\":200}" }
            }]
        }),
        json!({
            "role": "tool",
            "tool_call_id": "call_1",
            "content": "{\"ok\":true}"
        }),
    ];
    let tools = vec![json!({
        "type": "function",
        "function": {
            "name": "click",
            "description": "Click screen coordinates",
            "parameters": { "type": "object", "properties": { "x": { "type": "number" } } }
        }
    })];

    let (sys, out) = convert_messages_to_anthropic(&messages);
    assert_eq!(sys, "Be concise.");
    assert_eq!(out.len(), 3);
    assert_eq!(out[0]["content"][1]["type"], "image");
    assert_eq!(out[1]["content"][0]["type"], "tool_use");
    assert_eq!(out[2]["content"][0]["type"], "tool_result");

    let converted_tools = convert_tools_to_anthropic(&tools);
    assert_eq!(converted_tools[0]["name"], "click");
    assert!(converted_tools[0]["input_schema"].is_object());
}

#[test]
fn parses_opencode_bridged_tool_calls_and_final_answers() {
    let tool_reply = parse_bridged_tool_response(
        "```json\n{\"tool_calls\":[{\"name\":\"browser_open\",\"arguments\":{\"url\":\"https://example.com\"}}]}\n```",
    );
    assert_eq!(tool_reply.tool_calls.len(), 1);
    assert_eq!(tool_reply.tool_calls[0].function.name, "browser_open");

    let final_reply = parse_bridged_tool_response("{\"final_answer\":\"Opened example.com.\"}");
    assert!(final_reply.tool_calls.is_empty());
    assert_eq!(final_reply.content.as_deref(), Some("Opened example.com."));
}

#[test]
fn redacted_secret_never_leaks_in_debug_or_display() {
    let raw = "sk-super-secret-value-12345";
    let secret = RedactedSecret::new(raw);
    let ctx = ProviderContext::new(
        Client::new(),
        "https://example.com",
        Some(secret.clone()),
        Duration::from_secs(12),
    );
    let debug_str = format!("{secret:?} | {secret} | {ctx:?}");
    assert!(!debug_str.contains(raw));
    assert!(debug_str.contains("[REDACTED]"));
}

#[test]
fn encrypted_file_secret_store_round_trip_and_no_plaintext_on_disk() {
    let dir = std::env::temp_dir().join(format!(
        "airnxy_secret_test_{}",
        crate::types::now_unix_ms()
    ));
    let store = EncryptedFileSecretStore::new_in_dir(dir.clone());

    let api_secret = "sk-or-v1-ultra-secret-test-999";
    let whisper_secret = "sk-whisper-stt-secret-777";

    store
        .save_secret("openrouter", &RedactedSecret::new(api_secret))
        .expect("save openrouter");
    store
        .save_secret("stt_whisper_api", &RedactedSecret::new(whisper_secret))
        .expect("save stt_whisper_api");

    assert!(store.enc_path().exists());
    assert!(store.key_path().exists());

    // Ensure disk files do not contain plaintext secrets or key names.
    let raw_enc = std::fs::read(store.enc_path()).expect("read enc");
    let raw_enc_str = String::from_utf8_lossy(&raw_enc);
    assert!(!raw_enc_str.contains(api_secret));
    assert!(!raw_enc_str.contains(whisper_secret));
    assert!(!raw_enc_str.contains("stt_whisper_api"));

    let loaded_or = store
        .load_secret("openrouter")
        .expect("load openrouter")
        .expect("present");
    assert_eq!(loaded_or.expose(), api_secret);

    let loaded_stt = store
        .load_secret("stt_whisper_api")
        .expect("load stt")
        .expect("present");
    assert_eq!(loaded_stt.expose(), whisper_secret);

    // Tampering with ciphertext must fail authentication.
    let mut tampered = raw_enc.clone();
    let last_idx = tampered.len() - 1;
    tampered[last_idx] ^= 0xFF;
    std::fs::write(store.enc_path(), &tampered).expect("write tampered");
    assert!(store.load_secret("openrouter").is_err());

    // Restore valid ciphertext and test delete.
    std::fs::write(store.enc_path(), &raw_enc).expect("restore enc");
    store.delete_secret("openrouter").expect("delete");
    assert!(store.load_secret("openrouter").expect("load").is_none());
    assert_eq!(
        store
            .load_secret("stt_whisper_api")
            .expect("load stt")
            .expect("present")
            .expose(),
        whisper_secret
    );

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn deserializes_legacy_providers_json_and_migrates_gemini_openai_url() {
    let legacy_json = r#"{
        "providers": [
            {
                "id": "ollama_local",
                "label": "Ollama (Local GPU)",
                "enabled": true,
                "priority": 0,
                "selected_model": "qwen3.5:4b",
                "vision_model": "qwen3.5:4b",
                "base_url": "http://127.0.0.1:11434"
            },
            {
                "id": "gemini",
                "label": "Google Gemini (API / Ultra Credits)",
                "enabled": true,
                "priority": 1,
                "selected_model": "gemini-2.5-flash",
                "vision_model": "gemini-2.5-flash",
                "base_url": "https://generativelanguage.googleapis.com/v1beta/openai"
            }
        ],
        "allow_paid_fallback": false,
        "auto_failover": true
    }"#;

    let parsed = parse_config_str(legacy_json);
    assert!(!parsed.allow_paid_fallback);
    assert!(parsed.auto_failover);
    assert_eq!(parsed.request_timeout_secs, 12);
    assert_eq!(parsed.max_retries, 1);

    let gemini = parsed
        .providers
        .iter()
        .find(|p| p.id == ProviderKind::Gemini)
        .expect("gemini present");
    assert_eq!(
        gemini.base_url,
        "https://generativelanguage.googleapis.com/v1beta"
    );
    assert!(parsed
        .providers
        .iter()
        .any(|p| p.id == ProviderKind::ColabTunnel));
}

#[test]
fn builds_native_gemini_payload_with_tools_and_inline_data_vision() {
    let req = ChatRequest {
        messages: vec![
            json!({ "role": "system", "content": "Act carefully." }),
            json!({
                "role": "user",
                "content": [
                    { "type": "text", "text": "Click OK" },
                    { "type": "image_url", "image_url": { "url": "data:image/png;base64,QUJDRA==" } }
                ]
            }),
        ],
        tools: vec![json!({
            "type": "function",
            "function": {
                "name": "click",
                "description": "Click coordinates",
                "parameters": { "type": "object", "properties": { "x": { "type": "number" } } }
            }
        })],
        temperature: 0.1,
        is_vision: true,
        prefer_precision_model: false,
    };

    let payload = build_gemini_payload(&req);
    assert_eq!(
        payload["systemInstruction"]["parts"][0]["text"],
        "Act carefully."
    );
    assert_eq!(payload["contents"][0]["role"], "user");
    assert_eq!(payload["contents"][0]["parts"][0]["text"], "Click OK");
    assert_eq!(
        payload["contents"][0]["parts"][1]["inlineData"]["mimeType"],
        "image/png"
    );
    assert_eq!(
        payload["contents"][0]["parts"][1]["inlineData"]["data"],
        "QUJDRA=="
    );
    assert_eq!(
        payload["tools"][0]["functionDeclarations"][0]["name"],
        "click"
    );
}

#[tokio::test]
async fn native_gemini_uses_x_goog_api_key_header_and_streams_sse() {
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
    let addr = listener.local_addr().expect("addr");

    let server = tokio::spawn(async move {
        // 1. :generateContent
        let (mut s1, _) = listener.accept().await.expect("accept 1");
        let (hdr1, _body1) = read_http_request(&mut s1).await;
        let hdr1_lower = hdr1.to_ascii_lowercase();
        assert!(hdr1_lower.contains("post /v1beta/models/gemini-2.5-flash:generatecontent"));
        assert!(hdr1_lower.contains("x-goog-api-key: gem-secret-123"));
        assert!(!hdr1.contains("gem-secret-123\r\n") || hdr1_lower.contains("x-goog-api-key"));
        assert!(!hdr1.contains("key=gem-secret-123"));

        let body1 = r#"{"candidates":[{"content":{"parts":[{"text":"Hello from Gemini"}]},"finishReason":"STOP"}],"modelVersion":"gemini-2.5-flash"}"#;
        write_http_response(&mut s1, "200 OK", "application/json", body1).await;

        // 2. :streamGenerateContent?alt=sse
        let (mut s2, _) = listener.accept().await.expect("accept 2");
        let (hdr2, _) = read_http_request(&mut s2).await;
        let hdr2_lower = hdr2.to_ascii_lowercase();
        assert!(hdr2_lower
            .contains("post /v1beta/models/gemini-2.5-flash:streamgeneratecontent?alt=sse"));
        assert!(hdr2_lower.contains("x-goog-api-key: gem-secret-123"));
        assert!(!hdr2.contains("key=gem-secret-123"));

        let sse = concat!(
            "data: {\"candidates\":[{\"content\":{\"parts\":[{\"text\":\"Part 1 \"}]}}]}\n\n",
            "data: {\"candidates\":[{\"content\":{\"parts\":[{\"text\":\"Part 2\"}]}}]}\n\n"
        );
        write_http_response(&mut s2, "200 OK", "text/event-stream", sse).await;
    });

    let ctx = ProviderContext::new(
        Client::new(),
        format!("http://{addr}/v1beta/openai"), // also tests stripping /openai
        Some(RedactedSecret::new("gem-secret-123")),
        Duration::from_secs(5),
    );
    let provider = GeminiProvider::new();
    let req = ChatRequest {
        messages: vec![json!({ "role": "user", "content": "Hi" })],
        tools: vec![],
        temperature: 0.0,
        is_vision: false,
        prefer_precision_model: false,
    };

    let (msg, used) = provider
        .chat_completion(&ctx, "gemini-2.5-flash", &req)
        .await
        .expect("chat_completion");
    assert_eq!(msg.content.as_deref(), Some("Hello from Gemini"));
    assert_eq!(used, "gemini-2.5-flash");

    let chunks = Arc::new(Mutex::new(Vec::<ProviderStreamChunk>::new()));
    let chunks_cb = Arc::clone(&chunks);
    let (stream_msg, _) = provider
        .chat_completion_stream(
            &ctx,
            "gemini-2.5-flash",
            &req,
            Arc::new(move |chunk| {
                chunks_cb.lock().unwrap().push(chunk);
            }),
        )
        .await
        .expect("chat_completion_stream");

    assert_eq!(stream_msg.content.as_deref(), Some("Part 1 Part 2"));
    assert!(chunks.lock().unwrap().iter().any(|c| c.done));
    server.await.expect("server");
}

#[tokio::test]
async fn colab_tunnel_health_models_and_streaming() {
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
    let addr = listener.local_addr().expect("addr");

    let server = tokio::spawn(async move {
        // 1. GET /v1/models (health check)
        let (mut s1, _) = listener.accept().await.expect("accept 1");
        let (h1, _) = read_http_request(&mut s1).await;
        assert!(h1.starts_with("GET /v1/models "));
        write_http_response(
            &mut s1,
            "200 OK",
            "application/json",
            r#"{"data":[{"id":"qwen4-35b"}]}"#,
        )
        .await;

        // 2. POST /v1/chat/completions (streaming)
        let (mut s2, _) = listener.accept().await.expect("accept 2");
        let (h2, b2) = read_http_request(&mut s2).await;
        assert!(h2.starts_with("POST /v1/chat/completions "));
        let json_body: Value = serde_json::from_str(&b2).expect("json");
        assert_eq!(json_body["stream"], true);
        let sse = concat!(
            "data: {\"model\":\"qwen4-35b\",\"choices\":[{\"delta\":{\"content\":\"Colab \"}}]}\n\n",
            "data: {\"model\":\"qwen4-35b\",\"choices\":[{\"delta\":{\"content\":\"Ready\"}}]}\n\n",
            "data: [DONE]\n\n"
        );
        write_http_response(&mut s2, "200 OK", "text/event-stream", sse).await;
    });

    let mut cfg = PersistedProvidersFile::default();
    for p in &mut cfg.providers {
        p.enabled = p.id == ProviderKind::ColabTunnel;
        if p.id == ProviderKind::ColabTunnel {
            p.base_url = format!("http://{addr}/v1");
            p.priority = 0;
        }
    }

    let store = Arc::new(InMemorySecretStore::new());
    let reg = ProviderRegistry::with_config_and_store(cfg, store).expect("reg");

    let health = reg
        .test_connection(ProviderKind::ColabTunnel)
        .await
        .expect("health");
    assert_eq!(health.status, HealthStatus::Green);
    assert!(health.latency_ms.is_some());

    let seen = Arc::new(Mutex::new(Vec::<String>::new()));
    let seen_cb = Arc::clone(&seen);
    let resp = reg
        .chat_stream(
            ChatRequest {
                messages: vec![json!({ "role": "user", "content": "Ping" })],
                tools: vec![],
                temperature: 0.0,
                is_vision: false,
                prefer_precision_model: false,
            },
            Arc::new(move |chunk| {
                if let Some(t) = chunk.delta_text {
                    seen_cb.lock().unwrap().push(t);
                }
            }),
        )
        .await
        .expect("stream");

    assert_eq!(resp.provider_used, ProviderKind::ColabTunnel);
    assert_eq!(resp.message.content.as_deref(), Some("Colab Ready"));
    assert_eq!(*seen.lock().unwrap(), vec!["Colab ", "Ready"]);
    server.await.expect("server");
}

#[tokio::test]
async fn ollama_ndjson_streaming_and_vision_downscale() {
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
    let addr = listener.local_addr().expect("addr");

    let server = tokio::spawn(async move {
        let (mut s1, _) = listener.accept().await.expect("accept");
        let (_, body) = read_http_request(&mut s1).await;
        let payload: Value = serde_json::from_str(&body).expect("json");
        assert_eq!(payload["stream"], true);
        assert_eq!(payload["options"]["num_ctx"], 4096);
        let img_b64 = payload["messages"][0]["images"][0]
            .as_str()
            .expect("image b64");
        let img_bytes = STANDARD.decode(img_b64).expect("decode");
        let decoded = image::load_from_memory(&img_bytes).expect("load");
        assert_eq!(decoded.width(), 768);
        assert_eq!(decoded.height(), 432);

        let ndjson = concat!(
            "{\"model\":\"qwen3.5:4b\",\"message\":{\"role\":\"assistant\",\"content\":\"Save \"},\"done\":false}\n",
            "{\"model\":\"qwen3.5:4b\",\"message\":{\"role\":\"assistant\",\"content\":\"button\"},\"done\":true}\n"
        );
        write_http_response(&mut s1, "200 OK", "application/x-ndjson", ndjson).await;
    });

    let large_img =
        DynamicImage::ImageRgba8(RgbaImage::from_pixel(1920, 1080, Rgba([5, 10, 15, 255])));
    let mut png = Vec::new();
    large_img
        .write_to(&mut Cursor::new(&mut png), ImageFormat::Png)
        .expect("png");
    let data_url = format!("data:image/png;base64,{}", STANDARD.encode(&png));

    let ctx = ProviderContext::new(
        Client::new(),
        format!("http://{addr}"),
        None,
        Duration::from_secs(5),
    );
    let provider = OllamaProvider::new();
    let req = ChatRequest {
        messages: vec![json!({
            "role": "user",
            "content": [
                { "type": "text", "text": "What is this?" },
                { "type": "image_url", "image_url": { "url": data_url } }
            ]
        })],
        tools: vec![
            json!({ "type": "function", "function": { "name": "click", "parameters": {} } }),
        ],
        temperature: 0.0,
        is_vision: true,
        prefer_precision_model: false,
    };

    let chunks = Arc::new(Mutex::new(Vec::new()));
    let chunks_cb = Arc::clone(&chunks);
    let (msg, used) = provider
        .chat_completion_stream(
            &ctx,
            "qwen3.5:4b",
            &req,
            Arc::new(move |c| {
                if let Some(d) = c.delta_text {
                    chunks_cb.lock().unwrap().push(d);
                }
            }),
        )
        .await
        .expect("ollama stream");

    assert_eq!(used, "qwen3.5:4b");
    assert_eq!(msg.content.as_deref(), Some("Save button"));
    assert_eq!(*chunks.lock().unwrap(), vec!["Save ", "button"]);
    server.await.expect("server");
}

#[tokio::test]
async fn openrouter_sends_custom_referer_and_title_headers() {
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
    let addr = listener.local_addr().expect("addr");

    let server = tokio::spawn(async move {
        let (mut s1, _) = listener.accept().await.expect("accept");
        let (hdr, _) = read_http_request(&mut s1).await;
        let hdr_lower = hdr.to_ascii_lowercase();
        assert!(hdr_lower.contains("http-referer: https://custom.airnxy.app"));
        assert!(hdr_lower.contains("x-title: custom-airnxy-title"));
        assert!(hdr_lower.contains("authorization: bearer or-test-key"));

        write_http_response(
            &mut s1,
            "200 OK",
            "application/json",
            r#"{"model":"openrouter/free","choices":[{"message":{"content":"OR ok","tool_calls":[]}}]}"#,
        )
        .await;
    });

    let mut cfg = PersistedProvidersFile::default();
    for p in &mut cfg.providers {
        p.enabled = p.id == ProviderKind::Openrouter;
        if p.id == ProviderKind::Openrouter {
            p.base_url = format!("http://{addr}");
            p.http_referer = Some("https://custom.airnxy.app".to_string());
            p.x_title = Some("Custom-Airnxy-Title".to_string());
            p.priority = 0;
        }
    }

    let store = Arc::new(InMemorySecretStore::new());
    store
        .save_secret("openrouter", &RedactedSecret::new("or-test-key"))
        .expect("save");
    let reg = ProviderRegistry::with_config_and_store(cfg, store).expect("reg");

    let resp = reg
        .chat(ChatRequest {
            messages: vec![json!({ "role": "user", "content": "Hi" })],
            tools: vec![],
            temperature: 0.0,
            is_vision: false,
            prefer_precision_model: false,
        })
        .await
        .expect("chat");

    assert_eq!(resp.provider_used, ProviderKind::Openrouter);
    assert_eq!(resp.message.content.as_deref(), Some("OR ok"));
    server.await.expect("server");
}

#[tokio::test]
async fn copilot_supports_custom_openai_compatible_proxy_base_url() {
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
    let addr = listener.local_addr().expect("addr");

    let server = tokio::spawn(async move {
        let (mut s1, _) = listener.accept().await.expect("accept");
        let (hdr, _) = read_http_request(&mut s1).await;
        assert!(hdr.starts_with("POST /chat/completions "));
        assert!(hdr
            .to_ascii_lowercase()
            .contains("authorization: bearer gh-proxy-tok"));
        write_http_response(
            &mut s1,
            "200 OK",
            "application/json",
            r#"{"model":"gpt-4o","choices":[{"message":{"content":"Proxy OK","tool_calls":[]}}]}"#,
        )
        .await;
    });

    let mut cfg = PersistedProvidersFile::default();
    for p in &mut cfg.providers {
        p.enabled = p.id == ProviderKind::GithubCopilot;
        if p.id == ProviderKind::GithubCopilot {
            p.base_url = format!("http://{addr}");
            p.priority = 0;
        }
    }

    let store = Arc::new(InMemorySecretStore::new());
    store
        .save_secret("github_copilot", &RedactedSecret::new("gh-proxy-tok"))
        .expect("save");
    let reg = ProviderRegistry::with_config_and_store(cfg, store).expect("reg");

    let resp = reg
        .chat(ChatRequest {
            messages: vec![json!({ "role": "user", "content": "Hello" })],
            tools: vec![],
            temperature: 0.0,
            is_vision: false,
            prefer_precision_model: false,
        })
        .await
        .expect("chat");

    assert_eq!(resp.provider_used, ProviderKind::GithubCopilot);
    assert_eq!(resp.message.content.as_deref(), Some("Proxy OK"));
    server.await.expect("server");
}

#[tokio::test]
async fn failover_on_429_5xx_timeout_and_connection_refused() {
    // 1. Primary returns 429 (with max_retries = 1 -> 2 attempts), secondary succeeds.
    let l1 = TcpListener::bind("127.0.0.1:0").await.expect("bind l1");
    let a1 = l1.local_addr().unwrap();
    let l2 = TcpListener::bind("127.0.0.1:0").await.expect("bind l2");
    let a2 = l2.local_addr().unwrap();

    let s1 = tokio::spawn(async move {
        for _ in 0..2 {
            let (mut sock, _) = l1.accept().await.unwrap();
            let _ = read_http_request(&mut sock).await;
            write_http_response(
                &mut sock,
                "429 Too Many Requests",
                "text/plain",
                "rate limit",
            )
            .await;
        }
    });
    let s2 = tokio::spawn(async move {
        let (mut sock, _) = l2.accept().await.unwrap();
        let _ = read_http_request(&mut sock).await;
        write_http_response(
            &mut sock,
            "200 OK",
            "application/json",
            r#"{"model":"openrouter/free","choices":[{"message":{"content":"Recovered 429","tool_calls":[]}}]}"#,
        )
        .await;
    });

    let mut cfg = PersistedProvidersFile {
        providers: vec![
            ProviderConfig {
                enabled: true,
                priority: 0,
                base_url: format!("http://{a1}/v1"),
                ..ProviderConfig::default_for(ProviderKind::ColabTunnel, 0)
            },
            ProviderConfig {
                enabled: true,
                priority: 1,
                base_url: format!("http://{a2}"),
                ..ProviderConfig::default_for(ProviderKind::Openrouter, 1)
            },
        ],
        allow_paid_fallback: true,
        auto_failover: true,
        request_timeout_secs: 3,
        max_retries: 1,
    };
    let store: Arc<dyn SecretStore> = Arc::new(InMemorySecretStore::new());
    store
        .save_secret("openrouter", &RedactedSecret::new("or-key"))
        .unwrap();

    let reg = ProviderRegistry::with_config_and_store(cfg.clone(), Arc::clone(&store)).unwrap();
    let resp = reg
        .chat(ChatRequest {
            messages: vec![json!({ "role": "user", "content": "Test" })],
            tools: vec![],
            temperature: 0.0,
            is_vision: false,
            prefer_precision_model: false,
        })
        .await
        .expect("failover 429");

    assert_eq!(resp.provider_used, ProviderKind::Openrouter);
    assert_eq!(resp.message.content.as_deref(), Some("Recovered 429"));
    assert!(resp.fallback_notice.is_some());
    let notice = resp.failover_notice.expect("failover notice");
    assert_eq!(notice.from_provider, ProviderKind::ColabTunnel);
    assert_eq!(notice.to_provider, ProviderKind::Openrouter);
    assert!(notice.reason.contains("429"));
    s1.await.unwrap();
    s2.await.unwrap();

    // 2. Primary returns 503, secondary succeeds.
    let l3 = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let a3 = l3.local_addr().unwrap();
    let l4 = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let a4 = l4.local_addr().unwrap();
    let s3 = tokio::spawn(async move {
        let (mut sock, _) = l3.accept().await.unwrap();
        let _ = read_http_request(&mut sock).await;
        write_http_response(&mut sock, "503 Service Unavailable", "text/plain", "down").await;
    });
    let s4 = tokio::spawn(async move {
        let (mut sock, _) = l4.accept().await.unwrap();
        let _ = read_http_request(&mut sock).await;
        write_http_response(
            &mut sock,
            "200 OK",
            "application/json",
            r#"{"model":"openrouter/free","choices":[{"message":{"content":"Recovered 503","tool_calls":[]}}]}"#,
        )
        .await;
    });
    cfg.max_retries = 0;
    cfg.providers[0].base_url = format!("http://{a3}/v1");
    cfg.providers[1].base_url = format!("http://{a4}");
    let reg503 = ProviderRegistry::with_config_and_store(cfg.clone(), Arc::clone(&store)).unwrap();
    let resp503 = reg503
        .chat(ChatRequest {
            messages: vec![json!({ "role": "user", "content": "Test" })],
            tools: vec![],
            temperature: 0.0,
            is_vision: false,
            prefer_precision_model: false,
        })
        .await
        .expect("failover 503");
    assert_eq!(resp503.message.content.as_deref(), Some("Recovered 503"));
    s3.await.unwrap();
    s4.await.unwrap();

    // 3. Primary times out (sleeps > 3s), secondary succeeds.
    let l5 = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let a5 = l5.local_addr().unwrap();
    let l6 = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let a6 = l6.local_addr().unwrap();
    let s5 = tokio::spawn(async move {
        let (mut sock, _) = l5.accept().await.unwrap();
        let _ = read_http_request(&mut sock).await;
        tokio::time::sleep(Duration::from_secs(4)).await;
    });
    let s6 = tokio::spawn(async move {
        let (mut sock, _) = l6.accept().await.unwrap();
        let _ = read_http_request(&mut sock).await;
        write_http_response(
            &mut sock,
            "200 OK",
            "application/json",
            r#"{"model":"openrouter/free","choices":[{"message":{"content":"Recovered Timeout","tool_calls":[]}}]}"#,
        )
        .await;
    });
    cfg.providers[0].base_url = format!("http://{a5}/v1");
    cfg.providers[1].base_url = format!("http://{a6}");
    let reg_to = ProviderRegistry::with_config_and_store(cfg.clone(), Arc::clone(&store)).unwrap();
    let resp_to = reg_to
        .chat(ChatRequest {
            messages: vec![json!({ "role": "user", "content": "Test" })],
            tools: vec![],
            temperature: 0.0,
            is_vision: false,
            prefer_precision_model: false,
        })
        .await
        .expect("failover timeout");
    assert_eq!(
        resp_to.message.content.as_deref(),
        Some("Recovered Timeout")
    );
    assert!(resp_to.failover_notice.unwrap().reason.contains("timeout"));
    s5.abort();
    s6.await.unwrap();

    // 4. Connection refused on closed port -> immediate failover to secondary.
    let closed_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let closed_addr = closed_listener.local_addr().unwrap();
    drop(closed_listener);

    let l7 = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let a7 = l7.local_addr().unwrap();
    let s7 = tokio::spawn(async move {
        let (mut sock, _) = l7.accept().await.unwrap();
        let _ = read_http_request(&mut sock).await;
        write_http_response(
            &mut sock,
            "200 OK",
            "application/json",
            r#"{"model":"openrouter/free","choices":[{"message":{"content":"Recovered Conn","tool_calls":[]}}]}"#,
        )
        .await;
    });
    cfg.providers[0].base_url = format!("http://{closed_addr}/v1");
    cfg.providers[1].base_url = format!("http://{a7}");
    let reg_conn = ProviderRegistry::with_config_and_store(cfg, store).unwrap();
    let resp_conn = reg_conn
        .chat(ChatRequest {
            messages: vec![json!({ "role": "user", "content": "Test" })],
            tools: vec![],
            temperature: 0.0,
            is_vision: false,
            prefer_precision_model: false,
        })
        .await
        .expect("failover conn refused");
    assert_eq!(resp_conn.message.content.as_deref(), Some("Recovered Conn"));
    let metrics = reg_conn.metrics();
    assert!(metrics.contains_key(&ProviderKind::Openrouter));
    s7.await.unwrap();
}

#[tokio::test]
async fn opencode_local_redacts_password_in_http_error_bodies() {
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
    let addr = listener.local_addr().expect("addr");
    let secret_pw = "oc-super-secret-pass-987";

    let server = tokio::spawn(async move {
        // 1. /session returns 401 echoing password
        let (mut s1, _) = listener.accept().await.expect("accept 1");
        let _ = read_http_request(&mut s1).await;
        write_http_response(
            &mut s1,
            "401 Unauthorized",
            "text/plain",
            "Bad password oc-super-secret-pass-987",
        )
        .await;

        // 2. /session succeeds, /message returns 500 echoing password
        let (mut s2, _) = listener.accept().await.expect("accept 2");
        let _ = read_http_request(&mut s2).await;
        write_http_response(&mut s2, "200 OK", "application/json", r#"{"id":"sess_1"}"#).await;

        let (mut s3, _) = listener.accept().await.expect("accept 3");
        let _ = read_http_request(&mut s3).await;
        write_http_response(
            &mut s3,
            "500 Internal Server Error",
            "text/plain",
            "Upstream failure with oc-super-secret-pass-987",
        )
        .await;
    });

    let client = Client::new();
    let base = format!("http://{addr}");
    let msgs = vec![json!({ "role": "user", "content": "Hello" })];

    let err1 = crate::opencode_local::chat_completions(
        &client,
        &base,
        Some("opencode"),
        Some(secret_pw),
        "google/gemini-2.5-flash",
        &msgs,
        &[],
    )
    .await
    .expect_err("should fail 401");
    assert!(!err1.reason().contains(secret_pw));
    assert!(err1.reason().contains("[REDACTED]"));

    let err2 = crate::opencode_local::chat_completions(
        &client,
        &base,
        Some("opencode"),
        Some(secret_pw),
        "google/gemini-2.5-flash",
        &msgs,
        &[],
    )
    .await
    .expect_err("should fail 500");
    assert!(!err2.reason().contains(secret_pw));
    assert!(err2.reason().contains("[REDACTED]"));

    server.await.expect("server");
}

#[tokio::test]
async fn copilot_redacts_token_in_http_error_bodies() {
    let token = "ghu_secret_copilot_token_xyz";
    let tok_secret = RedactedSecret::new(token);
    let err = crate::openai_compat::classify_http_status(
        ProviderKind::GithubCopilot,
        "gpt-4o",
        502,
        0,
        "upstream rejected ghu_secret_copilot_token_xyz",
        Some(&tok_secret),
    );
    assert!(!err.reason().contains(token));
    assert!(err.reason().contains("[REDACTED]"));

    // Also test CopilotClient end-to-end via custom proxy error response echoing the token.
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
    let addr = listener.local_addr().expect("addr");
    let server = tokio::spawn(async move {
        let (mut sock, _) = listener.accept().await.expect("accept");
        let _ = read_http_request(&mut sock).await;
        write_http_response(
            &mut sock,
            "403 Forbidden",
            "text/plain",
            "Denied token ghu_secret_copilot_token_xyz",
        )
        .await;
    });

    let store: Arc<dyn SecretStore> = Arc::new(InMemorySecretStore::new());
    let copilot = crate::copilot::CopilotClient::with_secret_store(Client::new(), store);
    let ctx = ProviderContext::new(
        Client::new(),
        format!("http://{addr}"),
        Some(tok_secret),
        Duration::from_secs(5),
    );
    let req = ChatRequest {
        messages: vec![json!({ "role": "user", "content": "Hi" })],
        tools: vec![],
        temperature: 0.0,
        is_vision: false,
        prefer_precision_model: false,
    };
    let proxy_err = copilot
        .chat_completion(&ctx, "gpt-4o", &req)
        .await
        .expect_err("should fail 403");
    assert!(!proxy_err.reason().contains(token));
    assert!(proxy_err.reason().contains("[REDACTED]"));

    server.await.expect("server");
}
