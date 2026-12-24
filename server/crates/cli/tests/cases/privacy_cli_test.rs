// SPDX-License-Identifier: AGPL-3.0-or-later
//! Integration coverage for `myoxus-cli privacy export-user` (GDPR Art. 15)
//! and `myoxus-cli privacy erase-user` (GDPR Art. 17).

use crate::support;

use std::fs;
use std::path::Path;
use std::process::Output;

use anyhow::{Context, Result, ensure};
use serde_json::Value;
use sha2::{Digest, Sha256};
use sqlx::{PgPool, postgres::PgPoolOptions};
use support::database_url;
use uuid::Uuid;

const DEFAULT_REDIS_URL: &str = "redis://localhost:6380";

fn redis_url() -> String {
  std::env::var("TEST_REDIS_URL").unwrap_or_else(|_| DEFAULT_REDIS_URL.to_string())
}

fn run_privacy_cli(args: &[&str], redis_ns: &str, storage_dir: &Path) -> Result<Output> {
  let mut cmd = support::cli_command();
  cmd
    .env("RUN_MODE", "development")
    .env("MYOXUS__DATABASE__URL", database_url())
    .env("MYOXUS__REDIS__URL", redis_url())
    .env("MYOXUS__REDIS__NAMESPACE", redis_ns)
    .env("MYOXUS__SERVER__ORIGIN", "https://cli-test.myoxus.invalid")
    .env("MYOXUS__STORAGE__BACKEND", "local")
    .env("MYOXUS__STORAGE__ROOT", storage_dir)
    .env("RUST_LOG", "warn")
    .args(args);
  cmd.output().context("spawn myoxus-cli privacy")
}

