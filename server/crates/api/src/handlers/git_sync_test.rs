// SPDX-License-Identifier: AGPL-3.0-or-later

use super::*;

#[test]
fn webhook_signature_verifier_requires_timestamped_hmac() {
  let secret = "test-secret";
  let timestamp = 1_770_000_000;
  let body = br#"{"ref":"refs/heads/main"}"#;
  let mut mac = HmacSha256::new_from_slice(secret.as_bytes()).unwrap();
  mac.update(timestamp.to_string().as_bytes());
  mac.update(b".");
  mac.update(body);
  let signature = format!("sha256={}", hex::encode(mac.finalize().into_bytes()));

  assert!(verify_webhook_signature(secret, timestamp, body, &signature));
  assert!(!verify_webhook_signature(secret, timestamp + 1, body, &signature));
  assert!(!verify_webhook_signature(
    secret,
    timestamp,
    br#"{"ref":"tampered"}"#,
    &signature
  ));
  assert!(!verify_webhook_signature(secret, timestamp, body, "bad-format"));
}
