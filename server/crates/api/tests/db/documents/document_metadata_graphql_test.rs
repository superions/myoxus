// SPDX-License-Identifier: AGPL-3.0-or-later
//! Integration tests for the native document metadata GraphQL contract.

use chrono::{DateTime, Duration, Utc};
use serde_json::{Value, json};
use sqlx::{PgPool, Row};
use uuid::Uuid;

/// Native metadata rearm must reach the actual Run/snapshot storage consumer.
/// Ledger/schema checks alone missed the Task-only generated generation fence.
#[test]
fn metadata_deadline_rearms_one_native_review_without_duplicate_admission() {
  crate::helpers::block_on_large_stack("metadata-review-contract", || async {
    use futures_util::FutureExt;
    use myoxus_application::{
      doc::document_fragment_from_markdown, document_metadata::review::ReviewPlanningCapabilities,
      workspace_automation::runtime::WorkspaceAutomationRuntime,
    };
    use myoxus_infrastructure::{
      document_metadata::PgDocumentMetadataRepository, scheduling::PgSchedulingRepository,
      workflow_runtime::GlirulusWorkspaceAutomationRuntime,
    };
    use std::{panic::AssertUnwindSafe, sync::Arc};
    let (_, pool, auth, state) = crate::helpers::setup_app_with_template_registry_and_sql_notifications_state().await;
    let (actor, session) = crate::helpers::seed_user(&pool, &auth, "metadata-review-contract").await;
    let workspace = crate::helpers::create_workspace(&pool, actor).await;
    let mut runs = Vec::new();
    let result=AssertUnwindSafe(async{
      state.workspace().seed_root_doc(workspace,actor,yjs::create_initial_workspace_doc("Review contract")).await.unwrap();
      let created=state.doc().create_page_lifecycle(workspace,actor,Some("Safety review".into()),Some(document_fragment_from_markdown("Inspect the pressure-isolation interlock.").unwrap())).await.unwrap();
      let document=created.document.id;
      let metadata=state.document_metadata_service().unwrap().with_review_planning(ReviewPlanningCapabilities{
        repo:Arc::new(PgDocumentMetadataRepository::new(pool.clone())),packages:state.assistant_packages().unwrap(),
        automations:state.workspace_automation_service().unwrap(),auth:Arc::new(state.auth().clone()),defaults:state.user_preference_defaults().await});
      let app=myoxus_api::build_router_for_integration_tests(state.clone().with_document_metadata_service(metadata.clone()));
      let now=Utc::now();
      let source=now+Duration::days(5);
      let first=metadata.review_planning(document,workspace).await.unwrap();
      let patch=|revision,values:Value|json!({"query":"mutation($ws:ID!,$doc:ID!,$input:SetDocumentMetadataInput!){setDocumentMetadata(workspaceId:$ws,docId:$doc,input:$input){metadata{metadataRevision}}}","variables":{"ws":workspace,"doc":created.document.external_id,"input":{
        "expectedMetadataRevision":revision,"reviewDueAt":values["reviewDueAt"],"validUntil":values["validUntil"],"responsibleUserId":actor}}});
      let response=crate::helpers::gql_with_headers(&app,session,patch(first.metadata_revision,json!({"reviewDueAt":source,"validUntil":source+Duration::days(1)})),&[("x-myoxus-client-format","myoxus-native")]).await;
      assert!(response.get("errors").is_none(),"{response}");
      let revision=response["data"]["setDocumentMetadata"]["metadata"]["metadataRevision"].as_i64().unwrap();
      metadata.configure_review_planning(document,workspace,actor,revision,true).await.unwrap();
      // Edit both sources before admission; only the effective latest minimum
      // may own a Run. No fabricated accepted JSON or direct Run INSERT.
      let current=metadata.review_planning(document,workspace).await.unwrap();
      let earlier=source-Duration::days(1);
      let response=crate::helpers::gql_with_headers(&app,session,patch(current.metadata_revision,json!({"reviewDueAt":source+Duration::days(2),"validUntil":earlier})),&[("x-myoxus-client-format","myoxus-native")]).await;
      assert!(response.get("errors").is_none(),"{response}");
      let current=metadata.review_planning(document,workspace).await.unwrap();
      assert_eq!(current.source_deadline.unwrap().timestamp_micros(),earlier.timestamp_micros());
      let runtime=Arc::new(GlirulusWorkspaceAutomationRuntime::new(pool.clone(),state.workspace_automation_service().unwrap().native_executor()));
      runtime.readiness().await.unwrap();
      let scheduler=PgSchedulingRepository::new(pool.clone(),runtime).with_document_review_source(Arc::new(metadata.clone()));
      let slot=myoxus_domain::scheduling::document_review_occurrence_id(document,current.source_deadline.unwrap());
      let run=Uuid::new_v5(&slot,b"run");runs.push(run);
      let (a,b)=tokio::join!(scheduler.dispatch_due(now,50),scheduler.dispatch_due(now,50));
      let _=(a.unwrap(),b.unwrap());
      let actual:(i64,i64,i64,Option<i64>)=sqlx::query_as("SELECT (SELECT count(*) FROM scheduling_occurrences WHERE schedule_id=$1),(SELECT count(*) FROM workspace_automation_runs WHERE id=$2),(SELECT count(*) FROM sayiir_workflow_snapshots WHERE instance_id=$3),(SELECT scheduling_generation FROM workspace_automation_runs WHERE id=$2)")
        .bind(myoxus_domain::scheduling::document_review_schedule_id(document)).bind(run).bind(run.to_string()).fetch_one(&pool).await.unwrap();
      assert_eq!((actual.0,actual.1,actual.2),(1,1,1),"metadata must reach one durable native Run/snapshot even with concurrent dispatch");
      assert!(actual.3.is_some_and(|generation|generation>0),"automatic Review must pass the generated scheduling fence");
      let accepted=metadata.review_planning(document,workspace).await.unwrap();
      assert_eq!(accepted.run_id,Some(run));
      metadata.configure_review_planning(document,workspace,actor,accepted.metadata_revision,false).await.unwrap();
      let disabled=metadata.review_planning(document,workspace).await.unwrap();
      metadata.configure_review_planning(document,workspace,actor,disabled.metadata_revision,true).await.unwrap();
      scheduler.dispatch_due(now+Duration::seconds(31),50).await.unwrap();
      let restored=metadata.review_planning(document,workspace).await.unwrap();
      assert_eq!((restored.run_id,restored.blocked_reason.as_deref()),(Some(run),Some("cycleAlreadyAccepted")));
      let count:i64=sqlx::query_scalar("SELECT count(*) FROM scheduling_occurrences WHERE schedule_id=$1")
        .bind(myoxus_domain::scheduling::document_review_schedule_id(document)).fetch_one(&pool).await.unwrap();
      assert_eq!(count,1,"reconfirmation cannot create another native Review");

      // DRV10-03 GraphQL discovery, preflight, extended planning options, and Manager+ ACL.
      let (member, member_session) = crate::helpers::seed_user(&pool, &auth, "metadata-review-member").await;
      sqlx::query("INSERT INTO workspace_memberships (workspace_id, user_id, role, status, joined_at) VALUES ($1, $2, 'Collaborator', 'Accepted', now())")
        .bind(workspace)
        .bind(member)
        .execute(&pool)
        .await
        .unwrap();

      let cfg_res = crate::helpers::gql_with_headers(
        &app,
        session,
        json!({
          "query": "mutation($ws:ID!,$doc:ID!,$rev:Int!){ configureDocumentReviewPlanning(workspaceId:$ws,docId:$doc,enabled:true,expectedMetadataRevision:$rev,leadDays:7,renewalInterval:{amount:6,unit:Months},renewValidUntil:false,autoTransitionStatus:true,autoVersionOnApproval:true,createHandoverTask:false){ enabled leadDays renewalInterval{amount unit} renewValidUntil autoTransitionStatus autoVersionOnApproval createHandoverTask } }",
          "variables": { "ws": workspace, "doc": created.document.external_id, "rev": restored.metadata_revision }
        }),
        &[("x-myoxus-client-format", "myoxus-native")],
      )
      .await;
      assert!(cfg_res.get("errors").is_none(), "{cfg_res}");
      let cfg_plan = &cfg_res["data"]["configureDocumentReviewPlanning"];
      assert_eq!(cfg_plan["leadDays"], 7);
      assert_eq!(cfg_plan["renewalInterval"]["amount"], 6);
      assert_eq!(cfg_plan["renewalInterval"]["unit"], "Months");
      assert_eq!(cfg_plan["autoTransitionStatus"], true);
      assert_eq!(cfg_plan["autoVersionOnApproval"], true);
      assert_eq!(cfg_plan["createHandoverTask"], false);

      let preflight_res = crate::helpers::gql_with_headers(
        &app,
        session,
        json!({
          "query": "query($ws:String!,$doc:ID!,$rev:ID){ workspace(id:$ws){ documentReviewPreflight(docId:$doc,reviewerId:$rev){ documentTitle reviewerCanRead reviewerCanDecide activeReviewRunId suggestedDeadlineAt } documentReviewsForDocument(docId:$doc,limit:10,offset:0){ totalCount hasMore activeReview{ run{id} reviewState documentTitle requesterId reviewerId createdAt sourceChangedSinceStart } items{ run{id} reviewState } } documentReviews(filter:{role:All},limit:10,offset:0){ totalCount items{ run{id} reviewState } } } }",
          "variables": { "ws": workspace, "doc": created.document.external_id, "rev": actor }
        }),
        &[("x-myoxus-client-format", "myoxus-native")],
      )
      .await;
      assert!(preflight_res.get("errors").is_none(), "{preflight_res}");
      let pf = &preflight_res["data"]["workspace"]["documentReviewPreflight"];
      assert_eq!(pf["documentTitle"], "Safety review");
      assert_eq!(pf["reviewerCanRead"], true);
      assert_eq!(pf["reviewerCanDecide"], true);
      assert_eq!(pf["activeReviewRunId"], run.to_string());
      assert!(pf["suggestedDeadlineAt"].is_string());

      let for_doc = &preflight_res["data"]["workspace"]["documentReviewsForDocument"];
      assert_eq!(for_doc["totalCount"], 1);
      assert_eq!(for_doc["hasMore"], false);
      assert_eq!(for_doc["activeReview"]["run"]["id"], run.to_string());
      assert_eq!(for_doc["activeReview"]["reviewState"], "Pending");
      assert_eq!(for_doc["activeReview"]["documentTitle"], "Safety review");

      let all_reviews = &preflight_res["data"]["workspace"]["documentReviews"];
      assert_eq!(all_reviews["totalCount"], 1);

      // Plain workspace Member cannot list role=All, but can query role=AssignedToMe (strictly scoped -> 0).
      let member_all = crate::helpers::gql_with_headers(
        &app,
        member_session,
        json!({
          "query": "query($ws:String!){ workspace(id:$ws){ documentReviews(filter:{role:All}){ totalCount } } }",
          "variables": { "ws": workspace }
        }),
        &[("x-myoxus-client-format", "myoxus-native")],
      )
      .await;
      assert!(member_all.get("errors").is_some(), "Member must not list role=All: {member_all}");

      let member_mine = crate::helpers::gql_with_headers(
        &app,
        member_session,
        json!({
          "query": "query($ws:String!){ workspace(id:$ws){ documentReviews(filter:{role:AssignedToMe}){ totalCount items{ run{id} } } } }",
          "variables": { "ws": workspace }
        }),
        &[("x-myoxus-client-format", "myoxus-native")],
      )
      .await;
      assert!(member_mine.get("errors").is_none(), "{member_mine}");
      assert_eq!(member_mine["data"]["workspace"]["documentReviews"]["totalCount"], 0);

      crate::helpers::cleanup_users(&pool, &[member]).await;
    }).catch_unwind().await;
    for run in &runs {
      sqlx::query("DELETE FROM sayiir_workflow_snapshots WHERE instance_id=$1")
        .bind(run.to_string())
        .execute(&pool)
        .await
        .unwrap();
    }
    crate::helpers::cleanup_workspaces(&pool, &[workspace]).await;
    crate::helpers::cleanup_users(&pool, &[actor]).await;
    if let Err(panic) = result {
      std::panic::resume_unwind(panic)
    }
  });
}

async fn reference_id(pool: &PgPool, table: &str, key: &str) -> Uuid {
  let sql = format!("SELECT id FROM {table} WHERE key = $1");
  sqlx::query_scalar(sqlx::AssertSqlSafe(sql.as_str()))
    .bind(key)
    .fetch_one(pool)
    .await
    .expect("reference id")
}