#[tokio::test]
async fn privacy_cli_export_and_erase_enforce_redaction_permissions_preflight_anonymization_and_avatar_cleanup() {
  let pool = PgPoolOptions::new()
    .max_connections(3)
    .connect(&database_url())
    .await
    .expect("connect isolated test DB");
  myoxus_infrastructure::migrations::run(&pool)
    .await
    .expect("run migrations");

  let tag = Uuid::new_v4().simple().to_string();
  let redis_ns = format!("privacy-cli-{tag}");
  let temp = tempfile::tempdir().expect("create temp dir");
  let storage_dir = temp.path().join("storage");
  fs::create_dir_all(storage_dir.join("avatars")).expect("create avatars dir");
  let export_dir = temp.path().join("export");

  let subject_id = Uuid::new_v4();
  let collaborator_id = Uuid::new_v4();
  let shared_ws_id = Uuid::new_v4();
  let personal_ws_id = Uuid::new_v4();
  let doc_id = Uuid::new_v4();
  let comment_id = Uuid::new_v4();
  let session_id = Uuid::new_v4();
  let connected_id = Uuid::new_v4();
  let passkey_id = Uuid::new_v4();
  let notif_id = Uuid::new_v4();
  let copilot_session_id = Uuid::new_v4();
  let calendar_account_id = Uuid::new_v4();
  let telemetry_event_uuid = Uuid::new_v4();
  let audit_id = Uuid::new_v4();

  let email = format!("privacy-{tag}@example.invalid");
  let collab_email = format!("collab-{tag}@example.invalid");
  let password_hash = format!("$argon2id$v=19$m=19456,t=2,p=1$fakehash{tag}");
  let avatar_key = format!("avatar-{tag}.png");
  let avatar_file = storage_dir.join("avatars").join(&avatar_key);
  fs::write(&avatar_file, b"fake-png-avatar-bytes").expect("write avatar file");

  let secret_csrf = format!("csrf-secret-{tag}");
  let secret_oauth_access = format!("oauth-access-{tag}");
  let secret_oauth_refresh = format!("oauth-refresh-{tag}");
  let secret_totp_cipher = format!("totp-cipher-{tag}");
  let secret_recovery_hash = format!("rec-hash-{tag}");
  let secret_cal_cipher = format!("cal-cipher-{tag}");
  let secret_notif_leaf = format!("notif-secret-{tag}");

  // Seed subject, collaborator, shared & personal workspaces, and every GDPR Art. 15 domain.
  let seed_result: Result<()> = async {
    sqlx::query(
      "INSERT INTO users (id, email, name, password_hash, avatar_key, status, email_verified_at)
       VALUES ($1, $2, 'Original Subject Name', $3, $4, 'active', NOW()),
              ($5, $6, 'Collaborator User', NULL, NULL, 'active', NOW())",
    )
    .bind(subject_id)
    .bind(&email)
    .bind(&password_hash)
    .bind(&avatar_key)
    .bind(collaborator_id)
    .bind(&collab_email)
    .execute(&pool)
    .await?;

    sqlx::query("INSERT INTO user_preferences (user_id, values) VALUES ($1, $2)")
      .bind(subject_id)
      .bind(serde_json::json!({ "locale": "de", "api_key": "pref-secret-must-redact" }))
      .execute(&pool)
      .await?;

    sqlx::query(
      "INSERT INTO sessions (id, user_id, csrf_token, user_agent, ip_address, expires_at, refresh_after)
       VALUES ($1, $2, $3, 'MyoxusPrivacyTest/1.0', '203.0.113.42'::inet, NOW() + interval '1 day', NOW() + interval '12 hours')",
    )
    .bind(session_id)
    .bind(subject_id)
    .bind(&secret_csrf)
    .execute(&pool)
    .await?;

    sqlx::query(
      "INSERT INTO connected_accounts (id, user_id, provider, provider_account_id, provider_email, access_token, refresh_token)
       VALUES ($1, $2, 'oidc', $3, $4, $5, $6)",
    )
    .bind(connected_id)
    .bind(subject_id)
    .bind(format!("oidc-sub-{tag}"))
    .bind(&email)
    .bind(&secret_oauth_access)
    .bind(&secret_oauth_refresh)
    .execute(&pool)
    .await?;

    sqlx::query("INSERT INTO user_mfa_totp (user_id, encrypted_secret, enabled, confirmed_at) VALUES ($1, $2, TRUE, NOW())")
      .bind(subject_id)
      .bind(secret_totp_cipher.as_bytes())
      .execute(&pool)
      .await?;

    sqlx::query("INSERT INTO user_mfa_recovery_codes (id, user_id, code_hash) VALUES ($1, $2, $3)")
      .bind(Uuid::new_v4())
      .bind(subject_id)
      .bind(&secret_recovery_hash)
      .execute(&pool)
      .await?;

    sqlx::query(
      "INSERT INTO user_webauthn_credentials (id, user_id, credential_id, public_key_cose, sign_count, label)
       VALUES ($1, $2, $3, $4, 7, 'YubiKey 5')",
    )
    .bind(passkey_id)
    .bind(subject_id)
    .bind(format!("raw-cred-id-{tag}").as_bytes())
    .bind(format!("raw-cose-key-{tag}").as_bytes())
    .execute(&pool)
    .await?;

    sqlx::query(
      "INSERT INTO workspaces (id, name, owner_user_id, owner_principal_type, is_personal_workspace)
       VALUES ($1, $2, $3, 'user', FALSE),
              ($4, $5, $3, 'user', TRUE)",
    )
    .bind(shared_ws_id)
    .bind(format!("Shared WS {tag}"))
    .bind(subject_id)
    .bind(personal_ws_id)
    .bind(format!("Personal WS {tag}"))
    .execute(&pool)
    .await?;

    sqlx::query(
      "INSERT INTO workspace_memberships (workspace_id, user_id, role, status, joined_at)
       VALUES ($1, $2, 'Owner', 'Accepted', NOW()),
              ($1, $3, 'Collaborator', 'Accepted', NOW()),
              ($4, $2, 'Owner', 'Accepted', NOW())",
    )
    .bind(shared_ws_id)
    .bind(subject_id)
    .bind(collaborator_id)
    .bind(personal_ws_id)
    .execute(&pool)
    .await?;

    sqlx::query(
      "INSERT INTO docs (id, workspace_id, external_id, title, created_by, updated_by)
       VALUES ($1, $2, $3, 'Privacy Authored Doc', $4, $4)",
    )
    .bind(doc_id)
    .bind(shared_ws_id)
    .bind(format!("privacy-doc-{tag}"))
    .bind(subject_id)
    .execute(&pool)
    .await?;

    sqlx::query(
      "INSERT INTO comments (id, workspace_id, doc_id, author_id, body) VALUES ($1, $2, $3, $4, '{\"text\":\"comment body\"}'::jsonb)",
    )
    .bind(comment_id)
    .bind(shared_ws_id)
    .bind(doc_id)
    .bind(subject_id)
    .execute(&pool)
    .await?;

    sqlx::query(
      "INSERT INTO notifications (id, user_id, notification_type, notification_level, payload)
       VALUES ($1, $2, 'mention', 'info', $3)",
    )
    .bind(notif_id)
    .bind(subject_id)
    .bind(serde_json::json!({ "token": secret_notif_leaf, "doc": doc_id.to_string() }))
    .execute(&pool)
    .await?;

    sqlx::query("INSERT INTO copilot_sessions (id, user_id, workspace_id, title, model) VALUES ($1, $2, $3, 'Privacy Chat', 'gpt-4o')")
      .bind(copilot_session_id)
      .bind(subject_id)
      .bind(shared_ws_id)
      .execute(&pool)
      .await?;

    sqlx::query(
      "INSERT INTO calendar_accounts (id, user_id, provider, remote_account_id, access_token_ciphertext)
       VALUES ($1, $2, 'caldav', 'cal-remote-1', $3)",
    )
    .bind(calendar_account_id)
    .bind(subject_id)
    .bind(&secret_cal_cipher)
    .execute(&pool)
    .await?;

    sqlx::query(
      "INSERT INTO telemetry_events (event_id, event_name, category, user_id, client_id, session_id, schema_version, params, user_properties, context, client_timestamp)
       VALUES ($1, 'page.open', 'usage', $2, 'web-client', 'sess-1', 1, '{}'::jsonb, '{}'::jsonb, '{}'::jsonb, NOW())",
    )
    .bind(telemetry_event_uuid.to_string())
    .bind(subject_id)
    .execute(&pool)
    .await?;

    sqlx::query(
      "INSERT INTO admin_audit_log (id, event_key, category, actor_user_id, actor_kind, target_type, target_id, new_value)
       VALUES ($1, 'user.update', 'user', $2, 'user', 'user', $3, $4)",
    )
    .bind(audit_id)
    .bind(subject_id)
    .bind(subject_id.to_string())
    .bind(serde_json::json!({ "safe": "ok", "password": "must-not-leak-in-export" }))
    .execute(&pool)
    .await?;

    Ok(())
  }
  .await;

  let journey_result: Result<()> = match seed_result {
    Err(err) => Err(err),
    Ok(()) => async {
      // 1. GDPR Art. 15 export
      let export_str = export_dir.to_string_lossy().to_string();
      let export_out = run_privacy_cli(
        &["--json", "privacy", "export-user", &email, "--output", &export_str],
        &redis_ns,
        &storage_dir,
      )?;
      ensure!(
        export_out.status.success(),
        "privacy export-user failed: stderr={}",
        String::from_utf8_lossy(&export_out.stderr)
      );

      // Verify 0700 directory & 0600 files + SHA-256 manifest integrity.
      #[cfg(unix)]
      {
        use std::os::unix::fs::PermissionsExt;
        let dir_mode = fs::metadata(&export_dir)?.permissions().mode() & 0o777;
        ensure!(dir_mode == 0o700, "expected 0700 export dir, got {:o}", dir_mode);
        let manifest_mode = fs::metadata(export_dir.join("manifest.json"))?.permissions().mode() & 0o777;
        ensure!(manifest_mode == 0o600, "expected 0600 manifest, got {:o}", manifest_mode);
      }

      let manifest_raw = fs::read_to_string(export_dir.join("manifest.json"))?;
      let manifest: Value = serde_json::from_str(&manifest_raw)?;
      ensure!(manifest["subject_user_id"] == subject_id.to_string());
      let files = manifest["files"].as_array().context("manifest files")?;
      ensure!(files.len() == 12, "expected 12 exported section files, got {}", files.len());

      let mut combined_text = manifest_raw.clone();
      for entry in files {
        let rel = entry["path"].as_str().context("file path")?;
        let expected_sha = entry["sha256"].as_str().context("sha256")?;
        let full = export_dir.join(rel);
        #[cfg(unix)]
        {
          use std::os::unix::fs::PermissionsExt;
          let mode = fs::metadata(&full)?.permissions().mode() & 0o777;
          ensure!(mode == 0o600, "expected 0600 on {rel}, got {:o}", mode);
        }
        let raw_bytes = fs::read(&full)?;
        let actual_sha = hex::encode(Sha256::digest(&raw_bytes));
        ensure!(actual_sha == expected_sha, "SHA-256 mismatch for {rel}");
        combined_text.push_str(&String::from_utf8(raw_bytes)?);
      }

      // Verify ZERO secrets/hashes/tokens leaked anywhere in the archive.
      for forbidden in [
        &password_hash,
        &avatar_key,
        &secret_csrf,
        &secret_oauth_access,
        &secret_oauth_refresh,
        &secret_totp_cipher,
        &secret_recovery_hash,
        &secret_cal_cipher,
        &secret_notif_leaf,
        "pref-secret-must-redact",
        "must-not-leak-in-export",
        &format!("raw-cred-id-{tag}"),
        &format!("raw-cose-key-{tag}"),
      ] {
        ensure!(
          !combined_text.contains(forbidden),
          "secret material leaked into privacy export archive: {forbidden}"
        );
      }

      // Verify completeness of key exported records.
      let profile_json: Value = serde_json::from_str(&fs::read_to_string(export_dir.join("profile.json"))?)?;
      ensure!(profile_json["email"] == email && profile_json["has_password"] == true && profile_json["has_avatar"] == true);
      let mfa_json: Value = serde_json::from_str(&fs::read_to_string(export_dir.join("mfa_passkeys.json"))?)?;
      ensure!(mfa_json["totp"]["enabled"] == true && mfa_json["totp"]["recovery_codes_remaining"] == 1);
      ensure!(mfa_json["passkeys"][0]["label"] == "YubiKey 5");
      let memberships_json: Value = serde_json::from_str(&fs::read_to_string(export_dir.join("memberships.json"))?)?;
      ensure!(memberships_json["workspaces"].as_array().context("ws")?.len() == 2);
      let telemetry_json: Value = serde_json::from_str(&fs::read_to_string(export_dir.join("telemetry.json"))?)?;
      ensure!(telemetry_json.as_array().context("telemetry")?.len() == 1);
      let audit_json: Value = serde_json::from_str(&fs::read_to_string(export_dir.join("audit_references.json"))?)?;
      ensure!(audit_json.as_array().context("audit")?.len() >= 1);

      // 2. GDPR Art. 17 pre-flight refusal: without --confirm fails.
      let no_confirm = run_privacy_cli(&["privacy", "erase-user", &email], &redis_ns, &storage_dir)?;
      ensure!(!no_confirm.status.success(), "erase-user without --confirm must fail");

      // 3. GDPR Art. 17 shared-workspace ownership pre-flight refusal.
      let blocked_shared = run_privacy_cli(
        &["privacy", "erase-user", &email, "--confirm", "--anonymize-name", "Deleted Subject"],
        &redis_ns,
        &storage_dir,
      )?;
      ensure!(
        !blocked_shared.status.success(),
        "erase-user must refuse while user owns shared workspaces without --transfer-shared-to-system"
      );
      ensure!(
        String::from_utf8_lossy(&blocked_shared.stderr).contains("shared workspace"),
        "expected shared workspace pre-flight message, got: {}",
        String::from_utf8_lossy(&blocked_shared.stderr)
      );
      ensure!(avatar_file.exists(), "avatar file must remain untouched after refused erasure");

      // 4. GDPR Art. 17 erase with --confirm --anonymize-name --transfer-shared-to-system.
      let erased = run_privacy_cli(
        &[
          "--json",
          "privacy",
          "erase-user",
          &email,
          "--confirm",
          "--anonymize-name",
          "Deleted Subject",
          "--transfer-shared-to-system",
        ],
        &redis_ns,
        &storage_dir,
      )?;
      let erase_stdout = String::from_utf8_lossy(&erased.stdout);
      let erase_stderr = String::from_utf8_lossy(&erased.stderr);
      ensure!(
        erased.status.success(),
        "privacy erase-user failed: stdout={erase_stdout} stderr={erase_stderr}"
      );
      ensure!(
        !erase_stdout.contains(&avatar_key) && !erase_stderr.contains(&avatar_key),
        "avatar_key must never appear in CLI output"
      );
      let erase_json: Value = serde_json::from_str(&erase_stdout)?;
      ensure!(erase_json["retained_name"] == "Deleted Subject");
      ensure!(erase_json["transferred_shared_workspaces"] == 1);
      ensure!(erase_json["avatar_deleted"] == true);

      // Verify post-erasure DB state + users_preserve_deleted_identity immutability + avatar deletion.
      ensure!(!avatar_file.exists(), "avatar storage object must be deleted post-commit");

      let user_row: (String, String, Option<String>, Option<String>, Option<String>) = sqlx::query_as(
        "SELECT status, email, name, password_hash, avatar_key FROM users WHERE id = $1",
      )
      .bind(subject_id)
      .fetch_one(&pool)
      .await?;
      ensure!(user_row.0 == "deleted");
      ensure!(user_row.1 == format!("deleted:{subject_id}"));
      ensure!(user_row.2.as_deref() == Some("Deleted Subject"));
      ensure!(user_row.3.is_none() && user_row.4.is_none());

      // Verify users_preserve_deleted_identity trigger locks the anonymized terminal identity.
      let tamper = sqlx::query("UPDATE users SET name = 'Tampered' WHERE id = $1")
        .bind(subject_id)
        .execute(&pool)
        .await;
      ensure!(
        tamper.is_err(),
        "users_preserve_deleted_identity must reject mutations after terminal deletion"
      );

      let ws_owner: (Option<Uuid>, String) =
        sqlx::query_as("SELECT owner_user_id, owner_principal_type::text FROM workspaces WHERE id = $1")
          .bind(shared_ws_id)
          .fetch_one(&pool)
          .await?;
      ensure!(ws_owner.0.is_none() && ws_owner.1 == "system");

      let residual_counts: (i64, i64, i64, i64, i64, i64) = sqlx::query_as(
        "SELECT
           (SELECT count(*) FROM sessions WHERE user_id = $1),
           (SELECT count(*) FROM user_mfa_totp WHERE user_id = $1),
           (SELECT count(*) FROM user_webauthn_credentials WHERE user_id = $1),
           (SELECT count(*) FROM telemetry_events WHERE user_id = $1),
           (SELECT count(*) FROM calendar_accounts WHERE user_id = $1),
           (SELECT count(*) FROM workspaces WHERE id = $2)",
      )
      .bind(subject_id)
      .bind(personal_ws_id)
      .fetch_one(&pool)
      .await?;
      ensure!(
        residual_counts == (0, 0, 0, 0, 0, 0),
        "expected all personal credentials, telemetry, and sole-owner workspace removed, got {residual_counts:?}"
      );

      // Verify avatar_key never leaked into admin_audit_log.
      let avatar_audit_leaks: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM admin_audit_log WHERE target_id = $1 AND (old_value::text LIKE $2 OR new_value::text LIKE $2 OR metadata::text LIKE $2)",
      )
      .bind(subject_id.to_string())
      .bind(format!("%{avatar_key}%"))
      .fetch_one(&pool)
      .await?;
      ensure!(avatar_audit_leaks == 0, "avatar_key leaked into admin_audit_log");

      Ok(())
    }
    .await,
  };

  // Cleanup all test rows regardless of outcome.
  cleanup_privacy_fixture(
    &pool,
    subject_id,
    collaborator_id,
    shared_ws_id,
    personal_ws_id,
    audit_id,
  )
  .await;

  journey_result.expect("privacy CLI integration journey");
}

async fn cleanup_privacy_fixture(
  pool: &PgPool,
  subject_id: Uuid,
  collaborator_id: Uuid,
  shared_ws_id: Uuid,
  personal_ws_id: Uuid,
  audit_id: Uuid,
) {
  sqlx::query("DELETE FROM admin_audit_log WHERE id = $1 OR actor_user_id = $2 OR target_id = $3")
    .bind(audit_id)
    .bind(subject_id)
    .bind(subject_id.to_string())
    .execute(pool)
    .await
    .expect("cleanup privacy audit rows");
  sqlx::query("DELETE FROM telemetry_events WHERE user_id = $1")
    .bind(subject_id)
    .execute(pool)
    .await
    .expect("cleanup privacy telemetry");
  sqlx::query("DELETE FROM workspaces WHERE id = ANY($1)")
    .bind(vec![shared_ws_id, personal_ws_id])
    .execute(pool)
    .await
    .expect("cleanup privacy workspaces");
  sqlx::query("DELETE FROM users WHERE id = ANY($1)")
    .bind(vec![subject_id, collaborator_id])
    .execute(pool)
    .await
    .expect("cleanup privacy users");
}
