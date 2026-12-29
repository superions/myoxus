// SPDX-License-Identifier: AGPL-3.0-or-later
//! Durable comment delivery from the GraphQL producer through the shared worker
//! consumer, SQL idempotency and current recipient authorization.

use crate::helpers;

use std::sync::Arc;

use futures_util::FutureExt;
use myoxus_api::comment_notification::{dispatch_comment_notification, enqueue_comment_notification};
use myoxus_api::{build_router_for_integration_tests as build_router, config::AppConfig, state::ApiState};
use myoxus_application::admin::AdminService;
use myoxus_application::auth::AuthService;
use myoxus_application::comment::{AuthStoreCommentAdapter, CommentService};
use myoxus_application::doc::DocService;
use myoxus_application::notification::NotificationService;
use myoxus_application::ports::blob_service::BlobService;
use myoxus_application::workspace::WorkspaceService;
use myoxus_infrastructure::admin::SqlxAdminStore;
use myoxus_infrastructure::auth::SqlxAuthStore;
use myoxus_infrastructure::blob::SqlxBlobStore;
use myoxus_infrastructure::comment::SqlxCommentRepository;
use myoxus_infrastructure::doc::SqlxDocStore;
use myoxus_infrastructure::mail::LogMailAdapter;
use myoxus_infrastructure::notification::SqlxNotificationRepository;
use myoxus_infrastructure::storage::StorageAdapter;
use myoxus_infrastructure::workspace::SqlxWorkspaceStore;
use myoxus_worker::{RedisQueue, TerminalRetentionPolicy};
use serde_json::json;
use uuid::Uuid;

// ---------------------------------------------------------------------------
// Test-specific state setup: uses real DB-backed notification + comment stores
// ---------------------------------------------------------------------------

pub(crate) async fn setup_app_with_real_notifications() -> (axum::Router, sqlx::PgPool, Arc<SqlxAuthStore>, ApiState) {
  setup_app_with_notification_pool(helpers::setup_pool().await).await
}

/// The caller migrates its pool through the authoritative runner. Global SQL
/// drains use SQLx-owned databases so controlled time cannot claim other fixtures.
pub(crate) async fn setup_app_with_notification_pool(
  pool: sqlx::PgPool,
) -> (axum::Router, sqlx::PgPool, Arc<SqlxAuthStore>, ApiState) {
  let config = AppConfig::load().expect("config must load");
  let auth_store = Arc::new(SqlxAuthStore::from_pool(pool.clone()));
  let workspace_store = Arc::new(SqlxWorkspaceStore::new(
    pool.clone(),
    crate::helpers::database_starter_catalog(),
  ));
  let admin_store = Arc::new(SqlxAdminStore::new(pool.clone()));
  let doc_store = Arc::new(SqlxDocStore::new(pool.clone()));
  let mailer = Arc::new(LogMailAdapter);
  let storage = Arc::new(StorageAdapter::new_fs("./test-storage").expect("storage"));
  let blob_store = Arc::new(SqlxBlobStore::new(pool.clone()));
  let blob_service = Arc::new(BlobService::new(blob_store, storage.clone(), "test-key".to_string()));

  let auth_service = AuthService::new(
    auth_store.clone(),
    mailer,
    storage.clone(),
    config.server.session_ttl,
    config.server.session_ttr,
  );

  // Real DB-backed notification store
  let notification_repo = Arc::new(SqlxNotificationRepository::new(pool.clone()));
  let notification_service = Arc::new(NotificationService::new(notification_repo));

  // Real DB-backed comment repository + ACL adapter wired to the auth store
  let comment_repo = Arc::new(SqlxCommentRepository::new(pool.clone()));
  let auth_adapter = Arc::new(AuthStoreCommentAdapter::new(auth_store.clone()));
  let comment_service = Arc::new(CommentService::new_with_mentions(
    comment_repo,
    auth_adapter.clone(),
    auth_adapter,
  ));

  let workspace_service = WorkspaceService::new(workspace_store.clone());
  let admin_service = AdminService::new(admin_store);
  let doc_service = DocService::new(doc_store);

  let state = ApiState::with_services_and_comment(
    config,
    auth_service,
    workspace_service,
    admin_service,
    doc_service,
    comment_service,
    notification_service,
    blob_service,
    storage,
  )
  .with_metrics_pool(pool.clone());

  (build_router(state.clone()), pool, auth_store, state)
}