async fn set_effective_org_field_enabled(
  pool: &PgPool,
  workspace_id: Uuid,
  actor_id: Uuid,
  field_key: &str,
  enabled: bool,
) {
  let org_id: Uuid = sqlx::query_scalar("SELECT document_metadata_effective_organization_id($1)")
    .bind(workspace_id)
    .fetch_one(pool)
    .await
    .expect("effective organization id");
  sqlx::query(
    "INSERT INTO organization_document_metadata_policy \
       (organization_id, field_key, enabled, visible_in_properties, visible_in_header, updated_by) \
     VALUES ($1, $2, $3, true, true, $4) \
     ON CONFLICT (organization_id, field_key) DO UPDATE \
       SET enabled = EXCLUDED.enabled, updated_by = EXCLUDED.updated_by, updated_at = now()",
  )
  .bind(org_id)
  .bind(field_key)
  .bind(enabled)
  .bind(actor_id)
  .execute(pool)
  .await
  .expect("set organization field policy");
}

fn error_code(body: &Value) -> Option<&str> {
  body.pointer("/errors/0/extensions/code").and_then(Value::as_str)
}

#[tokio::test]
async fn native_field_output_is_authorized_bounded_and_never_initializes_or_persists_answers() {
  use futures_util::FutureExt;
  let (app, pool, auth) = crate::helpers::setup_app().await;
  let (owner, session) = crate::helpers::seed_user(&pool, &auth, "field-output-owner").await;
  let (outsider, outsider_session) = crate::helpers::seed_user(&pool, &auth, "field-output-outsider").await;
  let workspace = crate::helpers::create_workspace(&pool, owner).await;
  let doc = crate::helpers::create_doc(&pool, workspace, owner).await;
  let result=std::panic::AssertUnwindSafe(async {
    sqlx::query("UPDATE docs SET document_number='OUTPUT-01' WHERE id=$1").bind(doc).execute(&pool).await.unwrap();
    let fields=json!([
      {"type":"input","id":"literal","definition":{"kind":"text","label":"Answer","required":true,"default":"Wrong default"},"value":"Literal {{answer}}"},
      {"type":"input","id":"empty","definition":{"kind":"date","label":"Date","required":true,"default":"2026-01-01"},"value":null},
      {"type":"metadata","id":"number","key":"documentNumber","format":"text"},
      {"type":"metadata","id":"author","key":"createdBy","format":"name"}
    ]);
    let request=|fields:Value|json!({"query":"query($workspace:ID!,$doc:ID!,$fields:JSON!){documentFieldOutput(workspaceId:$workspace,docId:$doc,fields:$fields)}","variables":{"workspace":workspace,"doc":doc,"fields":fields}});
    let initial:(i64,i64,Value)=sqlx::query_as("SELECT (SELECT count(*) FROM doc_updates WHERE doc_id=$1),(SELECT count(*) FROM doc_histories WHERE doc_id=$1),meta FROM docs WHERE id=$1")
      .bind(doc).fetch_one(&pool).await.unwrap();
    let body=crate::helpers::gql(&app,session,request(fields.clone())).await;
    assert!(body.get("errors").is_none(),"{body}");
    assert_eq!(body["data"]["documentFieldOutput"],json!(["Literal {{answer}}","Not set","OUTPUT-01","field-output-owner"]));
    sqlx::query("UPDATE docs SET document_number='OUTPUT-02' WHERE id=$1").bind(doc).execute(&pool).await.unwrap();
    sqlx::query("UPDATE users SET name='Output author renamed' WHERE id=$1").bind(owner).execute(&pool).await.unwrap();
    let body=crate::helpers::gql(&app,session,request(fields.clone())).await;
    assert_eq!(body["data"]["documentFieldOutput"],json!(["Literal {{answer}}","Not set","OUTPUT-02","Output author renamed"]),"{body}");
    let presentations=|fields:Value|json!({"query":"query($workspace:ID!,$doc:ID!,$fields:JSON!){documentFieldPresentations(workspaceId:$workspace,docId:$doc,fields:$fields){state text complete}}","variables":{"workspace":workspace,"doc":doc,"fields":fields}});
    sqlx::query("UPDATE users SET name='' WHERE id=$1").bind(owner).execute(&pool).await.unwrap();
    let states=crate::helpers::gql(&app,session,presentations(fields.clone())).await;
    assert!(states.get("errors").is_none(),"a missing identity must not hide other fields: {states}");
    assert_eq!(states["data"]["documentFieldPresentations"],json!([
      {"state":"VALUE","text":"Literal {{answer}}","complete":true},
      {"state":"UNSET","text":"Not set","complete":false},
      {"state":"VALUE","text":"OUTPUT-02","complete":true},
      {"state":"UNAVAILABLE","text":null,"complete":false}
    ]));
    let denied_states=crate::helpers::gql(&app,outsider_session,presentations(fields.clone())).await;
    assert!(denied_states.get("errors").is_some()&&denied_states["data"].is_null(),"unreadable document must not disclose field states: {denied_states}");
    let denied=crate::helpers::gql(&app,outsider_session,request(fields)).await;
    assert!(denied.get("errors").is_some()&&denied["data"].is_null(),"unreadable document must not disclose current fields: {denied}");
    for invalid in [json!([{"type":"metadata","id":"unknown","key":"secret","format":"text"}]),json!(vec![json!({"type":"metadata","id":"number","key":"documentNumber","format":"text"});2049])] {
      let body=crate::helpers::gql(&app,session,request(invalid)).await;
      assert!(body.get("errors").is_some(),"invalid/unbounded descriptors must fail: {body}");
    }
    let retained:(i64,i64,Value)=sqlx::query_as("SELECT (SELECT count(*) FROM doc_updates WHERE doc_id=$1),(SELECT count(*) FROM doc_histories WHERE doc_id=$1),meta FROM docs WHERE id=$1")
      .bind(doc).fetch_one(&pool).await.unwrap();
    assert_eq!(retained,initial,"output does not initialize defaults, write Yjs or create history");
  }).catch_unwind().await;
  crate::helpers::cleanup_workspaces(&pool, &[workspace]).await;
  crate::helpers::cleanup_users(&pool, &[owner, outsider]).await;
  if let Err(panic) = result {
    std::panic::resume_unwind(panic);
  }
}

#[tokio::test]
async fn inv_docmeta_gql01_native_projection_requires_native_client_header() {
  let (app, pool, auth_store) = crate::helpers::setup_app().await;
  let (owner_id, owner_session) = crate::helpers::seed_user(&pool, &auth_store, "docmeta-owner-gql01").await;
  let workspace_id = crate::helpers::create_workspace(&pool, owner_id).await;
  let doc_id = crate::helpers::create_doc(&pool, workspace_id, owner_id).await;

  let body = crate::helpers::gql(
    &app,
    owner_session,
    json!({
      "query": "query Q($workspaceId: ID!, $docId: ID!) { documentMetadata(workspaceId: $workspaceId, docId: $docId, requestedProjectionMode: MYOXUS_NATIVE) { docId } }",
      "variables": { "workspaceId": workspace_id.to_string(), "docId": doc_id.to_string() }
    }),
  )
  .await;

  assert_eq!(
    error_code(&body),
    Some("DOCUMENT_METADATA_PROJECTION_NOT_ALLOWED"),
    "native projection must be rejected for legacy-safe clients: {body}"
  );
  crate::helpers::cleanup_users(&pool, &[owner_id]).await;
}

#[tokio::test]
async fn inv_docmeta_gql01b_native_validation_requires_native_client_header() {
  let (app, pool, auth_store) = crate::helpers::setup_app().await;
  let (owner_id, owner_session) = crate::helpers::seed_user(&pool, &auth_store, "docmeta-owner-gql01b").await;
  let workspace_id = crate::helpers::create_workspace(&pool, owner_id).await;
  let doc_id = crate::helpers::create_doc(&pool, workspace_id, owner_id).await;

  let body = crate::helpers::gql(
    &app,
    owner_session,
    json!({
      "query": "query Q($workspaceId: ID!, $docId: ID!) { documentMetadataValidation(workspaceId: $workspaceId, docId: $docId, action: export_pdf) { valid } }",
      "variables": { "workspaceId": workspace_id.to_string(), "docId": doc_id.to_string() }
    }),
  )
  .await;

  assert_eq!(
    error_code(&body),
    Some("DOCUMENT_METADATA_PROJECTION_NOT_ALLOWED"),
    "native validation must not be exposed through the legacy-safe client boundary: {body}"
  );
  crate::helpers::cleanup_users(&pool, &[owner_id]).await;
}

#[tokio::test]
async fn inv_docmeta_gql02_native_client_reads_canonical_docs_projection() {
  let (app, pool, auth_store) = crate::helpers::setup_app().await;
  let (owner_id, owner_session) = crate::helpers::seed_user(&pool, &auth_store, "docmeta-owner-gql02").await;
  let workspace_id = crate::helpers::create_workspace(&pool, owner_id).await;
  let doc_id = crate::helpers::create_doc(&pool, workspace_id, owner_id).await;
  sqlx::query("UPDATE docs SET dirty_since_current_version = true, metadata_updated_by = $2 WHERE id = $1")
    .bind(doc_id)
    .bind(owner_id)
    .execute(&pool)
    .await
    .expect("seed dirty native version state");

  let body = crate::helpers::gql_with_headers(
    &app,
    owner_session,
    json!({
      "query": "query Q($workspaceId: ID!, $docId: ID!) { documentMetadata(workspaceId: $workspaceId, docId: $docId) { docId workspaceId projectionMode projectionVersion metadataRevision fields { key source reference { key label } textValue timestampValue userId } audience { source value { key label } } policy { locks { key inheritanceMode editable reason } } legacy } }",
      "variables": { "workspaceId": workspace_id.to_string(), "docId": doc_id.to_string() }
    }),
    &[("x-myoxus-client-format", "myoxus-native")],
  )
  .await;

  assert!(body.get("errors").is_none(), "native client must read metadata: {body}");
  assert_eq!(
    body.pointer("/data/documentMetadata/docId").and_then(Value::as_str),
    Some(doc_id.to_string().as_str())
  );
  assert_eq!(
    body
      .pointer("/data/documentMetadata/projectionMode")
      .and_then(Value::as_str),
    Some("MYOXUS_NATIVE")
  );
  assert!(
    body
      .pointer("/data/documentMetadata/projectionVersion")
      .and_then(Value::as_str)
      .is_some_and(|value| value.starts_with("contract-v3:doc:")),
    "native projection must expose a metadata freshness version: {body}"
  );
  assert!(
    body
      .pointer("/data/documentMetadata/fields")
      .and_then(Value::as_array)
      .map(|items| items.iter().any(|item| item["key"] == "documentType"))
      .unwrap_or(false),
    "projection must expose canonical attribute entries: {body}"
  );
  let fields = body
    .pointer("/data/documentMetadata/fields")
    .and_then(Value::as_array)
    .expect("native fields");
  assert!(
    fields
      .iter()
      .any(|item| item["key"] == "status" && item["reference"]["label"].as_str().is_some()),
    "native projection must expose docs.status_id as a typed canonical attribute: {body}"
  );
  for (key, reference_key, source) in [
    ("documentType", "documentation", "ORGANIZATION"),
    ("classification", "public", "ORGANIZATION"),
    ("retentionPolicy", "standard", "ORGANIZATION"),
    ("language", "en", "ORGANIZATION"),
  ] {
    assert!(
      fields
        .iter()
        .any(|item| { item["key"] == key && item["reference"]["key"] == reference_key && item["source"] == source }),
      "fresh docs must expose materialized default {key}={reference_key} from {source}: {body}"
    );
  }
  assert!(
    fields.iter().any(|item| item["key"] == "responsible"
      && item["userId"] == owner_id.to_string()
      && item["source"] == "FALLBACK"),
    "fresh docs must expose responsible fallback as a native user id: {body}"
  );
  assert!(
    fields
      .iter()
      .any(|item| item["key"] == "version" && item["textValue"] == "dirty"),
    "native projection must expose docs dirty version state without reading document_attribute_state: {body}"
  );
  let audience = body
    .pointer("/data/documentMetadata/audience")
    .and_then(Value::as_array)
    .expect("native audience");
  assert!(
    audience
      .iter()
      .any(|item| item["value"]["key"] == "internal" && item["source"] == "ORGANIZATION"),
    "fresh docs must expose materialized default audience from organization settings: {body}"
  );
  let locks = body
    .pointer("/data/documentMetadata/policy/locks")
    .and_then(Value::as_array)
    .expect("policy locks");
  assert!(
    locks.iter().any(|item| {
      item["key"] == "journalDate" && item["inheritanceMode"] == "SYSTEM_READONLY" && item["editable"] == false
    }),
    "native projection must expose server-side field locks: {body}"
  );
  crate::helpers::cleanup_users(&pool, &[owner_id]).await;
}

