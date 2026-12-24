// SPDX-License-Identifier: AGPL-3.0-or-later

use hmac::{Hmac, KeyInit, Mac};

type HmacSha256 = Hmac<sha2::Sha256>;

use std::sync::{Arc, Mutex};

use myoxus_application::workspace_automation::webhook::{
  WorkspaceAutomationWebhookPayload, WorkspaceAutomationWebhookPort, WorkspaceAutomationWebhookRequest,
};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;

use super::ReqwestWorkspaceAutomationWebhookClient;

#[tokio::test]
async fn workspace_automation_webhook_single_attempt_and_signs_delivery() {
  let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind webhook stub");
  let url = format!("http://{}", listener.local_addr().expect("stub addr"));
  let seen = Arc::new(Mutex::new(Vec::<(String, Vec<u8>)>::new()));
  let server_seen = seen.clone();
  let server = tokio::spawn(async move {
    {
      let (mut socket, _) = listener.accept().await.expect("accept webhook request");
      let mut buffer = Vec::new();
      let mut chunk = [0u8; 1024];
      let header_end = loop {
        let read = socket.read(&mut chunk).await.expect("read request");
        assert!(read > 0, "client closed before headers");
        buffer.extend_from_slice(&chunk[..read]);
        if let Some(pos) = buffer.windows(4).position(|window| window == b"\r\n\r\n") {
          break pos + 4;
        }
      };
      let headers = String::from_utf8_lossy(&buffer[..header_end]).to_string();
      let content_length = headers
        .lines()
        .find_map(|line| {
          line
            .strip_prefix("content-length:")
            .or_else(|| line.strip_prefix("Content-Length:"))
            .and_then(|raw| raw.trim().parse::<usize>().ok())
        })
        .expect("content length header");
      while buffer.len() < header_end + content_length {
        let read = socket.read(&mut chunk).await.expect("read body");
        assert!(read > 0, "client closed before body");
        buffer.extend_from_slice(&chunk[..read]);
      }
      let body = buffer[header_end..header_end + content_length].to_vec();
      server_seen.lock().expect("seen lock").push((headers, body));
      let response = "HTTP/1.1 204 No Content\r\nContent-Length: 0\r\n\r\n";
      socket.write_all(response.as_bytes()).await.expect("write response");
    }
  });

  let client = ReqwestWorkspaceAutomationWebhookClient::new_with_loopback_for_tests(None)
    .expect("build loopback test webhook client");
  let response = client
    .deliver(
      WorkspaceAutomationWebhookRequest::new(
        url,
        WorkspaceAutomationWebhookPayload {
          workspace_id: "workspace".into(),
          automation_id: "automation".into(),
          run_id: "run".into(),
          action_id: "action".into(),
          trigger_type: "row_created".into(),
          event: serde_json::json!({ "rowId": "row" }),
        },
        Some("automation-webhook-secret".into()),
        2,
      )
      .expect("prepare signed webhook"),
    )
    .await
    .expect("webhook succeeds in one attempt");
  server.await.expect("server task");

  assert_eq!(response.status, 204);
  let seen = seen.lock().expect("seen lock");
  assert_eq!(seen.len(), 1);
  let (headers, body) = seen.last().expect("single request");
  let timestamp = headers
    .lines()
    .find_map(|line| line.strip_prefix("x-myoxus-timestamp:"))
    .expect("timestamp header")
    .trim()
    .parse::<i64>()
    .expect("timestamp value");
  let signature = headers
    .lines()
    .find_map(|line| line.strip_prefix("x-myoxus-signature:"))
    .expect("signature header")
    .trim();
  assert_eq!(signature, sign_webhook("automation-webhook-secret", timestamp, body));
}

#[tokio::test]
async fn workspace_automation_webhook_ssrf_safe_blocks_loopback_private_and_metadata_targets() {
  let client = ReqwestWorkspaceAutomationWebhookClient::new_ssrf_safe(None).expect("build ssrf-safe webhook client");
  for blocked_url in [
    "http://127.0.0.1:6379/",
    "http://169.254.169.254/latest/meta-data/",
    "https://10.0.0.1/internal",
    "https://localhost/admin",
    "https://[::ffff:127.0.0.1]/secret",
  ] {
    let err = client
      .deliver(
        WorkspaceAutomationWebhookRequest::new(
          blocked_url.to_string(),
          WorkspaceAutomationWebhookPayload {
            workspace_id: "workspace".into(),
            automation_id: "automation".into(),
            run_id: "run".into(),
            action_id: "action".into(),
            trigger_type: "row_created".into(),
            event: serde_json::json!({ "rowId": "row" }),
          },
          None,
          2,
        )
        .expect("prepare blocked webhook"),
      )
      .await
      .expect_err("SSRF-safe webhook client must reject non-public target");
    assert!(
      err.message.contains("SSRF"),
      "expected SSRF policy rejection for {blocked_url}, got: {}",
      err.message
    );
  }
}

fn sign_webhook(secret: &str, timestamp: i64, body: &[u8]) -> String {
  let mut mac = HmacSha256::new_from_slice(secret.as_bytes()).expect("HMAC accepts any key size");
  mac.update(timestamp.to_string().as_bytes());
  mac.update(b".");
  mac.update(body);
  format!("sha256={}", hex::encode(mac.finalize().into_bytes()))
}