async fn create(
  app: &axum::Router,
  session: Uuid,
  workspace: Uuid,
  doc: &str,
  parent: Option<Uuid>,
  body: serde_json::Value,
) -> serde_json::Value {
  helpers::gql(app, session, json!({
    "query": "mutation($ws:String!,$doc:String!,$parent:String,$body:JSON!){createComment(workspaceId:$ws,docId:$doc,parentCommentId:$parent,body:$body){id}}",
    "variables": {"ws":workspace,"doc":doc,"parent":parent,"body":body}
  })).await
}

#[tokio::test]
async fn inv_comment_mention_triggers_notification_row() {
  let (app, pool, auth_store, state) = setup_app_with_real_notifications().await;
  let (author, author_session) = helpers::seed_user(&pool, &auth_store, "cmnt_author").await;
  let (recipient, recipient_session) = helpers::seed_user(&pool, &auth_store, "cmnt_recipient").await;
  let workspace = helpers::create_workspace(&pool, author).await;
  helpers::add_workspace_member(&pool, workspace, recipient).await;
  let doc = helpers::create_doc(&pool, workspace, author).await;
  let other_doc = helpers::create_doc(&pool, workspace, author).await;
  // A UUID-shaped external key must never be confused with an internal ID.
  let external = Uuid::new_v4().to_string();
  sqlx::query("UPDATE docs SET external_id=$2 WHERE id=$1")
    .bind(doc)
    .bind(&external)
    .execute(&pool)
    .await
    .expect("external key fixture");
  let redis_url = std::env::var("TEST_REDIS_URL").expect("isolated Redis URL");
  let prefix = format!("dnot-comment-{}", Uuid::new_v4());
  let queue = RedisQueue::new(&redis_url, prefix.clone()).expect("queue");
  let retention = TerminalRetentionPolicy {
    remove_on_complete: false,
    ..Default::default()
  };
  let outcome = std::panic::AssertUnwindSafe(async {
    let root = create(
      &app,
      recipient_session,
      workspace,
      &external,
      None,
      json!({"text":"parent"}),
    )
    .await;
    assert!(root.get("errors").is_none(), "{root}");
    let parent: Uuid = root["data"]["createComment"]["id"].as_str().unwrap().parse().unwrap();
    let reply = create(
      &app,
      author_session,
      workspace,
      &external,
      Some(parent),
      json!({
        "snapshot":{"blocks":{"props":{"type":"text","text":{"delta":[
          {"insert":"mention","attributes":{"mention":{"member":recipient}}},
          {"insert":"self","attributes":{"mention":{"member":author}}}
        ]}},"children":[]}}
      }),
    )
    .await;
    assert!(reply.get("errors").is_none(), "{reply}");
    let comment: Uuid = reply["data"]["createComment"]["id"].as_str().unwrap().parse().unwrap();
    let intents: Vec<serde_json::Value> = sqlx::query_scalar("SELECT payload FROM outbox_events WHERE aggregate_id=$1")
      .bind(comment.to_string())
      .fetch_all(&pool)
      .await
      .expect("intent");
    assert_eq!(
      intents.len(),
      1,
      "reply + member mention must be one union intent, without self"
    );
    assert_eq!(intents[0]["userId"], recipient.to_string());
    assert_eq!(intents[0]["notificationType"], "comment_mention");
    let data = &intents[0];
    let unavailable_queue = RedisQueue::new("redis://127.0.0.1:1", "owned-unavailable").unwrap();
    assert!(enqueue_comment_notification(&pool, &unavailable_queue, &state, data).await.is_err());
    let pending: bool = sqlx::query_scalar("SELECT processed_at IS NULL FROM outbox_events WHERE aggregate_id=$1")
      .bind(comment.to_string()).fetch_one(&pool).await.unwrap();
    assert!(pending, "enqueue failure keeps durable intent pending");
    enqueue_comment_notification(&pool, &queue, &state, data)
      .await
      .expect("handoff");
    enqueue_comment_notification(&pool, &queue, &state, data)
      .await
      .expect("repeated handoff");
    assert_eq!(queue.queue_stats("notification").await.unwrap().waiting, 1);
    let job = queue.dequeue("notification", 1).await.unwrap().expect("stable job");
    let delivered = dispatch_comment_notification(&state, &job.data)
      .await
      .unwrap()
      .expect("notification");
    let repeated = dispatch_comment_notification(&state, &job.data).await.unwrap().unwrap();
    assert_eq!(delivered.id, repeated.id);
    queue
      .ack(
        "notification",
        &job.id,
        Some(json!({"notificationId":delivered.id})),
        retention,
      )
      .await
      .unwrap();
    // SQL event-completion failure leaves the event pending after Redis finishes.
    enqueue_comment_notification(&pool, &queue, &state, data)
      .await
      .expect("persisted-outcome reconciliation");
    assert_eq!(queue.queue_stats("notification").await.unwrap().waiting, 0);
    let count: i64 =
      sqlx::query_scalar("SELECT count(*) FROM notifications WHERE user_id=$1 AND payload->>'commentId'=$2")
        .bind(recipient)
        .bind(comment.to_string())
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(count, 1);
    let legacy_key = format!("mention:{recipient}:{doc}:{comment}:{author}");
    sqlx::query("INSERT INTO notifications(id,user_id,notification_type,notification_level,idempotency_key,payload,read_at,created_at,updated_at) VALUES($1,$2,'mention','default',$3,$4,now(),now(),now())")
      .bind(Uuid::new_v4()).bind(recipient).bind(legacy_key).bind(data)
      .execute(&pool).await.expect("known pending duplicate");
    let legacy = json!({"workspaceId":workspace,"commentId":comment,"docId":doc,
      "authorId":author,"mentionedUserId":recipient});
    let adopted = dispatch_comment_notification(&state,&legacy).await.unwrap().unwrap();
    assert_eq!(adopted.id,delivered.id,"adoption retains the canonical ID");
    assert!(adopted.read_at.is_some(),"reading an old duplicate preserves read state");
    let count:i64=sqlx::query_scalar("SELECT count(*) FROM notifications WHERE user_id=$1 AND payload->>'commentId'=$2")
      .bind(recipient).bind(comment.to_string()).fetch_one(&pool).await.unwrap();
    assert_eq!(count,1,"only this known pending duplicate is merged");
    let projected = helpers::gql(
      &app,
      recipient_session,
      json!({"query":"query{currentUser{notifications(pagination:{first:20},filter:{includeRead:true}){edges{node{type body}}}}}"}),
    )
    .await;
    assert!(projected.get("errors").is_none(), "{projected}");
    let node = &projected["data"]["currentUser"]["notifications"]["edges"][0]["node"];
    assert_eq!(node["type"], "CommentMention");
    assert_eq!(node["body"]["doc"]["id"], external);
    assert_eq!(node["body"]["commentId"], comment.to_string());
    assert!(node["body"]["createdByUser"]["name"].is_string());
    let invalid = create(
      &app,
      author_session,
      workspace,
      &other_doc.to_string(),
      Some(parent),
      json!({"text":"invalid"}),
    )
    .await;
    assert!(invalid.get("errors").is_some(), "cross-document parent must fail");
    let own = create(
      &app,
      recipient_session,
      workspace,
      &external,
      Some(parent),
      json!({"text":"own"}),
    )
    .await;
    assert!(own.get("errors").is_none(), "{own}");
    let own_id = own["data"]["createComment"]["id"].as_str().unwrap();
    let count: i64 = sqlx::query_scalar("SELECT count(*) FROM outbox_events WHERE aggregate_id=$1")
      .bind(own_id)
      .fetch_one(&pool)
      .await
      .unwrap();
    assert_eq!(count, 0, "self reply has no intent");
    let plain = create(
      &app,
      author_session,
      workspace,
      &external,
      Some(parent),
      json!({"text":"reply"}),
    )
    .await;
    assert!(plain.get("errors").is_none(), "{plain}");
    let plain_id = plain["data"]["createComment"]["id"].as_str().unwrap();
    let data: serde_json::Value = sqlx::query_scalar("SELECT payload FROM outbox_events WHERE aggregate_id=$1")
      .bind(plain_id)
      .fetch_one(&pool)
      .await
      .unwrap();
    assert_eq!(data["notificationType"], "comment_reply");
    enqueue_comment_notification(&pool, &queue, &state, &data)
      .await
      .unwrap();
    // Revocation before dispatch suppresses, and after dispatch redacts the target.
    sqlx::query("UPDATE docs SET blocked=TRUE WHERE id=$1")
      .bind(doc)
      .execute(&pool)
      .await
      .unwrap();
    let job = queue.dequeue("notification", 1).await.unwrap().unwrap();
    assert!(
      dispatch_comment_notification(&state, &job.data)
        .await
        .unwrap()
        .is_none()
    );
    queue
      .ack("notification", &job.id, Some(json!({"suppressed":true})), retention)
      .await
      .unwrap();
    enqueue_comment_notification(&pool, &queue, &state, &data)
      .await
      .expect("completed suppression reconciles");
    assert_eq!(queue.queue_stats("notification").await.unwrap().waiting, 0);
    let unavailable = helpers::gql(
      &app,
      recipient_session,
      json!({"query":"query{currentUser{notifications(pagination:{first:20},filter:{includeRead:true}){edges{node{body}}}}}"}),
    )
    .await;
    assert!(unavailable.get("errors").is_none(), "{unavailable}");
    let body = &unavailable["data"]["currentUser"]["notifications"]["edges"][0]["node"]["body"];
    assert!(body["doc"].is_null());
    assert!(body["createdByUser"].is_null());
  })
  .catch_unwind()
  .await;
  let client = redis::Client::open(redis_url).unwrap();
  let mut connection = client.get_multiplexed_async_connection().await.unwrap();
  let keys: Vec<String> = redis::cmd("KEYS")
    .arg(format!("{prefix}:*"))
    .query_async(&mut connection)
    .await
    .unwrap();
  if !keys.is_empty() {
    let _: u64 = redis::cmd("UNLINK")
      .arg(keys)
      .query_async(&mut connection)
      .await
      .unwrap();
  }
  sqlx::query("DELETE FROM outbox_events WHERE payload->>'workspaceId'=$1")
    .bind(workspace.to_string())
    .execute(&pool)
    .await
    .expect("outbox cleanup");
  helpers::cleanup_users(&pool, &[author, recipient]).await;
  let remaining: i64 = sqlx::query_scalar("SELECT count(*) FROM users WHERE id=ANY($1)")
    .bind(&[author, recipient] as &[Uuid])
    .fetch_one(&pool)
    .await
    .unwrap();
  assert_eq!(remaining, 0, "fixture cleanup");
  if let Err(panic) = outcome {
    std::panic::resume_unwind(panic);
  }
}