#[tokio::test]
async fn inv_docmeta_gql02b_native_validation_reads_canonical_docs_policy_state() {
  let (app, pool, auth_store) = crate::helpers::setup_app().await;
  let (owner_id, owner_session) = crate::helpers::seed_user(&pool, &auth_store, "docmeta-owner-gql02b").await;
  let workspace_id = crate::helpers::create_workspace(&pool, owner_id).await;
  let doc_id = crate::helpers::create_doc(&pool, workspace_id, owner_id).await;
  let expired_at = Utc::now() - Duration::days(1);
  sqlx::query("UPDATE docs SET valid_until = $2, metadata_updated_by = $3 WHERE id = $1")
    .bind(doc_id)
    .bind(expired_at)
    .bind(owner_id)
    .execute(&pool)
    .await
    .expect("seed expired canonical validity date");

  let body = crate::helpers::gql_with_headers(
    &app,
    owner_session,
    json!({
      "query": "query Q($workspaceId: ID!, $docId: ID!) { documentMetadataValidation(workspaceId: $workspaceId, docId: $docId, action: export_pdf) { valid blockedActions missingRequiredMetadataFields errors { code key severity blockedActions } warnings { code key severity blockedActions } } }",
      "variables": { "workspaceId": workspace_id.to_string(), "docId": doc_id.to_string() }
    }),
    &[("x-myoxus-client-format", "myoxus-native")],
  )
  .await;

  assert!(
    body.get("errors").is_none(),
    "native metadata validation query failed: {body}"
  );
  assert_eq!(
    body
      .pointer("/data/documentMetadataValidation/valid")
      .and_then(Value::as_bool),
    Some(false),
    "expired canonical docs.valid_until must invalidate export validation: {body}"
  );
  let blocked_actions = body
    .pointer("/data/documentMetadataValidation/blockedActions")
    .and_then(Value::as_array)
    .expect("blocked actions");
  assert!(
    blocked_actions.iter().any(|value| value == "export_pdf"),
    "export_pdf must be blocked by canonical validity state: {body}"
  );
  let errors = body
    .pointer("/data/documentMetadataValidation/errors")
    .and_then(Value::as_array)
    .expect("validation errors");
  assert!(
    errors.iter().any(|error| {
      error["code"] == "DOCUMENT_VALIDITY_EXPIRED" && error["key"] == "validUntil" && error["severity"] == "error"
    }),
    "native validation must expose the policy issue from canonical docs.valid_until: {body}"
  );
  assert_eq!(
    body
      .pointer("/data/documentMetadataValidation/warnings")
      .and_then(Value::as_array)
      .map(Vec::len),
    Some(0),
    "export-specific expired validity is an error, not a warning: {body}"
  );

  crate::helpers::cleanup_users(&pool, &[owner_id]).await;
}

#[tokio::test]
async fn inv_docmeta_gql03_set_metadata_persists_canonical_head_and_audience() {
  let (app, pool, auth_store) = crate::helpers::setup_app().await;
  let (owner_id, owner_session) = crate::helpers::seed_user(&pool, &auth_store, "docmeta-owner-gql03").await;
  let (previous_updater_id, _) = crate::helpers::seed_user(&pool, &auth_store, "docmeta-prev-updater-gql03").await;
  let workspace_id = crate::helpers::create_workspace(&pool, owner_id).await;
  set_effective_org_field_enabled(&pool, workspace_id, owner_id, "documentNumber", true).await;
  let doc_id = crate::helpers::create_doc(&pool, workspace_id, owner_id).await;
  sqlx::query("UPDATE docs SET updated_by = $2 WHERE id = $1")
    .bind(doc_id)
    .bind(previous_updater_id)
    .execute(&pool)
    .await
    .expect("seed distinct content updater");
  let before_updated_at: DateTime<Utc> = sqlx::query_scalar("SELECT updated_at FROM docs WHERE id = $1")
    .bind(doc_id)
    .fetch_one(&pool)
    .await
    .expect("read content updated_at before metadata mutation");
  let before_revision: i64 = sqlx::query_scalar("SELECT metadata_revision FROM docs WHERE id = $1")
    .bind(doc_id)
    .fetch_one(&pool)
    .await
    .expect("read projection revision before metadata mutation");
  let document_type_id = reference_id(&pool, "document_type_definition", "concept").await;
  let classification_id = reference_id(&pool, "document_classification_definition", "internal").await;
  let language_id = reference_id(&pool, "language_definition", "de").await;
  let internal_audience_id = reference_id(&pool, "document_audience_definition", "internal").await;
  let customer_audience_id = reference_id(&pool, "document_audience_definition", "customer").await;

  let body = crate::helpers::gql_with_headers(
    &app,
    owner_session,
    json!({
      "query": "mutation M($workspaceId: ID!, $docId: ID!, $input: SetDocumentMetadataInput!) { setDocumentMetadata(workspaceId: $workspaceId, docId: $docId, input: $input) { metadata { metadataRevision metadataUpdatedBy fields { key source reference { key label } textValue } audience { source value { key } } } } }",
      "variables": {
        "workspaceId": workspace_id.to_string(),
        "docId": doc_id.to_string(),
        "input": {
          "documentTypeId": document_type_id.to_string(),
          "classificationId": classification_id.to_string(),
          "languageId": language_id.to_string(),
          "documentNumber": "DOC-META-42",
          "audienceIds": [internal_audience_id.to_string(), customer_audience_id.to_string()]
        }
      }
    }),
    &[("x-myoxus-client-format", "myoxus-native")],
  )
  .await;

  assert!(body.get("errors").is_none(), "setDocumentMetadata failed: {body}");
  let fields = body
    .pointer("/data/setDocumentMetadata/metadata/fields")
    .and_then(Value::as_array)
    .expect("fields");
  assert!(
    fields
      .iter()
      .any(|attr| attr["key"] == "documentNumber" && attr["textValue"] == "DOC-META-42"),
    "documentNumber must be read from docs.document_number: {body}"
  );
  assert!(
    fields
      .iter()
      .any(|attr| attr["key"] == "classification" && attr["reference"]["key"] == "internal"),
    "classification must be read from canonical classification reference: {body}"
  );
  let audience = body
    .pointer("/data/setDocumentMetadata/metadata/audience")
    .and_then(Value::as_array)
    .expect("audience");
  assert_eq!(audience.len(), 2, "audience is many-valued and canonical: {body}");
  assert_eq!(
    body
      .pointer("/data/setDocumentMetadata/metadata/metadataRevision")
      .and_then(Value::as_i64),
    Some(before_revision + 1),
    "one atomic metadata mutation must produce exactly one metadata revision even when head fields and audience change together: {body}"
  );
  assert_eq!(
    body
      .pointer("/data/setDocumentMetadata/metadata/metadataUpdatedBy")
      .and_then(Value::as_str),
    Some(owner_id.to_string().as_str())
  );
  let (updated_by, after_updated_at): (Option<Uuid>, DateTime<Utc>) =
    sqlx::query_as("SELECT updated_by, updated_at FROM docs WHERE id = $1")
      .bind(doc_id)
      .fetch_one(&pool)
      .await
      .expect("read content update markers");
  assert_eq!(
    updated_by,
    Some(previous_updater_id),
    "metadata mutation must not overwrite docs.updated_by"
  );
  assert_eq!(
    after_updated_at, before_updated_at,
    "metadata mutation must not touch docs.updated_at; metadata_revision is the freshness marker"
  );
  crate::helpers::cleanup_users(&pool, &[owner_id, previous_updater_id]).await;
}

#[tokio::test]
async fn inv_docmeta_gql04_expected_revision_conflict_blocks_write() {
  let (app, pool, auth_store) = crate::helpers::setup_app().await;
  let (owner_id, owner_session) = crate::helpers::seed_user(&pool, &auth_store, "docmeta-owner-gql04").await;
  let workspace_id = crate::helpers::create_workspace(&pool, owner_id).await;
  set_effective_org_field_enabled(&pool, workspace_id, owner_id, "documentNumber", true).await;
  let doc_id = crate::helpers::create_doc(&pool, workspace_id, owner_id).await;
  let classification_id = reference_id(&pool, "document_classification_definition", "internal").await;

  sqlx::query("UPDATE docs SET document_number = 'EXISTING', metadata_updated_by = $2 WHERE id = $1")
    .bind(doc_id)
    .bind(owner_id)
    .execute(&pool)
    .await
    .expect("seed metadata revision");
  let current_revision: i64 = sqlx::query_scalar("SELECT metadata_revision FROM docs WHERE id = $1")
    .bind(doc_id)
    .fetch_one(&pool)
    .await
    .expect("read seeded revision");
  let initial_classification_id: Option<Uuid> = sqlx::query_scalar("SELECT classification_id FROM docs WHERE id = $1")
    .bind(doc_id)
    .fetch_one(&pool)
    .await
    .expect("read initial classification");

  let body = crate::helpers::gql_with_headers(
    &app,
    owner_session,
    json!({
      "query": "mutation M($workspaceId: ID!, $docId: ID!, $input: SetDocumentMetadataInput!) { setDocumentMetadata(workspaceId: $workspaceId, docId: $docId, input: $input) { metadata { metadataRevision } } }",
      "variables": {
        "workspaceId": workspace_id.to_string(),
        "docId": doc_id.to_string(),
        "input": {
          "expectedMetadataRevision": current_revision - 1,
          "classificationId": classification_id.to_string()
        }
      }
    }),
    &[("x-myoxus-client-format", "myoxus-native")],
  )
  .await;

  assert_eq!(
    error_code(&body),
    Some("DOCUMENT_METADATA_REVISION_CONFLICT"),
    "stale expectedMetadataRevision must reject atomically: {body}"
  );
  let persisted: (i64, Option<Uuid>) =
    sqlx::query_as("SELECT metadata_revision, classification_id FROM docs WHERE id = $1")
      .bind(doc_id)
      .fetch_one(&pool)
      .await
      .expect("read metadata after rejected patch");
  assert_eq!(
    persisted.0, current_revision,
    "conflict must not bump metadata revision"
  );
  assert_eq!(
    persisted.1, initial_classification_id,
    "conflict must not overwrite the materialized default classification"
  );

  crate::helpers::cleanup_users(&pool, &[owner_id]).await;
}

#[tokio::test]
async fn inv_docmeta_gql05_invalid_reference_reports_reference_error() {
  let (app, pool, auth_store) = crate::helpers::setup_app().await;
  let (owner_id, owner_session) = crate::helpers::seed_user(&pool, &auth_store, "docmeta-owner-gql05").await;
  let workspace_id = crate::helpers::create_workspace(&pool, owner_id).await;
  let doc_id = crate::helpers::create_doc(&pool, workspace_id, owner_id).await;
  let missing_reference_id = Uuid::new_v4();
  let initial_classification_id: Option<Uuid> = sqlx::query_scalar("SELECT classification_id FROM docs WHERE id = $1")
    .bind(doc_id)
    .fetch_one(&pool)
    .await
    .expect("read initial classification");
  let before_revision: i64 = sqlx::query_scalar("SELECT metadata_revision FROM docs WHERE id = $1")
    .bind(doc_id)
    .fetch_one(&pool)
    .await
    .expect("read revision before rejected reference");

  let body = crate::helpers::gql_with_headers(
    &app,
    owner_session,
    json!({
      "query": "mutation M($workspaceId: ID!, $docId: ID!, $input: SetDocumentMetadataInput!) { setDocumentMetadata(workspaceId: $workspaceId, docId: $docId, input: $input) { metadata { metadataRevision } } }",
      "variables": {
        "workspaceId": workspace_id.to_string(),
        "docId": doc_id.to_string(),
        "input": {
          "classificationId": missing_reference_id.to_string()
        }
      }
    }),
    &[("x-myoxus-client-format", "myoxus-native")],
  )
  .await;

  assert_eq!(
    error_code(&body),
    Some("DOCUMENT_METADATA_REFERENCE_NOT_FOUND"),
    "missing reference ids must not be reported as revision conflicts: {body}"
  );
  let persisted: (i64, Option<Uuid>) =
    sqlx::query_as("SELECT metadata_revision, classification_id FROM docs WHERE id = $1")
      .bind(doc_id)
      .fetch_one(&pool)
      .await
      .expect("read metadata after rejected reference");
  assert_eq!(
    persisted.0, before_revision,
    "invalid reference must not bump metadata revision"
  );
  assert_eq!(
    persisted.1, initial_classification_id,
    "invalid reference must not overwrite the materialized default classification"
  );

  crate::helpers::cleanup_users(&pool, &[owner_id]).await;
}

