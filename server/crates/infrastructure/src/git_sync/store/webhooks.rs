// SPDX-License-Identifier: AGPL-3.0-or-later
//! [`GitSyncWebhookStore`] implementation for [`SqlxGitSyncStore`].

use sqlx::Row;
use uuid::Uuid;

use myoxus_application::git_sync::{
  GitSyncWebhookDelivery, GitSyncWebhookDeliveryAdmission, GitSyncWebhookStore, GitSyncWebhookStoreError,
};

use super::SqlxGitSyncStore;

#[async_trait::async_trait]
impl GitSyncWebhookStore for SqlxGitSyncStore {
  async fn record_delivery(
    &self,
    profile_id: Uuid,
    delivery: &GitSyncWebhookDelivery,
    accepted: bool,
    run_id: Option<Uuid>,
    rejection_reason: Option<&str>,
  ) -> Result<GitSyncWebhookDeliveryAdmission, GitSyncWebhookStoreError> {
    let inserted_id = sqlx::query_scalar::<_, Uuid>(
      r#"
      INSERT INTO git_sync_webhook_deliveries
        (profile_id, dedupe_key, delivery_id, payload_hash, provider, event_name,
         ref_name, accepted, run_id, rejection_reason)
      VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10)
      ON CONFLICT (profile_id, dedupe_key) DO NOTHING
      RETURNING id
      "#,
    )
    .bind(profile_id)
    .bind(&delivery.dedupe_key)
    .bind(&delivery.delivery_id)
    .bind(&delivery.payload_hash)
    .bind(&delivery.provider)
    .bind(&delivery.event_name)
    .bind(&delivery.ref_name)
    .bind(accepted)
    .bind(run_id)
    .bind(rejection_reason)
    .fetch_optional(&self.pool)
    .await
    .map_err(|error| GitSyncWebhookStoreError::Storage(error.to_string()))?;
    if inserted_id.is_some() {
      return Ok(GitSyncWebhookDeliveryAdmission::Inserted);
    }

    let row = sqlx::query(
      r#"
      SELECT accepted, run_id, rejection_reason
      FROM git_sync_webhook_deliveries
      WHERE profile_id = $1 AND dedupe_key = $2
      "#,
    )
    .bind(profile_id)
    .bind(&delivery.dedupe_key)
    .fetch_one(&self.pool)
    .await
    .map_err(|error| GitSyncWebhookStoreError::Storage(error.to_string()))?;
    Ok(GitSyncWebhookDeliveryAdmission::Duplicate {
      accepted: row.get("accepted"),
      run_id: row.get("run_id"),
      rejection_reason: row.get("rejection_reason"),
    })
  }

  async fn resolve_delivery(
    &self,
    profile_id: Uuid,
    dedupe_key: &str,
    accepted: bool,
    run_id: Option<Uuid>,
    rejection_reason: Option<&str>,
  ) -> Result<(), GitSyncWebhookStoreError> {
    sqlx::query(
      r#"
      UPDATE git_sync_webhook_deliveries
      SET accepted = $3,
          run_id = $4,
          rejection_reason = $5
      WHERE profile_id = $1 AND dedupe_key = $2
      "#,
    )
    .bind(profile_id)
    .bind(dedupe_key)
    .bind(accepted)
    .bind(run_id)
    .bind(rejection_reason)
    .execute(&self.pool)
    .await
    .map_err(|error| GitSyncWebhookStoreError::Storage(error.to_string()))?;
    Ok(())
  }
}