#[sqlx::test(migrations = false)]
async fn document_review_notifications_reminders_and_suppression_e2e(pool: sqlx::PgPool) {
  let options = pool.connect_options();
  pool.close().await;
  tokio::task::spawn_blocking(move || {
    helpers::block_on_large_stack("drv10-06-review-notifications", move || async move {
      use chrono::{Duration, SubsecRound, Utc};
      use myoxus_application::{
        doc::document_fragment_from_markdown,
        ports::{MailPort, MailTemplate, PortResult, TemplateMail},
        workspace_automation::runtime::WorkspaceAutomationRuntime,
      };
      use myoxus_domain::workspace_automation::WorkflowSignalEnvelope;
      use myoxus_infrastructure::{
        scheduling::PgSchedulingRepository, workflow_runtime::GlirulusWorkspaceAutomationRuntime,
      };
      use std::{panic::AssertUnwindSafe, sync::Mutex, time::Duration as StdDuration};

      let pool = sqlx::postgres::PgPoolOptions::new()
        .max_connections(4)
        .connect_with((*options).clone())
        .await
        .expect("owned review notification database");
      myoxus_infrastructure::migrations::run(&pool).await.unwrap();

      #[derive(Default)]
      struct CaptureMailPort(Mutex<Vec<TemplateMail>>);
      #[async_trait::async_trait]
      impl MailPort for CaptureMailPort {
        async fn send_template(&self, mail: TemplateMail) -> PortResult<()> {
          self.0.lock().unwrap().push(mail);
          Ok(())
        }
      }

      let mail = Arc::new(CaptureMailPort::default());
      let (_, pool, auth, state) = helpers::setup_app_with_task_notification_mail_pool(pool, mail.clone()).await;
      let (requester, requester_session) = helpers::seed_user(&pool, &auth, "drv10-06-req").await;
      let (reviewer, reviewer_session) = helpers::seed_user(&pool, &auth, "drv10-06-rev").await;
      let workspace = helpers::create_workspace(&pool, requester).await;
      sqlx::query(
        "INSERT INTO workspace_memberships (workspace_id, user_id, role, status, joined_at) \
         VALUES ($1, $2, 'Collaborator', 'Accepted', now())",
      )
      .bind(workspace)
      .bind(reviewer)
      .execute(&pool)
      .await
      .unwrap();

      let automation = state.workspace_automation_service().unwrap();
      let runtime = Arc::new(GlirulusWorkspaceAutomationRuntime::new(
        pool.clone(),
        automation.native_executor(),
      ));
      runtime.readiness().await.unwrap();
      runtime.start().await.unwrap();
      let automation_with_runtime = Arc::new((*automation).clone().with_runtime(runtime.clone()));
      let state_with_runtime = state
        .clone()
        .with_workspace_automation_service(automation_with_runtime.clone());
      let app = myoxus_api::build_router_for_integration_tests(state_with_runtime.clone());
      let scheduler = PgSchedulingRepository::new(pool.clone(), runtime.clone());

      let mut runs: Vec<Uuid> = Vec::new();
      let outcome = AssertUnwindSafe(async {
        state_with_runtime
          .workspace()
          .seed_root_doc(workspace, requester, yjs::create_initial_workspace_doc("DRV10-06"))
          .await
          .unwrap();
        let target_db = state_with_runtime
          .assistant_packages()
          .unwrap()
          .metadata_review_target(requester, workspace)
          .await
          .unwrap()
          .database_id;
        let pkg = state_with_runtime
          .assistant_packages()
          .unwrap()
          .list(myoxus_domain::assistant_package::AssistantPackageContext::TaskContainerAssistance)
          .into_iter()
          .find(|d| d.identity.id == "myoxus.assistant.document-review")
          .unwrap()
          .identity;
        let pkg_json = json!({ "id": pkg.id, "version": pkg.version, "digest": pkg.digest });
        const NOTIFS: &str = "query{ currentUser{ notifications(pagination:{first:50},filter:{includeRead:true}){ edges{ node{ type body } } } } }";

        let start_review = |doc_id: Uuid, title: &'static str, deadline: chrono::DateTime<Utc>, note: Option<&'static str>| {
          let app = app.clone();
          let pkg_json = pkg_json.clone();
          async move {
            let mut answers = json!({
              "document": { "kind": "document", "value": doc_id },
              "reviewer": { "kind": "members", "value": [reviewer] },
              "destination": { "kind": "databaseDestination", "value": target_db },
              "title": { "kind": "text", "value": title },
              "deadline": { "kind": "dateTime", "value": { "start": deadline.to_rfc3339(), "end": null, "allDay": false, "timeZone": "UTC" } },
              "autoTransitionStatus": { "kind": "boolean", "value": false },
              "autoVersionOnApproval": { "kind": "boolean", "value": false },
              "createHandoverTask": { "kind": "boolean", "value": false }
            });
            if let Some(n) = note {
              answers["note"] = json!({ "kind": "text", "value": n });
            }
            let prep = helpers::gql(
              &app,
              requester_session,
              json!({
                "query": "query($w:String!,$input:PrepareDocumentReviewInput!){ workspace(id:$w){ prepareDocumentReview(input:$input){ planDigest } } }",
                "variables": { "w": workspace, "input": { "target": { "databaseId": target_db }, "identity": pkg_json, "answers": answers, "locale": "en", "clientVersion": 1 } }
              }),
            )
            .await;
            let digest = prep["data"]["workspace"]["prepareDocumentReview"]["planDigest"].as_str().unwrap().to_string();
            let start = helpers::gql(
              &app,
              requester_session,
              json!({
                "query": "mutation($input:StartDocumentReviewInput!){ startDocumentReview(input:$input){ run{ id } reviewTaskId } }",
                "variables": { "input": { "workspaceId": workspace, "target": { "databaseId": target_db }, "requestId": Uuid::new_v4(), "identity": pkg_json, "answers": answers, "locale": "en", "clientVersion": 1, "planDigest": digest } }
              }),
            )
            .await;
            assert!(start.get("errors").is_none(), "{start}");
            (
              Uuid::parse_str(start["data"]["startDocumentReview"]["run"]["id"].as_str().unwrap()).unwrap(),
              Uuid::parse_str(start["data"]["startDocumentReview"]["reviewTaskId"].as_str().unwrap()).unwrap(),
            )
          }
        };

        let dispatch_review_notifs = |run_id: Uuid| {
          let pool = pool.clone();
          let state = state_with_runtime.clone();
          async move {
            let rows: Vec<(Uuid, serde_json::Value)> = sqlx::query_as(
              "SELECT id, payload FROM outbox_events \
               WHERE event_type = 'document_review_notification' AND aggregate_id = $1 \
                 AND COALESCE(payload->'deliveryComplete' = 'true'::jsonb, false) = false \
               ORDER BY created_at ASC",
            )
            .bind(run_id.to_string())
            .fetch_all(&pool)
            .await
            .unwrap();
            for (event_id, payload) in &rows {
              myoxus_api::document_review_notification::dispatch(
                &pool,
                &state,
                &json!({ "eventId": event_id, "intent": payload["intent"] }),
              )
              .await
              .unwrap();
            }
            rows.len()
          }
        };

        // 1. Requested -> 48h reminder -> Approve -> cancels 24h reminder + suppresses generic task notifications.
        let doc_a = state_with_runtime
          .doc()
          .create_page_lifecycle(
            workspace,
            requester,
            Some("Security Architecture Spec".into()),
            Some(document_fragment_from_markdown("Review section 1.").unwrap()),
          )
          .await
          .unwrap();
        let now = Utc::now().trunc_subsecs(6);
        let deadline_a = (now + Duration::hours(72)).trunc_subsecs(6);
        let (run_a_id, review_task_a_id) =
          start_review(doc_a.document.id, "Review: Security Architecture Spec", deadline_a, Some("Verify threat model.")).await;
        runs.push(run_a_id);

        let ready_a = tokio::time::timeout(StdDuration::from_secs(30), async {
          loop {
            let r = helpers::gql(
              &app,
              reviewer_session,
              json!({ "query": "query($w:String!,$runId:ID!){ workspace(id:$w){ documentReview(runId:$runId){ canApprove waitId currentSourceRevision expectedTaskEditRevision expectedStatusEditRevision } } }", "variables": { "w": workspace, "runId": run_a_id } }),
            )
            .await;
            let v = &r["data"]["workspace"]["documentReview"];
            if v["canApprove"] == true {
              return v.clone();
            }
            tokio::time::sleep(StdDuration::from_millis(50)).await;
          }
        })
        .await
        .expect("review A did not reach canApprove");

        let generic_notifs = |task_id: Uuid| {
          let pool = pool.clone();
          async move {
            sqlx::query_scalar::<_, i64>(
              "SELECT count(*) FROM outbox_events WHERE event_type = 'database_task_notification' AND aggregate_id = $1",
            )
            .bind(task_id.to_string())
            .fetch_one(&pool)
            .await
            .unwrap()
          }
        };
        assert_eq!(generic_notifs(review_task_a_id).await, 0, "must suppress generic task creation notification");

        let rem_48 = myoxus_domain::scheduling::document_review_reminder_schedule_id(run_a_id, "48h");
        let rem_24 = myoxus_domain::scheduling::document_review_reminder_schedule_id(run_a_id, "24h");
        assert_eq!(dispatch_review_notifs(run_a_id).await, 1);

        scheduler.dispatch_due(deadline_a - Duration::hours(48) + Duration::seconds(1), 50).await.unwrap();
        assert_eq!(dispatch_review_notifs(run_a_id).await, 1);

        let dec_a = helpers::gql(
          &app,
          reviewer_session,
          json!({
            "query": "mutation($input:DecideDocumentReviewInput!){ decideDocumentReview(input:$input){ reviewState } }",
            "variables": { "input": {
              "runId": run_a_id, "waitId": ready_a["waitId"], "requestId": Uuid::new_v4(),
              "decision": "Approve", "note": "Architecture approved.",
              "expectedDocumentRevision": ready_a["currentSourceRevision"],
              "expectedTaskEditRevision": ready_a["expectedTaskEditRevision"],
              "expectedStatusEditRevision": ready_a["expectedStatusEditRevision"]
            } }
          }),
        )
        .await;
        assert!(dec_a.get("errors").is_none(), "{dec_a}");
        assert_eq!(generic_notifs(review_task_a_id).await, 0, "must suppress generic task completion notification");

        let rem_24_state: String = sqlx::query_scalar("SELECT lifecycle FROM scheduling_schedules WHERE id = $1")
          .bind(rem_24)
          .fetch_one(&pool)
          .await
          .unwrap();
        assert_eq!(rem_24_state, "ended", "decision must cancel remaining 24h reminder");
        assert_eq!(
          sqlx::query_scalar::<_, String>("SELECT lifecycle FROM scheduling_schedules WHERE id = $1")
            .bind(rem_48)
            .fetch_one(&pool)
            .await
            .unwrap(),
          "ended"
        );

        scheduler.dispatch_due(deadline_a - Duration::hours(24) + Duration::seconds(1), 50).await.unwrap();
        assert_eq!(dispatch_review_notifs(run_a_id).await, 1, "only Approved notification pending (no stale 24h reminder)");

        let sig_a: WorkflowSignalEnvelope = serde_json::from_value(
          sqlx::query_scalar::<_, serde_json::Value>(
            "SELECT payload FROM outbox_events WHERE event_type = 'workspace_automation_signal' AND processed_at IS NULL AND payload->'key'->>'runId' = $1",
          )
          .bind(run_a_id.to_string())
          .fetch_one(&pool)
          .await
          .unwrap(),
        )
        .unwrap();
        automation_with_runtime.deliver_workflow_signal(sig_a).await.unwrap();

        let rev_edges = helpers::gql(&app, reviewer_session, json!({ "query": NOTIFS })).await["data"]["currentUser"]["notifications"]["edges"]
          .as_array()
          .unwrap()
          .clone();
        assert!(rev_edges.iter().any(|e| e["node"]["type"] == "DocumentReviewRequested" && e["node"]["body"]["note"] == "Verify threat model."));
        assert!(rev_edges.iter().any(|e| e["node"]["type"] == "DocumentReviewReminder"));

        let owner_edges = helpers::gql(&app, requester_session, json!({ "query": NOTIFS })).await["data"]["currentUser"]["notifications"]["edges"]
          .as_array()
          .unwrap()
          .clone();
        assert!(owner_edges.iter().any(|e| e["node"]["type"] == "DocumentReviewApproved" && e["node"]["body"]["note"] == "Architecture approved."));

        // 2. Two consecutive live edits mid-review emit exactly ONE idempotent DOCUMENT_REVIEW_SOURCE_CHANGED per participant.
        let doc_b = state_with_runtime
          .doc()
          .create_page_lifecycle(
            workspace,
            requester,
            Some("Change Policy".into()),
            Some(document_fragment_from_markdown("Version 1 text.").unwrap()),
          )
          .await
          .unwrap();
        let (run_b_id, _) = start_review(doc_b.document.id, "Review: Change Policy", deadline_a, None).await;
        runs.push(run_b_id);
        assert_eq!(dispatch_review_notifs(run_b_id).await, 1);

        use yrs::{Map, ReadTxn, Text, Transact, Update, updates::decoder::Decode};
        let doc_b_key = myoxus_domain::document_key::DocumentKey::parse(&doc_b.document.external_id).unwrap();
        let ydoc = yrs::Doc::new();
        ydoc
          .transact_mut()
          .apply_update(Update::decode_v1(&state_with_runtime.doc().load_full_doc(workspace, doc_b.document.id).await.unwrap()).unwrap())
          .unwrap();
        let blocks = ydoc.get_or_insert_map("blocks");
        for prefix in ["Edit 1. ", "Edit 2. "] {
          let sv = ydoc.transact().state_vector();
          let mut txn = ydoc.transact_mut();
          let text = blocks
            .iter(&txn)
            .find_map(|(_, v)| match v {
              yrs::Out::YMap(b) => match b.get(&txn, "prop:text") {
                Some(yrs::Out::YText(t)) => Some(t),
                _ => None,
              },
              _ => None,
            })
            .expect("paragraph prop:text");
          text.insert(&mut txn, 0, prefix);
          let delta = txn.encode_diff_v1(&sv);
          drop(txn);
          state_with_runtime
            .doc()
            .push_external_update_with_context(
              Uuid::new_v4(), None, workspace, doc_b_key.clone(), delta, Utc::now().timestamp_millis(),
              myoxus_application::doc::DocSpaceKind::Workspace, Some(requester), None, None, None,
            )
            .await
            .unwrap();
        }
        assert_eq!(dispatch_review_notifs(run_b_id).await, 2, "must emit exactly one SOURCE_CHANGED per participant");

        let owner_edges_b = helpers::gql(&app, requester_session, json!({ "query": NOTIFS })).await["data"]["currentUser"]["notifications"]["edges"]
          .as_array()
          .unwrap()
          .clone();
        assert!(owner_edges_b.iter().any(|e| {
          e["node"]["type"] == "DocumentReviewAttentionRequired"
            && e["node"]["body"]["reasonCode"] == "DOCUMENT_REVIEW_SOURCE_CHANGED"
        }));

        let sent: Vec<_> = mail.0.lock().unwrap().iter().map(|m| m.template).collect();
        for tpl in [
          MailTemplate::DocumentReviewRequested,
          MailTemplate::DocumentReviewReminder,
          MailTemplate::DocumentReviewApproved,
          MailTemplate::DocumentReviewAttentionRequired,
        ] {
          assert!(sent.contains(&tpl), "missing email template {tpl:?}");
        }
      })
      .catch_unwind()
      .await;

      let shutdown = runtime.shutdown(StdDuration::from_secs(30)).await;
      for run in &runs {
        let id = run.to_string();
        for stmt in [
          "DELETE FROM sayiir_workflow_claims WHERE instance_id = $1",
          "DELETE FROM sayiir_workflow_snapshot_history WHERE instance_id = $1",
          "DELETE FROM sayiir_workflow_tasks WHERE instance_id = $1",
          "DELETE FROM sayiir_workflow_signals WHERE instance_id = $1",
          "DELETE FROM sayiir_workflow_events WHERE instance_id = $1",
          "DELETE FROM sayiir_task_claims WHERE instance_id = $1",
          "DELETE FROM sayiir_workflow_snapshots WHERE instance_id = $1",
          "DELETE FROM outbox_events WHERE aggregate_id = $1",
        ] {
          sqlx::query(stmt).bind(&id).execute(&pool).await.ok();
        }
      }
      helpers::cleanup_workspaces(&pool, &[workspace]).await;
      helpers::cleanup_users(&pool, &[requester, reviewer]).await;
      pool.close().await;
      if let Err(panic) = outcome {
        std::panic::resume_unwind(panic);
      }
      shutdown.expect("DRV10-06 runtime shutdown");
    });
  })
  .await
  .expect("DRV10-06 isolated review notification task");
}