#[tokio::test]
async fn inv_docmeta_gql05b_journal_calendar_subsystem_is_writable_with_doc_update_permission() {
  let (app, pool, auth_store) = crate::helpers::setup_app().await;
  let (owner_id, owner_session) = crate::helpers::seed_user(&pool, &auth_store, "docmeta-owner-gql05b").await;
  let workspace_id = crate::helpers::create_workspace(&pool, owner_id).await;
  let doc_id = crate::helpers::create_doc(&pool, workspace_id, owner_id).await;

  let body = crate::helpers::gql_with_headers(
    &app,
    owner_session,
    json!({
      "query": "mutation M($workspaceId: ID!, $docId: ID!, $input: SetDocumentMetadataInput!) { setDocumentMetadata(workspaceId: $workspaceId, docId: $docId, input: $input) { metadata { metadataRevision journal { journalDate } } } }",
      "variables": {
        "workspaceId": workspace_id.to_string(),
        "docId": doc_id.to_string(),
        "input": {
          "journalDate": "2026-05-25"
        }
      }
    }),
    &[("x-myoxus-client-format", "myoxus-native")],
  )
  .await;

  assert!(
    body.get("errors").is_none(),
    "journal calendar subsystem metadata write failed: {body}"
  );
  assert_eq!(
    body
      .pointer("/data/setDocumentMetadata/metadata/journal/journalDate")
      .and_then(Value::as_str),
    Some("2026-05-25"),
    "journalDate must be returned through the native projection after a subsystem write: {body}"
  );
  let persisted: Option<String> = sqlx::query_scalar("SELECT journal_date::text FROM docs WHERE id = $1")
    .bind(doc_id)
    .fetch_one(&pool)
    .await
    .expect("read persisted journal date");
  assert_eq!(
    persisted.as_deref(),
    Some("2026-05-25"),
    "journal calendar subsystem writes must persist docs.journal_date"
  );
  crate::helpers::cleanup_users(&pool, &[owner_id]).await;
}

#[tokio::test]
async fn inv_docmeta_gql05c_system_facts_are_not_writable_via_metadata_input() {
  let (app, pool, auth_store) = crate::helpers::setup_app().await;
  let (owner_id, owner_session) = crate::helpers::seed_user(&pool, &auth_store, "docmeta-owner-gql05c").await;
  let workspace_id = crate::helpers::create_workspace(&pool, owner_id).await;
  let doc_id = crate::helpers::create_doc(&pool, workspace_id, owner_id).await;
  let before = sqlx::query("SELECT created_at, created_by, updated_at, updated_by FROM docs WHERE id = $1")
    .bind(doc_id)
    .fetch_one(&pool)
    .await
    .expect("read system facts before rejected patch");
  let before_created_at: DateTime<Utc> = before.get("created_at");
  let before_created_by: Option<Uuid> = before.get("created_by");
  let before_updated_at: DateTime<Utc> = before.get("updated_at");
  let before_updated_by: Option<Uuid> = before.get("updated_by");

  let body = crate::helpers::gql_with_headers(
    &app,
    owner_session,
    json!({
      "query": "mutation M($workspaceId: ID!, $docId: ID!, $input: SetDocumentMetadataInput!) { setDocumentMetadata(workspaceId: $workspaceId, docId: $docId, input: $input) { metadata { metadataRevision } } }",
      "variables": {
        "workspaceId": workspace_id.to_string(),
        "docId": doc_id.to_string(),
        "input": {
          "createdAt": "2001-01-01T00:00:00Z",
          "createdBy": Uuid::new_v4().to_string(),
          "updatedAt": "2001-01-02T00:00:00Z",
          "updatedBy": Uuid::new_v4().to_string()
        }
      }
    }),
    &[("x-myoxus-client-format", "myoxus-native")],
  )
  .await;

  assert!(
    body.get("errors").is_some(),
    "system fields must not be accepted by SetDocumentMetadataInput: {body}"
  );
  assert!(
    body["errors"][0]["message"].as_str().is_some_and(|message| {
      ["createdAt", "createdBy", "updatedAt", "updatedBy"]
        .iter()
        .any(|field| message.contains(field))
    }),
    "GraphQL validation must reject unknown system input fields, got: {body}"
  );
  let after = sqlx::query("SELECT created_at, created_by, updated_at, updated_by FROM docs WHERE id = $1")
    .bind(doc_id)
    .fetch_one(&pool)
    .await
    .expect("read system facts after rejected patch");
  assert_eq!(after.get::<DateTime<Utc>, _>("created_at"), before_created_at);
  assert_eq!(after.get::<Option<Uuid>, _>("created_by"), before_created_by);
  assert_eq!(after.get::<DateTime<Utc>, _>("updated_at"), before_updated_at);
  assert_eq!(after.get::<Option<Uuid>, _>("updated_by"), before_updated_by);

  crate::helpers::cleanup_users(&pool, &[owner_id]).await;
}

#[tokio::test]
async fn inv_docmeta_gql05d_field_policy_errors_are_specific_and_atomic() {
  let (app, pool, auth_store) = crate::helpers::setup_app().await;
  let (owner_id, owner_session) = crate::helpers::seed_user(&pool, &auth_store, "docmeta-owner-gql05d").await;
  let (collaborator_id, collaborator_session) =
    crate::helpers::seed_user(&pool, &auth_store, "docmeta-collab-gql05d").await;
  let workspace_id = crate::helpers::create_workspace(&pool, owner_id).await;
  let doc_id = crate::helpers::create_doc(&pool, workspace_id, owner_id).await;
  sqlx::query(
    "INSERT INTO workspace_memberships (workspace_id, user_id, role, status, joined_at) \
     VALUES ($1, $2, 'Collaborator', 'Accepted', now())",
  )
  .bind(workspace_id)
  .bind(collaborator_id)
  .execute(&pool)
  .await
  .expect("add collaborator");
  let initial_retention_policy_id: Option<Uuid> =
    sqlx::query_scalar("SELECT retention_policy_id FROM docs WHERE id = $1")
      .bind(doc_id)
      .fetch_one(&pool)
      .await
      .expect("read initial retention policy");
  let before_revision: i64 = sqlx::query_scalar("SELECT metadata_revision FROM docs WHERE id = $1")
    .bind(doc_id)
    .fetch_one(&pool)
    .await
    .expect("read revision before rejected policy mutations");
  let retention_policy_id = reference_id(&pool, "document_retention_policy_definition", "short_lived").await;

  let locked = crate::helpers::gql_with_headers(
    &app,
    collaborator_session,
    json!({
      "query": "mutation M($workspaceId: ID!, $docId: ID!, $input: SetDocumentMetadataInput!) { setDocumentMetadata(workspaceId: $workspaceId, docId: $docId, input: $input) { metadata { metadataRevision } } }",
      "variables": {
        "workspaceId": workspace_id.to_string(),
        "docId": doc_id.to_string(),
        "input": {
          "retentionPolicyId": retention_policy_id.to_string(),
          "documentNumber": "SHOULD-NOT-PERSIST"
        }
      }
    }),
    &[("x-myoxus-client-format", "myoxus-native")],
  )
  .await;
  assert_eq!(
    error_code(&locked),
    Some("DOCUMENT_METADATA_FIELD_LOCKED"),
    "workspace-admin-only metadata must reject collaborators before any partial write: {locked}"
  );
  let after_locked: (i64, Option<String>, Option<Uuid>) =
    sqlx::query_as("SELECT metadata_revision, document_number, retention_policy_id FROM docs WHERE id = $1")
      .bind(doc_id)
      .fetch_one(&pool)
      .await
      .expect("read after locked mutation");
  assert_eq!(
    after_locked.0, before_revision,
    "locked mutation must not bump metadata revision"
  );
  assert_eq!(after_locked.1, None, "locked mutation must not persist sibling fields");
  assert_eq!(
    after_locked.2, initial_retention_policy_id,
    "locked mutation must not persist the protected field"
  );

  set_effective_org_field_enabled(&pool, workspace_id, owner_id, "documentNumber", false).await;
  let disabled = crate::helpers::gql_with_headers(
    &app,
    owner_session,
    json!({
      "query": "mutation M($workspaceId: ID!, $docId: ID!, $input: SetDocumentMetadataInput!) { setDocumentMetadata(workspaceId: $workspaceId, docId: $docId, input: $input) { metadata { metadataRevision } } }",
      "variables": {
        "workspaceId": workspace_id.to_string(),
        "docId": doc_id.to_string(),
        "input": {
          "documentNumber": "DISABLED-SHOULD-NOT-PERSIST"
        }
      }
    }),
    &[("x-myoxus-client-format", "myoxus-native")],
  )
  .await;
  assert_eq!(
    error_code(&disabled),
    Some("DOCUMENT_METADATA_FIELD_DISABLED"),
    "organization-disabled metadata fields must use a distinct code: {disabled}"
  );
  let after_disabled: (i64, Option<String>) =
    sqlx::query_as("SELECT metadata_revision, document_number FROM docs WHERE id = $1")
      .bind(doc_id)
      .fetch_one(&pool)
      .await
      .expect("read after disabled mutation");
  assert_eq!(
    after_disabled.0, before_revision,
    "disabled mutation must not bump metadata revision"
  );
  assert_eq!(
    after_disabled.1, None,
    "disabled mutation must not persist the disabled field"
  );
  set_effective_org_field_enabled(&pool, workspace_id, owner_id, "documentNumber", true).await;

  crate::helpers::cleanup_users(&pool, &[owner_id, collaborator_id]).await;
}

#[tokio::test]
async fn inv_docmeta_gql05e_permission_denied_uses_metadata_contract_code() {
  let (app, pool, auth_store) = crate::helpers::setup_app().await;
  let (owner_id, _) = crate::helpers::seed_user(&pool, &auth_store, "docmeta-owner-gql05e").await;
  let (outsider_id, outsider_session) = crate::helpers::seed_user(&pool, &auth_store, "docmeta-outsider-gql05e").await;
  let workspace_id = crate::helpers::create_workspace(&pool, owner_id).await;
  set_effective_org_field_enabled(&pool, workspace_id, owner_id, "documentNumber", true).await;
  let doc_id = crate::helpers::create_doc(&pool, workspace_id, owner_id).await;
  let before_revision: i64 = sqlx::query_scalar("SELECT metadata_revision FROM docs WHERE id = $1")
    .bind(doc_id)
    .fetch_one(&pool)
    .await
    .expect("read revision before denied metadata mutation");

  let denied = crate::helpers::gql_with_headers(
    &app,
    outsider_session,
    json!({
      "query": "mutation M($workspaceId: ID!, $docId: ID!, $input: SetDocumentMetadataInput!) { setDocumentMetadata(workspaceId: $workspaceId, docId: $docId, input: $input) { metadata { metadataRevision } } }",
      "variables": {
        "workspaceId": workspace_id.to_string(),
        "docId": doc_id.to_string(),
        "input": {
          "documentNumber": "OUTSIDER-SHOULD-NOT-PERSIST"
        }
      }
    }),
    &[("x-myoxus-client-format", "myoxus-native")],
  )
  .await;
  assert_eq!(
    error_code(&denied),
    Some("DOCUMENT_METADATA_PERMISSION_DENIED"),
    "native metadata resolvers must not leak generic ACTION_FORBIDDEN codes: {denied}"
  );
  let after_denied: (i64, Option<String>) =
    sqlx::query_as("SELECT metadata_revision, document_number FROM docs WHERE id = $1")
      .bind(doc_id)
      .fetch_one(&pool)
      .await
      .expect("read after denied mutation");
  assert_eq!(
    after_denied.0, before_revision,
    "denied mutation must not bump metadata revision"
  );
  assert_eq!(
    after_denied.1, None,
    "denied mutation must not persist document metadata"
  );

  crate::helpers::cleanup_users(&pool, &[owner_id, outsider_id]).await;
}

