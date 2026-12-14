// SPDX-License-Identifier: AGPL-3.0-or-later

use super::*;

#[tokio::test]
async fn first_admin_creation_invalidates_a_primed_uninitialized_server_config() {
  let state = ApiState::new(crate::config::AppConfig::load().expect("test config"));
  state
    .query_cache
    .server_config
    .insert("global".to_string(), serde_json::json!({ "initialized": false }))
    .await;

  create_admin_user(
    State(state.clone()),
    Json(CreateAdminUserRequest {
      email: "first-admin@example.test".to_string(),
      name: "First Admin".to_string(),
      password: Some("correct-horse-battery-staple".to_string()),
    }),
  )
  .await
  .expect("first admin creation");

  assert!(
    state
      .query_cache
      .server_config
      .get(&"global".to_string())
      .await
      .is_none(),
    "the stale initialized=false entry must be gone before the response completes"
  );
  let account_state = state
    .auth()
    .store
    .auth_capability_account_state()
    .await
    .expect("account capability state");
  assert_eq!(account_state.total_users, 1);
  assert_eq!(account_state.active_password_users, 1);
}