#[tokio::test]
async fn inv_docmeta_gql05c_responsible_user_must_be_workspace_valid() {
  let (app, pool, auth_store) = crate::helpers::setup_app().await;
  let (owner_id, owner_session) = crate::helpers::seed_user(&pool, &auth_store, "docmeta-owner-gql05c").await;
  let (external_id, _) = crate::helpers::seed_user(&pool, &auth_store, "docmeta-external-gql05c").await;
  let workspace_id = crate::helpers::create_workspace(&pool, owner_id).await;
  let doc_id = crate::helpers::create_doc(&pool, workspace_id, owner_id).await;
  let before_revision: i64 = sqlx::query_scalar("SELECT metadata_revision FROM docs WHERE id = $1")
    .bind(doc_id)
    .fetch_one(&pool)
    .await
    .expect("read revision before invalid responsible mutation");

  let rejected = crate::helpers::gql_with_headers(
    &app,
    owner_session,
    json!({
      "query": "mutation M($workspaceId: ID!, $docId: ID!, $input: SetDocumentMetadataInput!) { setDocumentMetadata(workspaceId: $workspaceId, docId: $docId, input: $input) { metadata { metadataRevision } } }",
      "variables": {
        "workspaceId": workspace_id.to_string(),
        "docId": doc_id.to_string(),
        "input": {
          "responsibleUserId": external_id.to_string()
        }
      }
    }),
    &[("x-myoxus-client-format", "myoxus-native")],
  )
  .await;
  assert_eq!(
    error_code(&rejected),
    Some("DOCUMENT_METADATA_RESPONSIBLE_INVALID"),
    "responsibleUserId must be an active user in the workspace/organization scope: {rejected}"
  );
  let rejected_state: (i64, Option<Uuid>) =
    sqlx::query_as("SELECT metadata_revision, responsible_user_id FROM docs WHERE id = $1")
      .bind(doc_id)
      .fetch_one(&pool)
      .await
      .expect("read metadata after rejected responsible patch");
  assert_eq!(
    rejected_state.0, before_revision,
    "invalid responsible patch must not bump metadata revision"
  );
  assert_eq!(
    rejected_state.1,
    Some(owner_id),
    "invalid responsible patch must keep the materialized owner fallback"
  );

  sqlx::query(
    "INSERT INTO workspace_memberships (workspace_id, user_id, role, status, joined_at) \
     VALUES ($1, $2, 'Collaborator', 'Accepted', now())",
  )
  .bind(workspace_id)
  .bind(external_id)
  .execute(&pool)
  .await
  .expect("add external user to workspace");

  let accepted = crate::helpers::gql_with_headers(
    &app,
    owner_session,
    json!({
      "query": "mutation M($workspaceId: ID!, $docId: ID!, $input: SetDocumentMetadataInput!) { setDocumentMetadata(workspaceId: $workspaceId, docId: $docId, input: $input) { metadata { metadataRevision fields { key source userId } } } }",
      "variables": {
        "workspaceId": workspace_id.to_string(),
        "docId": doc_id.to_string(),
        "input": {
          "responsibleUserId": external_id.to_string()
        }
      }
    }),
    &[("x-myoxus-client-format", "myoxus-native")],
  )
  .await;
  assert!(
    accepted.get("errors").is_none(),
    "workspace-scoped responsibleUserId must be accepted: {accepted}"
  );
  let fields = accepted
    .pointer("/data/setDocumentMetadata/metadata/fields")
    .and_then(Value::as_array)
    .expect("fields after responsible patch");
  assert!(
    fields.iter().any(|item| item["key"] == "responsible"
      && item["userId"] == external_id.to_string()
      && item["source"] == "DOCUMENT"),
    "accepted responsible patch must persist as canonical document metadata: {accepted}"
  );

  crate::helpers::cleanup_users(&pool, &[owner_id, external_id]).await;
}

#[tokio::test]
async fn inv_docmeta_gql06_native_subsystem_fields_roundtrip_and_bump_freshness() {
  let (app, pool, auth_store) = crate::helpers::setup_app().await;
  let (owner_id, owner_session) = crate::helpers::seed_user(&pool, &auth_store, "docmeta-owner-gql06").await;
  let workspace_id = crate::helpers::create_workspace(&pool, owner_id).await;
  let doc_id = crate::helpers::create_doc(&pool, workspace_id, owner_id).await;
  let before_updated_at: DateTime<Utc> = sqlx::query_scalar("SELECT updated_at FROM docs WHERE id = $1")
    .bind(doc_id)
    .fetch_one(&pool)
    .await
    .expect("read content updated_at before subsystem mutation");
  let before_projection = crate::helpers::gql_with_headers(
    &app,
    owner_session,
    json!({
      "query": "query Q($workspaceId: ID!, $docId: ID!) { documentMetadata(workspaceId: $workspaceId, docId: $docId) { projectionVersion metadataRevision } }",
      "variables": { "workspaceId": workspace_id.to_string(), "docId": doc_id.to_string() }
    }),
    &[("x-myoxus-client-format", "myoxus-native")],
  )
  .await;
  assert!(
    before_projection.get("errors").is_none(),
    "native projection read before subsystem write failed: {before_projection}"
  );
  let before_projection_version = before_projection
    .pointer("/data/documentMetadata/projectionVersion")
    .and_then(Value::as_str)
    .expect("projection version before subsystem write")
    .to_string();
  let before_revision = before_projection
    .pointer("/data/documentMetadata/metadataRevision")
    .and_then(Value::as_i64)
    .expect("metadata revision before subsystem write");

  let body = crate::helpers::gql_with_headers(
    &app,
    owner_session,
    json!({
      "query": "mutation M($workspaceId: ID!, $docId: ID!, $input: SetDocumentMetadataInput!) { setDocumentMetadata(workspaceId: $workspaceId, docId: $docId, input: $input) { metadata { projectionVersion metadataRevision template { state category tags } presentation { primaryMode pageWidth edgelessColorTheme } integration { integrationType } } } }",
      "variables": {
        "workspaceId": workspace_id.to_string(),
        "docId": doc_id.to_string(),
        "input": {
          "templateState": "managed",
          "templateOrigin": "custom",
          "templateCategory": "building-blocks",
          "templateTags": ["project"],
          "primaryMode": "edgeless",
          "pageWidth": "fullWidth",
          "edgelessColorTheme": "system",
          "integrationType": "readwise"
        }
      }
    }),
    &[("x-myoxus-client-format", "myoxus-native")],
  )
  .await;

  assert!(
    body.get("errors").is_none(),
    "subsystem metadata mutation failed: {body}"
  );
  assert_eq!(
    body
      .pointer("/data/setDocumentMetadata/metadata/template/state")
      .and_then(Value::as_str),
    Some("managed"),
    "template state must come from document_template_state: {body}"
  );
  assert_eq!(
    body
      .pointer("/data/setDocumentMetadata/metadata/presentation/primaryMode")
      .and_then(Value::as_str),
    Some("edgeless"),
    "presentation primaryMode must come from document_presentation_state: {body}"
  );
  assert_eq!(
    body
      .pointer("/data/setDocumentMetadata/metadata/presentation/pageWidth")
      .and_then(Value::as_str),
    Some("fullWidth"),
    "presentation pageWidth must come from document_presentation_state: {body}"
  );
  assert_eq!(
    body
      .pointer("/data/setDocumentMetadata/metadata/integration/integrationType")
      .and_then(Value::as_str),
    Some("readwise"),
    "integrationType must come from document_integration_state: {body}"
  );
  let revision = body
    .pointer("/data/setDocumentMetadata/metadata/metadataRevision")
    .and_then(Value::as_i64)
    .expect("metadata revision");
  assert!(
    revision >= before_revision + 3,
    "template, presentation and integration subsystem writes must advance metadataRevision; got {revision}: {body}"
  );
  let mutation_projection_version = body
    .pointer("/data/setDocumentMetadata/metadata/projectionVersion")
    .and_then(Value::as_str)
    .expect("projection version after subsystem mutation");
  assert_ne!(
    mutation_projection_version, before_projection_version,
    "subsystem metadata writes must change projectionVersion for client freshness without using docs.updated_at"
  );
  let after_updated_at: DateTime<Utc> = sqlx::query_scalar("SELECT updated_at FROM docs WHERE id = $1")
    .bind(doc_id)
    .fetch_one(&pool)
    .await
    .expect("read content updated_at after subsystem mutation");
  assert_eq!(
    after_updated_at, before_updated_at,
    "subsystem metadata writes must not touch docs.updated_at; projectionVersion/metadataRevision are the freshness markers"
  );

  let read_back = crate::helpers::gql_with_headers(
    &app,
    owner_session,
    json!({
      "query": "query Q($workspaceId: ID!, $docId: ID!) { documentMetadata(workspaceId: $workspaceId, docId: $docId) { projectionVersion metadataRevision template { state category tags } presentation { primaryMode pageWidth edgelessColorTheme } integration { integrationType } } }",
      "variables": { "workspaceId": workspace_id.to_string(), "docId": doc_id.to_string() }
    }),
    &[("x-myoxus-client-format", "myoxus-native")],
  )
  .await;
  assert!(
    read_back.get("errors").is_none(),
    "native subsystem read failed: {read_back}"
  );
  assert_eq!(
    read_back
      .pointer("/data/documentMetadata/presentation/edgelessColorTheme")
      .and_then(Value::as_str),
    Some("system"),
    "native read must expose the same canonical subsystem projection: {read_back}"
  );
  assert_eq!(
    read_back
      .pointer("/data/documentMetadata/projectionVersion")
      .and_then(Value::as_str),
    Some(mutation_projection_version),
    "fresh read must expose the same subsystem-driven projectionVersion returned by the write: {read_back}"
  );

  assert_eq!(
    read_back.pointer("/data/documentMetadata/template"),
    Some(&json!({"state": "managed", "category": "building-blocks", "tags": ["project"]})),
    "custom classification must round-trip through the acknowledged metadata head"
  );

  crate::helpers::cleanup_users(&pool, &[owner_id]).await;
}

/// DRV10-04: Starting a review on a `review`-schema document captures an immediate
/// diffable review-start snapshot and transitions status `draft -> in_review`;
/// approving transitions `in_review -> approved`, creates and pins exactly ONE
/// named version (even with `creates_version = 'required'`), and honors
/// `createHandoverTask = false`; requesting changes transitions `in_review -> in_revision`
/// and creates a document-titled revision follow-up task.
#[test]
fn document_review_stage2_snapshot_status_transitions_and_pinned_single_version() {
  crate::helpers::block_on_large_stack("drv10-04-stage2-review", || async {
    use futures_util::FutureExt;
    use myoxus_application::{
      doc::document_fragment_from_markdown, workspace_automation::runtime::WorkspaceAutomationRuntime,
    };
    use myoxus_infrastructure::workflow_runtime::GlirulusWorkspaceAutomationRuntime;
    use std::{panic::AssertUnwindSafe, sync::Arc, time::Duration as StdDuration};

    let (_, pool, auth, state) = crate::helpers::setup_app_with_template_registry_and_sql_notifications_state().await;
    let (requester, requester_session) = crate::helpers::seed_user(&pool, &auth, "drv10-04-req").await;
    let (reviewer, reviewer_session) = crate::helpers::seed_user(&pool, &auth, "drv10-04-rev").await;
    let workspace = crate::helpers::create_workspace(&pool, requester).await;
    sqlx::query(
      "INSERT INTO workspace_memberships (workspace_id, user_id, role, status, joined_at) \
       VALUES ($1, $2, 'Collaborator', 'Accepted', now())",
    )
    .bind(workspace)
    .bind(reviewer)
    .execute(&pool)
    .await
    .unwrap();

    let automation = state.workspace_automation_service().unwrap().as_ref().clone();
    let runtime = Arc::new(GlirulusWorkspaceAutomationRuntime::new(
      pool.clone(),
      automation.native_executor(),
    ));
    let state = state.with_workspace_automation_service(Arc::new(automation.with_runtime(runtime.clone())));
    runtime.readiness().await.unwrap();
    runtime.start().await.unwrap();
    let app = myoxus_api::build_router_for_integration_tests(state.clone());
    let mut runs: Vec<Uuid> = Vec::new();

    let result = AssertUnwindSafe(async {
      state
        .workspace()
        .seed_root_doc(workspace, requester, yjs::create_initial_workspace_doc("DRV10-04"))
        .await
        .unwrap();

      // Enable the built-in `review` status schema and its default `draft` status on the workspace.
      let (review_schema_id, review_draft_status_id): (Uuid, Uuid) = sqlx::query_as(
        "SELECT s.id, v.id \
         FROM document_status_schema s \
         JOIN document_status_value v ON v.schema_id = s.id \
         WHERE s.key = 'review' AND v.key = 'draft'",
      )
      .fetch_one(&pool)
      .await
      .unwrap();
      sqlx::query(
        "INSERT INTO document_workspace_settings (workspace_id, status_schema_id, default_status_id, updated_by) \
         VALUES ($1, $2, $3, $4) \
         ON CONFLICT (workspace_id) DO UPDATE \
           SET status_schema_id = EXCLUDED.status_schema_id, \
               default_status_id = EXCLUDED.default_status_id, \
               updated_by = EXCLUDED.updated_by",
      )
      .bind(workspace)
      .bind(review_schema_id)
      .bind(review_draft_status_id)
      .bind(requester)
      .execute(&pool)
      .await
      .unwrap();

      let doc_a = state
        .doc()
        .create_page_lifecycle(
          workspace,
          requester,
          Some("Release SOP".into()),
          Some(document_fragment_from_markdown("Step 1: Verify canary health.").unwrap()),
        )
        .await
        .unwrap();
      let doc_b = state
        .doc()
        .create_page_lifecycle(
          workspace,
          requester,
          Some("Incident Runbook".into()),
          Some(document_fragment_from_markdown("Step 1: Isolate affected nodes.").unwrap()),
        )
        .await
        .unwrap();

      let dest_db: Uuid = sqlx::query_scalar(
        "SELECT id FROM workspace_databases WHERE workspace_id = $1 AND system_role = 'workspace_tasks'",
      )
      .bind(workspace)
      .fetch_one(&pool)
      .await
      .unwrap();

      let pkg_res = crate::helpers::gql(
        &app,
        requester_session,
        json!({
          "query": "query($w:String!){ workspace(id:$w){ assistantPackages(context:TaskContainerAssistance){ identity{ id version digest } } } }",
          "variables": { "w": workspace }
        }),
      )
      .await;
      let review_identity = pkg_res["data"]["workspace"]["assistantPackages"]
        .as_array()
        .unwrap()
        .iter()
        .find(|p| p["identity"]["id"] == "myoxus.assistant.document-review")
        .expect("document-review assistant package")["identity"]
        .clone();
      assert_eq!(review_identity["version"], "1.1.0");

      let deadline = (Utc::now() + Duration::days(5)).to_rfc3339();
      let make_answers = |doc_id: Uuid, title: &str, create_handover: bool| {
        json!({
          "document": { "kind": "document", "value": doc_id },
          "reviewer": { "kind": "members", "value": [reviewer] },
          "destination": { "kind": "databaseDestination", "value": dest_db },
          "title": { "kind": "text", "value": title },
          "deadline": { "kind": "dateTime", "value": { "start": deadline, "end": null, "allDay": false, "timeZone": "UTC" } },
          "autoTransitionStatus": { "kind": "boolean", "value": true },
          "autoVersionOnApproval": { "kind": "boolean", "value": true },
          "createHandoverTask": { "kind": "boolean", "value": create_handover }
        })
      };

      const PREPARE: &str = "query($w:String!,$input:PrepareDocumentReviewInput!){ workspace(id:$w){ prepareDocumentReview(input:$input){ planDigest executionAvailable autoTransitionStatus autoVersionOnApproval createHandoverTask } } }";
      const START: &str = "mutation($input:StartDocumentReviewInput!){ startDocumentReview(input:$input){ run{ id status } waitId reviewSnapshotId reviewState reviewTaskAvailable followUpTaskAvailable } }";
      const READ: &str = "query($w:String!,$runId:ID!){ workspace(id:$w){ documentReview(runId:$runId){ run{ id status } waitId expectedTaskEditRevision expectedStatusEditRevision currentSourceRevision reviewTaskAvailable followUpTaskAvailable reviewState reviewSnapshotId approvedVersionId approvedVersionHistoryId approvedVersionLabel approvalNote followUpTaskId automationOutcomes{ startStatusOutcome startStatusKey decisionStatusOutcome decisionStatusKey handoverTaskSkipped approvalVersionOutcome } } } }";
      const DECIDE: &str = "mutation($input:DecideDocumentReviewInput!){ decideDocumentReview(input:$input){ run{ id status } reviewState approvalNote } }";

      // ── Scenario 1: Approve (snapshot + draft->in_review->approved + single pinned version + skip handover)
      let answers_a = make_answers(doc_a.document.id, "Review Release SOP", false);
      let prep_a = crate::helpers::gql(
        &app,
        requester_session,
        json!({
          "query": PREPARE,
          "variables": {
            "w": workspace,
            "input": {
              "target": { "databaseId": dest_db },
              "identity": review_identity,
              "answers": answers_a,
              "locale": "en",
              "clientVersion": 1
            }
          }
        }),
      )
      .await;
      assert!(prep_a.get("errors").is_none(), "{prep_a}");
      let digest_a = prep_a["data"]["workspace"]["prepareDocumentReview"]["planDigest"]
        .as_str()
        .unwrap()
        .to_string();

      let start_a = crate::helpers::gql(
        &app,
        requester_session,
        json!({
          "query": START,
          "variables": {
            "input": {
              "workspaceId": workspace,
              "target": { "databaseId": dest_db },
              "requestId": Uuid::new_v4(),
              "identity": review_identity,
              "answers": answers_a,
              "locale": "en",
              "clientVersion": 1,
              "planDigest": digest_a
            }
          }
        }),
      )
      .await;
      assert!(start_a.get("errors").is_none(), "{start_a}");
      let run_a_id = Uuid::parse_str(start_a["data"]["startDocumentReview"]["run"]["id"].as_str().unwrap()).unwrap();
      runs.push(run_a_id);
      let snap_a_id: i64 = start_a["data"]["startDocumentReview"]["reviewSnapshotId"]
        .as_str()
        .expect("immediate review-start snapshot ID")
        .parse()
        .unwrap();
      let snap_a_exists: bool =
        sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM doc_histories WHERE id = $1 AND doc_id = $2)")
          .bind(snap_a_id)
          .bind(doc_a.document.id)
          .fetch_one(&pool)
          .await
          .unwrap();
      assert!(snap_a_exists, "reviewSnapshotId must point to a real diffable doc_histories row");

      // Wait for Glirulus action:0 (review task + draft->in_review transition).
      let ready_a = tokio::time::timeout(StdDuration::from_secs(30), async {
        loop {
          let r = crate::helpers::gql(
            &app,
            reviewer_session,
            json!({ "query": READ, "variables": { "w": workspace, "runId": run_a_id } }),
          )
          .await;
          assert!(r.get("errors").is_none(), "{r}");
          let v = &r["data"]["workspace"]["documentReview"];
          if v["reviewTaskAvailable"] == true {
            return v.clone();
          }
          tokio::time::sleep(StdDuration::from_millis(50)).await;
        }
      })
      .await
      .expect("review task A did not become available");
      assert_eq!(ready_a["automationOutcomes"]["startStatusOutcome"], "Transitioned");
      assert_eq!(ready_a["automationOutcomes"]["startStatusKey"], "in_review");
      let doc_a_status_start: String = sqlx::query_scalar(
        "SELECT v.key FROM docs d JOIN document_status_value v ON v.id = d.status_id WHERE d.id = $1",
      )
      .bind(doc_a.document.id)
      .fetch_one(&pool)
      .await
      .unwrap();
      assert_eq!(doc_a_status_start, "in_review");

      // Approve with optional approval note.
      let decide_a = crate::helpers::gql(
        &app,
        reviewer_session,
        json!({
          "query": DECIDE,
          "variables": {
            "input": {
              "runId": run_a_id,
              "waitId": ready_a["waitId"],
              "requestId": Uuid::new_v4(),
              "expectedDocumentRevision": ready_a["currentSourceRevision"],
              "expectedTaskEditRevision": ready_a["expectedTaskEditRevision"],
              "expectedStatusEditRevision": ready_a["expectedStatusEditRevision"],
              "decision": "Approve",
              "note": "Verified compliance checklist"
            }
          }
        }),
      )
      .await;
      assert!(decide_a.get("errors").is_none(), "{decide_a}");

      // Deliver the committed transactional outbox signal (mirrors outbox worker).
      let sig_a_row: (Uuid, Value) = sqlx::query_as(
        "SELECT id, payload FROM outbox_events \
         WHERE event_type = 'workspace_automation_signal' AND processed_at IS NULL \
           AND payload->'key'->>'runId' = $1",
      )
      .bind(run_a_id.to_string())
      .fetch_one(&pool)
      .await
      .expect("committed outbox signal for review A");
      let sig_a: myoxus_domain::workspace_automation::WorkflowSignalEnvelope =
        serde_json::from_value(sig_a_row.1).unwrap();
      state
        .workspace_automation_service()
        .unwrap()
        .deliver_workflow_signal(sig_a)
        .await
        .unwrap();
      sqlx::query("UPDATE outbox_events SET processed_at = now() WHERE id = $1")
        .bind(sig_a_row.0)
        .execute(&pool)
        .await
        .unwrap();

      let done_a = tokio::time::timeout(StdDuration::from_secs(30), async {
        loop {
          let r = crate::helpers::gql(
            &app,
            requester_session,
            json!({ "query": READ, "variables": { "w": workspace, "runId": run_a_id } }),
          )
          .await;
          assert!(r.get("errors").is_none(), "{r}");
          let v = &r["data"]["workspace"]["documentReview"];
          if v["run"]["status"] == "Succeeded" {
            return v.clone();
          }
          tokio::time::sleep(StdDuration::from_millis(50)).await;
        }
      })
      .await
      .expect("approve workflow A did not succeed");
      assert_eq!(done_a["reviewState"], "Approved");
      assert_eq!(done_a["approvalNote"], "Verified compliance checklist");
      assert_eq!(done_a["followUpTaskAvailable"], false);
      assert_eq!(done_a["automationOutcomes"]["decisionStatusOutcome"], "Transitioned");
      assert_eq!(done_a["automationOutcomes"]["decisionStatusKey"], "approved");
      assert_eq!(done_a["automationOutcomes"]["handoverTaskSkipped"], true);
      assert_eq!(done_a["automationOutcomes"]["approvalVersionOutcome"], "created_and_pinned");
      assert!(done_a["approvedVersionId"].is_string());
      assert!(done_a["approvedVersionHistoryId"].is_string());
      assert!(done_a["approvedVersionLabel"].is_string());

      let doc_a_status_end: String = sqlx::query_scalar(
        "SELECT v.key FROM docs d JOIN document_status_value v ON v.id = d.status_id WHERE d.id = $1",
      )
      .bind(doc_a.document.id)
      .fetch_one(&pool)
      .await
      .unwrap();
      assert_eq!(doc_a_status_end, "approved");

      let (ver_count, all_pinned): (i64, Option<bool>) = sqlx::query_as(
        "SELECT count(*), bool_and(is_pinned) FROM document_version WHERE doc_id = $1",
      )
      .bind(doc_a.document.id)
      .fetch_one(&pool)
      .await
      .unwrap();
      assert_eq!(ver_count, 1, "single-version invariant: must create exactly ONE version on approval");
      assert_eq!(all_pinned, Some(true), "approved version must be pinned");

      // ── Scenario 2: RequestChanges (draft->in_review->in_revision + document-titled revision task)
      let answers_b = make_answers(doc_b.document.id, "Review Incident Runbook", false);
      let prep_b = crate::helpers::gql(
        &app,
        requester_session,
        json!({
          "query": PREPARE,
          "variables": {
            "w": workspace,
            "input": {
              "target": { "databaseId": dest_db },
              "identity": review_identity,
              "answers": answers_b,
              "locale": "en",
              "clientVersion": 1
            }
          }
        }),
      )
      .await;
      assert!(prep_b.get("errors").is_none(), "{prep_b}");
      let digest_b = prep_b["data"]["workspace"]["prepareDocumentReview"]["planDigest"]
        .as_str()
        .unwrap()
        .to_string();

      let start_b = crate::helpers::gql(
        &app,
        requester_session,
        json!({
          "query": START,
          "variables": {
            "input": {
              "workspaceId": workspace,
              "target": { "databaseId": dest_db },
              "requestId": Uuid::new_v4(),
              "identity": review_identity,
              "answers": answers_b,
              "locale": "en",
              "clientVersion": 1,
              "planDigest": digest_b
            }
          }
        }),
      )
      .await;
      assert!(start_b.get("errors").is_none(), "{start_b}");
      let run_b_id = Uuid::parse_str(start_b["data"]["startDocumentReview"]["run"]["id"].as_str().unwrap()).unwrap();
      runs.push(run_b_id);

      let ready_b = tokio::time::timeout(StdDuration::from_secs(30), async {
        loop {
          let r = crate::helpers::gql(
            &app,
            reviewer_session,
            json!({ "query": READ, "variables": { "w": workspace, "runId": run_b_id } }),
          )
          .await;
          assert!(r.get("errors").is_none(), "{r}");
          let v = &r["data"]["workspace"]["documentReview"];
          if v["reviewTaskAvailable"] == true {
            return v.clone();
          }
          tokio::time::sleep(StdDuration::from_millis(50)).await;
        }
      })
      .await
      .expect("review task B did not become available");
      assert_eq!(ready_b["automationOutcomes"]["startStatusKey"], "in_review");

      let decide_b = crate::helpers::gql(
        &app,
        reviewer_session,
        json!({
          "query": DECIDE,
          "variables": {
            "input": {
              "runId": run_b_id,
              "waitId": ready_b["waitId"],
              "requestId": Uuid::new_v4(),
              "expectedDocumentRevision": ready_b["currentSourceRevision"],
              "expectedTaskEditRevision": ready_b["expectedTaskEditRevision"],
              "expectedStatusEditRevision": ready_b["expectedStatusEditRevision"],
              "decision": "RequestChanges",
              "reason": "Add rollback criteria"
            }
          }
        }),
      )
      .await;
      assert!(decide_b.get("errors").is_none(), "{decide_b}");

      let sig_b_row: (Uuid, Value) = sqlx::query_as(
        "SELECT id, payload FROM outbox_events \
         WHERE event_type = 'workspace_automation_signal' AND processed_at IS NULL \
           AND payload->'key'->>'runId' = $1",
      )
      .bind(run_b_id.to_string())
      .fetch_one(&pool)
      .await
      .expect("committed outbox signal for review B");
      let sig_b: myoxus_domain::workspace_automation::WorkflowSignalEnvelope =
        serde_json::from_value(sig_b_row.1).unwrap();
      state
        .workspace_automation_service()
        .unwrap()
        .deliver_workflow_signal(sig_b)
        .await
        .unwrap();
      sqlx::query("UPDATE outbox_events SET processed_at = now() WHERE id = $1")
        .bind(sig_b_row.0)
        .execute(&pool)
        .await
        .unwrap();

      let done_b = tokio::time::timeout(StdDuration::from_secs(30), async {
        loop {
          let r = crate::helpers::gql(
            &app,
            requester_session,
            json!({ "query": READ, "variables": { "w": workspace, "runId": run_b_id } }),
          )
          .await;
          assert!(r.get("errors").is_none(), "{r}");
          let v = &r["data"]["workspace"]["documentReview"];
          if v["run"]["status"] == "Succeeded" {
            return v.clone();
          }
          tokio::time::sleep(StdDuration::from_millis(50)).await;
        }
      })
      .await
      .expect("requestChanges workflow B did not succeed");
      assert_eq!(done_b["reviewState"], "ChangesRequested");
      assert_eq!(done_b["followUpTaskAvailable"], true);
      assert_eq!(done_b["automationOutcomes"]["decisionStatusOutcome"], "Transitioned");
      assert_eq!(done_b["automationOutcomes"]["decisionStatusKey"], "in_revision");

      let doc_b_status_end: String = sqlx::query_scalar(
        "SELECT v.key FROM docs d JOIN document_status_value v ON v.id = d.status_id WHERE d.id = $1",
      )
      .bind(doc_b.document.id)
      .fetch_one(&pool)
      .await
      .unwrap();
      assert_eq!(doc_b_status_end, "in_revision");

      let follow_up_id = Uuid::parse_str(done_b["followUpTaskId"].as_str().unwrap()).unwrap();
      let follow_up_title: String = sqlx::query_scalar("SELECT title FROM workspace_database_rows WHERE id = $1")
        .bind(follow_up_id)
        .fetch_one(&pool)
        .await
        .unwrap();
      assert!(
        follow_up_title.contains("Incident Runbook"),
        "revision task title must embed document title: {follow_up_title}"
      );
    })
    .catch_unwind()
    .await;

    let shutdown = runtime.shutdown(StdDuration::from_secs(30)).await;
    for run in &runs {
      sqlx::query("DELETE FROM sayiir_workflow_snapshots WHERE instance_id = $1")
        .bind(run.to_string())
        .execute(&pool)
        .await
        .ok();
    }
    crate::helpers::cleanup_workspaces(&pool, &[workspace]).await;
    crate::helpers::cleanup_users(&pool, &[requester, reviewer]).await;
    if let Err(panic) = result {
      std::panic::resume_unwind(panic);
    }
    shutdown.expect("DRV10-04 runtime shutdown");
  });
}

#[test]
fn document_review_recurring_planning_lead_days_override_and_auto_renewal() {
  crate::helpers::block_on_large_stack("drv10-05-recurring-renewal", || async {
    use chrono::SubsecRound;
    use futures_util::FutureExt;
    use myoxus_application::{
      doc::document_fragment_from_markdown, document_metadata::review::ReviewPlanningCapabilities,
      workspace_automation::runtime::WorkspaceAutomationRuntime,
    };
    use myoxus_domain::workspace_automation::WorkflowSignalEnvelope;
    use myoxus_infrastructure::{
      document_metadata::PgDocumentMetadataRepository, scheduling::PgSchedulingRepository,
      workflow_runtime::GlirulusWorkspaceAutomationRuntime,
    };
    use std::{panic::AssertUnwindSafe, sync::Arc, time::Duration as StdDuration};

    let (_, pool, auth, state) =
      crate::helpers::setup_app_with_template_registry_sql_notifications_and_audit_state().await;
    let (owner, owner_session) = crate::helpers::seed_user(&pool, &auth, "drv10-05-owner").await;
    let (override_reviewer, reviewer_session) = crate::helpers::seed_user(&pool, &auth, "drv10-05-reviewer").await;
    let workspace = crate::helpers::create_workspace(&pool, owner).await;
    sqlx::query(
      "INSERT INTO workspace_memberships (workspace_id, user_id, role, status, joined_at) \
       VALUES ($1, $2, 'Collaborator', 'Accepted', now())",
    )
    .bind(workspace)
    .bind(override_reviewer)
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
    let metadata = state
      .document_metadata_service()
      .unwrap()
      .with_review_planning(ReviewPlanningCapabilities {
        repo: Arc::new(PgDocumentMetadataRepository::new(pool.clone())),
        packages: state.assistant_packages().unwrap(),
        automations: automation_with_runtime.clone(),
        auth: Arc::new(state.auth().clone()),
        defaults: state.user_preference_defaults().await,
      });
    let state_with_runtime = state
      .clone()
      .with_workspace_automation_service(automation_with_runtime.clone())
      .with_document_metadata_service(metadata.clone());
    let app = myoxus_api::build_router_for_integration_tests(state_with_runtime.clone());
    let scheduler = PgSchedulingRepository::new(pool.clone(), runtime.clone())
      .with_document_review_source(Arc::new(metadata.clone()));

    let mut runs: Vec<Uuid> = Vec::new();
    let result = AssertUnwindSafe(async {
      state_with_runtime
        .workspace()
        .seed_root_doc(workspace, owner, yjs::create_initial_workspace_doc("DRV10-05"))
        .await
        .unwrap();

      let (review_schema_id, draft_status_id): (Uuid, Uuid) = sqlx::query_as(
        "SELECT s.id, v.id FROM document_status_schema s \
         JOIN document_status_value v ON v.schema_id = s.id \
         WHERE s.key = 'review' AND v.key = 'draft'",
      )
      .fetch_one(&pool)
      .await
      .unwrap();
      sqlx::query(
        "INSERT INTO document_workspace_settings (workspace_id, status_schema_id, default_status_id) \
         VALUES ($1, $2, $3) \
         ON CONFLICT (workspace_id) DO UPDATE SET status_schema_id = $2, default_status_id = $3",
      )
      .bind(workspace)
      .bind(review_schema_id)
      .bind(draft_status_id)
      .execute(&pool)
      .await
      .unwrap();

      // --- Scenario 1: Custom leadDays (7), reviewerOverrideId, and closed-loop 6-month renewal ---
      let doc_a = state_with_runtime
        .doc()
        .create_page_lifecycle(
          workspace,
          owner,
          Some("ISO Quality Handbook".into()),
          Some(document_fragment_from_markdown("Quality policy clause 1.").unwrap()),
        )
        .await
        .unwrap();
      let now = Utc::now().trunc_subsecs(6);
      let initial_due = (now + Duration::days(10)).trunc_subsecs(6);
      let first_plan = metadata.review_planning(doc_a.document.id, workspace).await.unwrap();
      let set_res = crate::helpers::gql_with_headers(
        &app,
        owner_session,
        json!({
          "query": "mutation($ws:ID!,$doc:ID!,$input:SetDocumentMetadataInput!){ setDocumentMetadata(workspaceId:$ws,docId:$doc,input:$input){ metadata{ metadataRevision } } }",
          "variables": {
            "ws": workspace,
            "doc": doc_a.document.external_id,
            "input": {
              "expectedMetadataRevision": first_plan.metadata_revision,
              "reviewDueAt": initial_due,
              "responsibleUserId": owner
            }
          }
        }),
        &[("x-myoxus-client-format", "myoxus-native")],
      )
      .await;
      assert!(set_res.get("errors").is_none(), "{set_res}");
      let rev_a = set_res["data"]["setDocumentMetadata"]["metadata"]["metadataRevision"]
        .as_i64()
        .unwrap();

      let cfg_res = crate::helpers::gql_with_headers(
        &app,
        owner_session,
        json!({
          "query": "mutation($ws:ID!,$doc:ID!,$rev:Int!,$override:ID){ \
            configureDocumentReviewPlanning(\
              workspaceId:$ws,docId:$doc,enabled:true,expectedMetadataRevision:$rev,\
              leadDays:7,renewalInterval:{amount:6,unit:Months},renewValidUntil:false,\
              reviewerOverrideId:$override,autoTransitionStatus:true,autoVersionOnApproval:true,createHandoverTask:false\
            ){ enabled ready blockedReason leadDays reviewerOverrideId nextStart sourceDeadline } }",
          "variables": {
            "ws": workspace,
            "doc": doc_a.document.external_id,
            "rev": rev_a,
            "override": override_reviewer
          }
        }),
        &[("x-myoxus-client-format", "myoxus-native")],
      )
      .await;
      assert!(cfg_res.get("errors").is_none(), "{cfg_res}");
      let cfg = &cfg_res["data"]["configureDocumentReviewPlanning"];
      assert_eq!(cfg["enabled"], true);
      assert_eq!(cfg["ready"], true);
      assert_eq!(cfg["leadDays"], 7);
      assert_eq!(cfg["reviewerOverrideId"], override_reviewer.to_string());

      // Must NOT fire at -10d (default 14d would have fired!); MUST fire at -7d.
      let schedule_a = myoxus_domain::scheduling::document_review_schedule_id(doc_a.document.id);
      scheduler.dispatch_due(now, 50).await.unwrap();
      let early_occ: i64 = sqlx::query_scalar("SELECT count(*) FROM scheduling_occurrences WHERE schedule_id = $1")
        .bind(schedule_a)
        .fetch_one(&pool)
        .await
        .unwrap();
      assert_eq!(early_occ, 0, "leadDays=7 must not admit 10 days before due date");

      let trigger_at = initial_due - Duration::days(7) + Duration::seconds(1);
      scheduler.dispatch_due(trigger_at, 50).await.unwrap();
      let admitted_occ: i64 = sqlx::query_scalar("SELECT count(*) FROM scheduling_occurrences WHERE schedule_id = $1")
        .bind(schedule_a)
        .fetch_one(&pool)
        .await
        .unwrap();
      assert_eq!(admitted_occ, 1, "leadDays=7 must admit at -7 days");

      let slot_a = myoxus_domain::scheduling::document_review_occurrence_id(doc_a.document.id, initial_due);
      let run_a_id = Uuid::new_v5(&slot_a, b"run");
      runs.push(run_a_id);

      const READ_REVIEW: &str = "query($w:String!,$runId:ID!){ workspace(id:$w){ documentReview(runId:$runId){ \
        run{ id status } reviewState reviewerId canApprove waitId currentSourceRevision \
        expectedTaskEditRevision expectedStatusEditRevision reviewTaskId reviewSnapshotId \
        approvedVersionId approvedVersionLabel \
        automationOutcomes{ startStatusOutcome decisionStatusOutcome handoverTaskSkipped renewedReviewDueAt renewedValidUntil validUntilPrecedesNextReview approvalVersionOutcome } \
      } } }";

      // Drive initial Glirulus workflow execution until review task & in_review transition are parked.
      let ready_a = tokio::time::timeout(StdDuration::from_secs(30), async {
        loop {
          let r = crate::helpers::gql(
            &app,
            reviewer_session,
            json!({ "query": READ_REVIEW, "variables": { "w": workspace, "runId": run_a_id } }),
          )
          .await;
          assert!(r.get("errors").is_none(), "{r}");
          let v = &r["data"]["workspace"]["documentReview"];
          if v["canApprove"] == true {
            return v.clone();
          }
          tokio::time::sleep(StdDuration::from_millis(50)).await;
        }
      })
      .await
      .expect("scheduled review A did not reach canApprove for override reviewer");
      assert_eq!(ready_a["reviewerId"], override_reviewer.to_string());
      assert_eq!(ready_a["automationOutcomes"]["startStatusOutcome"], "Transitioned");

      // Override reviewer approves -> Glirulus executes Approve branch (status, pinned version, closed-loop renewal).
      let decide_res = crate::helpers::gql(
        &app,
        reviewer_session,
        json!({
          "query": "mutation($input:DecideDocumentReviewInput!){ decideDocumentReview(input:$input){ reviewState } }",
          "variables": {
            "input": {
              "runId": run_a_id,
              "waitId": ready_a["waitId"],
              "requestId": Uuid::new_v4(),
              "decision": "Approve",
              "note": "Verified for next 6-month cycle.",
              "expectedDocumentRevision": ready_a["currentSourceRevision"],
              "expectedTaskEditRevision": ready_a["expectedTaskEditRevision"],
              "expectedStatusEditRevision": ready_a["expectedStatusEditRevision"]
            }
          }
        }),
      )
      .await;
      assert!(decide_res.get("errors").is_none(), "{decide_res}");

      let sig_a_row: (Uuid, Value) = sqlx::query_as(
        "SELECT id, payload FROM outbox_events \
         WHERE event_type = 'workspace_automation_signal' AND processed_at IS NULL \
           AND payload->'key'->>'runId' = $1 \
         ORDER BY created_at ASC LIMIT 1",
      )
      .bind(run_a_id.to_string())
      .fetch_one(&pool)
      .await
      .unwrap();
      let sig_a: WorkflowSignalEnvelope = serde_json::from_value(sig_a_row.1).unwrap();
      automation_with_runtime.deliver_workflow_signal(sig_a).await.unwrap();
      sqlx::query("UPDATE outbox_events SET processed_at = now() WHERE id = $1")
        .bind(sig_a_row.0)
        .execute(&pool)
        .await
        .unwrap();

      let done_a = tokio::time::timeout(StdDuration::from_secs(30), async {
        loop {
          let r = crate::helpers::gql(
            &app,
            owner_session,
            json!({ "query": READ_REVIEW, "variables": { "w": workspace, "runId": run_a_id } }),
          )
          .await;
          assert!(r.get("errors").is_none(), "{r}");
          let v = &r["data"]["workspace"]["documentReview"];
          if v["run"]["status"] == "Succeeded" {
            return v.clone();
          }
          tokio::time::sleep(StdDuration::from_millis(50)).await;
        }
      })
      .await
      .expect("scheduled review A did not finish after approval");
      assert_eq!(done_a["reviewState"], "Approved");
      assert_eq!(done_a["automationOutcomes"]["decisionStatusOutcome"], "Transitioned");
      assert_eq!(done_a["automationOutcomes"]["handoverTaskSkipped"], true);
      assert_eq!(done_a["automationOutcomes"]["validUntilPrecedesNextReview"], false);
      assert!(done_a["automationOutcomes"]["renewedValidUntil"].is_null());
      let renewed_due_str = done_a["automationOutcomes"]["renewedReviewDueAt"]
        .as_str()
        .expect("renewedReviewDueAt must be recorded on approval");
      let renewed_due = DateTime::parse_from_rfc3339(renewed_due_str)
        .unwrap()
        .with_timezone(&Utc);
      assert!(
        renewed_due > initial_due + Duration::days(170) && renewed_due < initial_due + Duration::days(190),
        "expected ~6-month renewal from initial_due={initial_due}, got {renewed_due}"
      );

      // Verify docs.review_due_at, rearmed scheduling_schedules, and audit event.
      let persisted_due: Option<DateTime<Utc>> =
        sqlx::query_scalar("SELECT review_due_at FROM docs WHERE id = $1")
          .bind(doc_a.document.id)
          .fetch_one(&pool)
          .await
          .unwrap();
      assert_eq!(
        persisted_due.map(|d| d.timestamp_micros()),
        Some(renewed_due.timestamp_micros())
      );

      let next_plan = metadata.review_planning(doc_a.document.id, workspace).await.unwrap();
      assert!(next_plan.ready, "next cycle must be immediately armed and ready: {next_plan:?}");
      assert_eq!(next_plan.blocked_reason, None);
      assert_eq!(
        next_plan.source_deadline.map(|d| d.timestamp_micros()),
        Some(renewed_due.timestamp_micros())
      );
      let expected_next_start = renewed_due - Duration::days(7);
      assert_eq!(
        next_plan.next_start.map(|d| d.timestamp_micros()),
        Some(expected_next_start.timestamp_micros()),
        "next_start must reflect configured leadDays=7"
      );

      let audit_count: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM admin_audit_log WHERE event_key = 'document_metadata.review_cycle_renewed' AND target_id = $1",
      )
      .bind(doc_a.document.id.to_string())
      .fetch_one(&pool)
      .await
      .unwrap();
      assert_eq!(audit_count, 1, "must record document_metadata.review_cycle_renewed audit event");

      // --- Scenario 2: Driving valid_until with renewValidUntil = false surfaces validUntilPrecedesNextReview ---
      let doc_b = state_with_runtime
        .doc()
        .create_page_lifecycle(
          workspace,
          owner,
          Some("Certificate Validity Policy".into()),
          Some(document_fragment_from_markdown("Legal validity expires on schedule.").unwrap()),
        )
        .await
        .unwrap();
      let valid_until_b = (now + Duration::days(5)).trunc_subsecs(6);
      let first_b = metadata.review_planning(doc_b.document.id, workspace).await.unwrap();
      let set_b = crate::helpers::gql_with_headers(
        &app,
        owner_session,
        json!({
          "query": "mutation($ws:ID!,$doc:ID!,$input:SetDocumentMetadataInput!){ setDocumentMetadata(workspaceId:$ws,docId:$doc,input:$input){ metadata{ metadataRevision } } }",
          "variables": {
            "ws": workspace,
            "doc": doc_b.document.external_id,
            "input": {
              "expectedMetadataRevision": first_b.metadata_revision,
              "validUntil": valid_until_b,
              "responsibleUserId": owner
            }
          }
        }),
        &[("x-myoxus-client-format", "myoxus-native")],
      )
      .await;
      assert!(set_b.get("errors").is_none(), "{set_b}");
      let rev_b = set_b["data"]["setDocumentMetadata"]["metadata"]["metadataRevision"]
        .as_i64()
        .unwrap();

      let cfg_b = crate::helpers::gql_with_headers(
        &app,
        owner_session,
        json!({
          "query": "mutation($ws:ID!,$doc:ID!,$rev:Int!){ \
            configureDocumentReviewPlanning(\
              workspaceId:$ws,docId:$doc,enabled:true,expectedMetadataRevision:$rev,\
              leadDays:10,renewalInterval:{amount:3,unit:Months},renewValidUntil:false,\
              autoTransitionStatus:false,autoVersionOnApproval:false,createHandoverTask:false\
            ){ enabled ready } }",
          "variables": { "ws": workspace, "doc": doc_b.document.external_id, "rev": rev_b }
        }),
        &[("x-myoxus-client-format", "myoxus-native")],
      )
      .await;
      assert!(cfg_b.get("errors").is_none(), "{cfg_b}");
      let schedule_b = myoxus_domain::scheduling::document_review_schedule_id(doc_b.document.id);
      scheduler.dispatch_due(now, 50).await.unwrap();
      let occ_b: i64 = sqlx::query_scalar("SELECT count(*) FROM scheduling_occurrences WHERE schedule_id = $1")
        .bind(schedule_b)
        .fetch_one(&pool)
        .await
        .unwrap();
      assert_eq!(occ_b, 1, "doc_b must admit at -5d with leadDays=10");
      let slot_b = myoxus_domain::scheduling::document_review_occurrence_id(doc_b.document.id, valid_until_b);
      let run_b_id = Uuid::new_v5(&slot_b, b"run");
      runs.push(run_b_id);

      let ready_b = tokio::time::timeout(StdDuration::from_secs(30), async {
        loop {
          let r = crate::helpers::gql(
            &app,
            owner_session,
            json!({ "query": READ_REVIEW, "variables": { "w": workspace, "runId": run_b_id } }),
          )
          .await;
          assert!(r.get("errors").is_none(), "{r}");
          let v = &r["data"]["workspace"]["documentReview"];
          if v["canApprove"] == true {
            return v.clone();
          }
          tokio::time::sleep(StdDuration::from_millis(50)).await;
        }
      })
      .await
      .expect("scheduled review B did not reach canApprove");

      let dec_b = crate::helpers::gql(
        &app,
        owner_session,
        json!({
          "query": "mutation($input:DecideDocumentReviewInput!){ decideDocumentReview(input:$input){ reviewState } }",
          "variables": {
            "input": {
              "runId": run_b_id,
              "waitId": ready_b["waitId"],
              "requestId": Uuid::new_v4(),
              "decision": "Approve",
              "expectedDocumentRevision": ready_b["currentSourceRevision"],
              "expectedTaskEditRevision": ready_b["expectedTaskEditRevision"],
              "expectedStatusEditRevision": ready_b["expectedStatusEditRevision"]
            }
          }
        }),
      )
      .await;
      assert!(dec_b.get("errors").is_none(), "{dec_b}");
      let sig_b_row: (Uuid, Value) = sqlx::query_as(
        "SELECT id, payload FROM outbox_events \
         WHERE event_type = 'workspace_automation_signal' AND processed_at IS NULL \
           AND payload->'key'->>'runId' = $1 \
         ORDER BY created_at ASC LIMIT 1",
      )
      .bind(run_b_id.to_string())
      .fetch_one(&pool)
      .await
      .unwrap();
      let sig_b: WorkflowSignalEnvelope = serde_json::from_value(sig_b_row.1).unwrap();
      automation_with_runtime.deliver_workflow_signal(sig_b).await.unwrap();
      sqlx::query("UPDATE outbox_events SET processed_at = now() WHERE id = $1")
        .bind(sig_b_row.0)
        .execute(&pool)
        .await
        .unwrap();

      let done_b = tokio::time::timeout(StdDuration::from_secs(30), async {
        loop {
          let r = crate::helpers::gql(
            &app,
            owner_session,
            json!({ "query": READ_REVIEW, "variables": { "w": workspace, "runId": run_b_id } }),
          )
          .await;
          assert!(r.get("errors").is_none(), "{r}");
          let v = &r["data"]["workspace"]["documentReview"];
          if v["run"]["status"] == "Succeeded" {
            return v.clone();
          }
          tokio::time::sleep(StdDuration::from_millis(50)).await;
        }
      })
      .await
      .expect("scheduled review B did not finish");
      assert_eq!(done_b["automationOutcomes"]["validUntilPrecedesNextReview"], true);
      assert!(done_b["automationOutcomes"]["renewedValidUntil"].is_null());

      // valid_until must NOT have been silently extended, and review_planning must warn explicitly.
      let persisted_vu_b: Option<DateTime<Utc>> =
        sqlx::query_scalar("SELECT valid_until FROM docs WHERE id = $1")
          .bind(doc_b.document.id)
          .fetch_one(&pool)
          .await
          .unwrap();
      assert_eq!(
        persisted_vu_b.map(|d| d.timestamp_micros()),
        Some(valid_until_b.timestamp_micros()),
        "valid_until must not be silently extended when renewValidUntil=false"
      );
      let plan_b_after = metadata.review_planning(doc_b.document.id, workspace).await.unwrap();
      assert_eq!(plan_b_after.ready, false);
      assert_eq!(
        plan_b_after.blocked_reason.as_deref(),
        Some("validUntilPrecedesNextReview"),
        "planning must surface validUntilPrecedesNextReview instead of cycleAlreadyAccepted"
      );
    })
    .catch_unwind()
    .await;

    let shutdown = runtime.shutdown(StdDuration::from_secs(30)).await;
    for run in &runs {
      sqlx::query("DELETE FROM sayiir_workflow_snapshots WHERE instance_id = $1")
        .bind(run.to_string())
        .execute(&pool)
        .await
        .ok();
    }
    sqlx::query("DELETE FROM admin_audit_log WHERE actor_user_id IN ($1, $2)")
      .bind(owner)
      .bind(override_reviewer)
      .execute(&pool)
      .await
      .ok();
    crate::helpers::cleanup_workspaces(&pool, &[workspace]).await;
    crate::helpers::cleanup_users(&pool, &[owner, override_reviewer]).await;
    if let Err(panic) = result {
      std::panic::resume_unwind(panic);
    }
    shutdown.expect("DRV10-05 runtime shutdown");
  });
}
