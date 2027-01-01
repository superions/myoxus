// SPDX-FileCopyrightText: 2026 Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

//! AdminRoot contract coverage for PDF export operator data.
//!
//! PDF export has two legitimate GraphQL surfaces: regular workspace users
//! start/poll their own exports on the public root, while operator metadata,
//! library management and diagnostics belong under `admin { ... }`. These
//! tests pin that boundary so the adminfrontend cannot drift back to flat-root
//! admin operations.

use crate::helpers;
use serde_json::{Value, json};
use uuid::Uuid;

async fn insert_queued_pdf_export_job(
  pool: &sqlx::PgPool,
  workspace_id: Uuid,
  doc_id: Uuid,
  requested_by: Uuid,
) -> Uuid {
  let job_id = Uuid::new_v4();
  sqlx::query(
    "INSERT INTO pdf_export_jobs \
       (id, workspace_id, doc_id, requested_by, template_id, render_inputs, options_hash, status, sync_or_async) \
       VALUES ($1, $2, $3, $4, 'default', '{}'::jsonb, $5, 'queued', 'sync')",
  )
  .bind(job_id)
  .bind(workspace_id)
  .bind(doc_id)
  .bind(requested_by)
  .bind(format!("admin-root-cancel-{job_id}"))
  .execute(pool)
  .await
  .expect("insert queued pdf export job");
  job_id
}

async fn cleanup_pdf_export_jobs(pool: &sqlx::PgPool, workspace_id: Uuid) {
  sqlx::query("DELETE FROM pdf_export_render_audit WHERE workspace_id = $1")
    .bind(workspace_id)
    .execute(pool)
    .await
    .expect("cleanup pdf_export_render_audit");
  sqlx::query("DELETE FROM pdf_export_jobs WHERE workspace_id = $1")
    .bind(workspace_id)
    .execute(pool)
    .await
    .ok();
}

fn assert_no_graphql_errors(response: &Value, label: &str) {
  assert!(
    response.get("errors").is_none(),
    "{label} returned GraphQL errors: {response}"
  );
}

fn assert_graphql_rejected(response: &Value, label: &str) {
  assert!(
    response["errors"].as_array().is_some_and(|errors| !errors.is_empty()),
    "{label} must reject unauthorized access: {response}"
  );
}

fn field_names(response: &Value, path: &[&str]) -> Vec<String> {
  let value = path.iter().fold(response, |acc, segment| &acc[*segment]);
  value
    .as_array()
    .unwrap_or_else(|| panic!("{} must be an array in {response}", path.join(".")))
    .iter()
    .filter_map(|entry| entry["name"].as_str().map(ToOwned::to_owned))
    .collect()
}

#[test]
fn admin_pdf_export_fields_are_admin_root_only() {
  helpers::block_on_large_stack("admin-pdf-export-introspection", || async {
    let (app, pool, auth_store) = helpers::setup_app().await;
    let (admin_id, admin_session) = helpers::seed_admin(&pool, &auth_store).await;

    let response = helpers::gql(
      &app,
      admin_session,
      json!({
        "query": "{ __schema { queryType { fields(includeDeprecated: true) { name } } mutationType { fields(includeDeprecated: true) { name } } } __type(name: \"AdminRoot\") { fields(includeDeprecated: true) { name } } }"
      }),
    )
    .await;
    assert_no_graphql_errors(&response, "admin pdf export introspection");

    let query_fields = field_names(&response, &["data", "__schema", "queryType", "fields"]);
    let mutation_fields = field_names(&response, &["data", "__schema", "mutationType", "fields"]);
    let admin_fields = field_names(&response, &["data", "__type", "fields"]);

    for name in [
      "pdfExportJobs",
      "pdfTemplatePreviewPdf",
      "pdfIccProfiles",
      "pdfIccProfile",
      "pdfFonts",
      "pdfFont",
      "pdfWorkspaceAssignments",
      "pdfTemplateAssignedWorkspaces",
      "documentBrandingProfile",
      "pdfExportSettings",
      "pdfTemplates",
      "pdfTemplate",
      "pdfTemplateFiles",
      "uploadIccProfile",
      "deleteIccProfile",
      "uploadPdfFont",
      "approvePdfFont",
      "rejectPdfFont",
      "deletePdfFont",
      "assignPdfTemplateToWorkspace",
      "unassignPdfTemplateFromWorkspace",
      "setWorkspaceDefaultPdfTemplate",
      "uploadDocumentBrandLogo",
      "deleteDocumentBrandLogo",
      "updateDocumentBrandingText",
      "updateDocumentBrandingColors",
      "setDocumentBrandingColorPolicy",
      "updatePdfExportSettings",
      "uploadPdfTemplate",
      "deletePdfTemplate",
      "updatePdfTemplateMetadata",
      "setWorkspaceTemplateOverride",
    ] {
      assert!(admin_fields.contains(&name.to_string()), "AdminRoot missing {name}");
    }

    for name in [
      "adminPdfExportJobs",
      "pdfExportJobs",
      "pdfIccProfiles",
      "pdfIccProfile",
      "pdfFonts",
      "pdfFont",
      "pdfWorkspaceAssignments",
      "pdfTemplateAssignedWorkspaces",
      "pdfTemplates",
      "pdfTemplate",
      "pdfTemplateFiles",
    ] {
      assert!(
        !query_fields.contains(&name.to_string()),
        "{name} leaked to flat Query root"
      );
    }

    for name in [
      "uploadIccProfile",
      "deleteIccProfile",
      "uploadPdfFont",
      "approvePdfFont",
      "rejectPdfFont",
      "deletePdfFont",
      "assignPdfTemplateToWorkspace",
      "unassignPdfTemplateFromWorkspace",
      "setWorkspaceDefaultPdfTemplate",
      "uploadDocumentBrandLogo",
      "deleteDocumentBrandLogo",
      "updateDocumentBrandingText",
      "updateDocumentBrandingColors",
      "updatePdfExportSettings",
      "uploadPdfTemplate",
      "deletePdfTemplate",
      "updatePdfTemplateMetadata",
      "setWorkspaceTemplateOverride",
    ] {
      assert!(
        !mutation_fields.contains(&name.to_string()),
        "{name} leaked to flat Mutation root"
      );
    }

    // These public workspace-user fields intentionally remain on the root.
    for name in [
      "exportPdf",
      "pdfExportJob",
      "documentPdfExportHistory",
      "availablePdfTemplates",
      "documentBrandingProfile",
      "pdfExportSettings",
      "pdfTemplatePreviewPdf",
    ] {
      assert!(
        query_fields.contains(&name.to_string()) || mutation_fields.contains(&name.to_string()),
        "public PDF field {name} unexpectedly missing from the root surface"
      );
    }

    helpers::cleanup_users(&pool, &[admin_id]).await;
  });
}

#[test]
fn admin_pdf_export_queries_require_admin_and_use_real_repositories() {
  helpers::block_on_large_stack("admin-pdf-export-auth", || async {
    let (app, pool, auth_store) = helpers::setup_app_with_pdf_sync_threshold(0).await;
    let (admin_id, admin_session) = helpers::seed_admin(&pool, &auth_store).await;
    let (user_id, user_session) = helpers::seed_user(&pool, &auth_store, "pdf-export-non-admin").await;

    let query = r#"
      query AdminPdfExportSurface {
        admin {
          pdfTemplates { id slug name version engineCompatible engineIncompatibilityReason }
          pdfFonts { id familyName licenseStatus }
          pdfIccProfiles { id name profileType }
          pdfExportJobs(filter: { limit: 5 }) { id status workspaceId docId }
        }
      }
    "#;

    let admin = helpers::gql(&app, admin_session, json!({ "query": query })).await;
    assert_no_graphql_errors(&admin, "admin pdf export surface");
    let templates = admin["data"]["admin"]["pdfTemplates"]
      .as_array()
      .expect("pdfTemplates array");
    let default_tpl = templates
      .iter()
      .find(|t| t["slug"] == "default")
      .expect("default system template");
    assert_eq!(default_tpl["engineCompatible"], true);
    assert!(default_tpl["engineIncompatibilityReason"].is_null());
    let default_id = default_tpl["id"].as_str().expect("default id").to_owned();

    // System templates store 0 rows in pdf_template_files and synthesize files from RAM.
    let system_file_rows: i64 = sqlx::query_scalar(
      "SELECT count(*) FROM pdf_template_files f JOIN pdf_templates t ON t.id = f.template_id WHERE t.created_by IS NULL",
    )
    .fetch_one(&pool)
    .await
    .expect("count system pdf_template_files rows");
    assert_eq!(system_file_rows, 0);

    let files_resp = helpers::gql(
      &app,
      admin_session,
      json!({
        "query": "query($id: ID!) { admin { pdfTemplateFiles(templateId: $id) { templateId filePath blobKey contentHash byteSize } } }",
        "variables": { "id": default_id }
      }),
    )
    .await;
    assert_no_graphql_errors(&files_resp, "system pdfTemplateFiles");
    let synthesized = files_resp["data"]["admin"]["pdfTemplateFiles"]
      .as_array()
      .expect("synthesized files");
    assert!(!synthesized.is_empty());
    assert!(synthesized.iter().any(|f| f["filePath"] == "main.typ"));
    assert!(
      synthesized
        .iter()
        .all(|f| f["blobKey"] == "" && f["byteSize"].as_i64().unwrap_or(0) > 0)
    );

    // REST ZIP export: admin gets deterministic canonical `.zip` with checksum header; non-admin gets 403.
    use axum::body::Body;
    use axum::http::{Request, StatusCode};
    use http_body_util::BodyExt;
    use tower::ServiceExt;
    let export_uri = format!("/api/admin/pdf-templates/export/{default_id}");
    let denied = app
      .clone()
      .oneshot(
        Request::builder()
          .uri(&export_uri)
          .header("cookie", format!("affine_session={user_session}"))
          .body(Body::empty())
          .unwrap(),
      )
      .await
      .expect("non-admin pdf template export request");
    assert_eq!(denied.status(), StatusCode::FORBIDDEN);

    let ok_resp = app
      .clone()
      .oneshot(
        Request::builder()
          .uri(&export_uri)
          .header("cookie", format!("affine_session={admin_session}"))
          .body(Body::empty())
          .unwrap(),
      )
      .await
      .expect("admin pdf template export request");
    assert_eq!(ok_resp.status(), StatusCode::OK);
    assert!(ok_resp.headers().contains_key("x-template-export-container-sha256"));
    let zip_bytes = ok_resp.into_body().collect().await.unwrap().to_bytes();
    let mut archive = zip::ZipArchive::new(std::io::Cursor::new(&zip_bytes)).expect("valid export zip");
    assert!(archive.by_name("manifest.json").is_ok());
    assert!(archive.by_name("main.typ").is_ok());

    // Fail-safe incompatible custom template: reported in Admin with engineCompatible=false,
    // filtered out of workspace-facing availablePdfTemplates.
    let ws_id = helpers::create_workspace(&pool, user_id).await;
    let custom_id = Uuid::new_v4();
    let custom_slug = format!("legacy-014-{}", custom_id.simple());
    let default_manifest: Value = sqlx::query_scalar("SELECT manifest FROM pdf_templates WHERE id = $1")
      .bind(Uuid::parse_str(&default_id).unwrap())
      .fetch_one(&pool)
      .await
      .unwrap();
    let mut legacy_manifest = default_manifest;
    legacy_manifest["id"] = json!(custom_slug);
    legacy_manifest["engine"]["version"] = json!("0.14.x");
    sqlx::query(
      "INSERT INTO pdf_templates (id, slug, name, version, schema_version, manifest, created_by) \
       VALUES ($1, $2, 'Legacy Custom', '1.0.0', '2.0', $3, $4)",
    )
    .bind(custom_id)
    .bind(&custom_slug)
    .bind(&legacy_manifest)
    .bind(admin_id)
    .execute(&pool)
    .await
    .expect("insert incompatible custom template");
    sqlx::query(
      "INSERT INTO pdf_workspace_template_assignments (workspace_id, template_id, is_default, assigned_by) \
       VALUES ($1, $2, false, $3)",
    )
    .bind(ws_id)
    .bind(custom_id)
    .bind(admin_id)
    .execute(&pool)
    .await
    .expect("assign incompatible custom template");

    let admin_after = helpers::gql(&app, admin_session, json!({ "query": query })).await;
    assert_no_graphql_errors(&admin_after, "admin pdf templates with incompatible custom");
    let custom_row = admin_after["data"]["admin"]["pdfTemplates"]
      .as_array()
      .unwrap()
      .iter()
      .find(|t| t["slug"] == custom_slug)
      .expect("custom incompatible template visible in admin");
    assert_eq!(custom_row["engineCompatible"], false);
    assert!(
      custom_row["engineIncompatibilityReason"]
        .as_str()
        .unwrap_or("")
        .contains("0.14.x")
    );

    let ws_avail = helpers::gql(
      &app,
      user_session,
      json!({
        "query": "query($ws: ID!) { availablePdfTemplates(workspaceId: $ws) { id slug } }",
        "variables": { "ws": ws_id.to_string() }
      }),
    )
    .await;
    assert_no_graphql_errors(&ws_avail, "workspace availablePdfTemplates");
    let avail = ws_avail["data"]["availablePdfTemplates"].as_array().unwrap();
    assert!(
      avail.iter().all(|t| t["slug"] != custom_slug),
      "incompatible custom template must be filtered out of workspace picker"
    );

    // Exporting an incompatible custom template as ZIP still succeeds so admins can migrate it.
    let custom_export = app
      .clone()
      .oneshot(
        Request::builder()
          .uri(format!("/api/admin/pdf-templates/export/{custom_id}"))
          .header("cookie", format!("affine_session={admin_session}"))
          .body(Body::empty())
          .unwrap(),
      )
      .await
      .expect("custom incompatible pdf template export request");
    assert_eq!(custom_export.status(), StatusCode::OK);
    let custom_zip = custom_export.into_body().collect().await.unwrap().to_bytes();
    let mut custom_archive = zip::ZipArchive::new(std::io::Cursor::new(&custom_zip)).expect("valid custom export zip");
    assert!(custom_archive.by_name("manifest.json").is_ok());

    // Fail-safe export dispatch: explicit incompatible template returns clear actionable error,
    // while implicit workspace default (`templateId: ""`) falls back cleanly to system `default`.
    let doc_id = helpers::create_doc(&pool, ws_id, user_id).await;
    sqlx::query("UPDATE pdf_workspace_template_assignments SET is_default = false WHERE workspace_id = $1")
      .bind(ws_id)
      .execute(&pool)
      .await
      .unwrap();
    sqlx::query(
      "UPDATE pdf_workspace_template_assignments SET is_default = true WHERE workspace_id = $1 AND template_id = $2",
    )
    .bind(ws_id)
    .bind(custom_id)
    .execute(&pool)
    .await
    .unwrap();

    let export_mutation = r#"
      mutation ExportPdf($input: PdfExportInputV2Input!) {
        exportPdf(input: $input) { id status }
      }
    "#;
    let explicit_fail = helpers::gql(
      &app,
      user_session,
      json!({
        "query": export_mutation,
        "variables": { "input": { "workspaceId": ws_id.to_string(), "docId": doc_id.to_string(), "templateId": custom_id.to_string() } }
      }),
    )
    .await;
    let explicit_err = explicit_fail["errors"][0]["message"].as_str().unwrap_or("");
    assert!(
      explicit_err.contains("0.14.x") && explicit_err.contains("migrate-engine"),
      "explicit incompatible template must return clear actionable error: {explicit_fail}"
    );

    let fallback_ok = helpers::gql(
      &app,
      user_session,
      json!({
        "query": export_mutation,
        "variables": {
          "input": {
            "workspaceId": ws_id.to_string(),
            "docId": doc_id.to_string(),
            "templateId": "",
            "typedInputs": { "title": "Fallback Doc" }
          }
        }
      }),
    )
    .await;
    assert_no_graphql_errors(&fallback_ok, "implicit workspace default fallback to system default");
    let fallback_job_id = Uuid::parse_str(
      fallback_ok["data"]["exportPdf"]["id"]
        .as_str()
        .expect("fallback job id"),
    )
    .expect("valid fallback job UUID");
    let resolved_template_id: String = sqlx::query_scalar("SELECT template_id FROM pdf_export_jobs WHERE id = $1")
      .bind(fallback_job_id)
      .fetch_one(&pool)
      .await
      .expect("query fallback job template_id");
    assert_eq!(resolved_template_id, default_id);

    cleanup_pdf_export_jobs(&pool, ws_id).await;
    sqlx::query("DELETE FROM pdf_workspace_template_assignments WHERE template_id = $1")
      .bind(custom_id)
      .execute(&pool)
      .await
      .expect("cleanup incompatible assignment");
    sqlx::query("DELETE FROM pdf_templates WHERE id = $1")
      .bind(custom_id)
      .execute(&pool)
      .await
      .expect("cleanup incompatible template");
    sqlx::query("DELETE FROM workspaces WHERE id = $1")
      .bind(ws_id)
      .execute(&pool)
      .await
      .expect("cleanup workspace");

    assert!(admin["data"]["admin"]["pdfFonts"].as_array().is_some());
    assert!(admin["data"]["admin"]["pdfIccProfiles"].as_array().is_some());
    assert!(admin["data"]["admin"]["pdfExportJobs"].as_array().is_some());

    let non_admin = helpers::gql(&app, user_session, json!({ "query": query })).await;
    assert_graphql_rejected(&non_admin, "non-admin pdf export surface");

    let anonymous = helpers::gql_anon(
      &app,
      json!({
        "query": "query { admin { pdfTemplates { id } } }"
      }),
    )
    .await;
    assert_graphql_rejected(&anonymous, "anonymous pdf export surface");

    helpers::cleanup_users(&pool, &[admin_id, user_id]).await;
  });
}

#[test]
fn admin_pdf_export_cancel_requires_admin_even_for_job_owner() {
  helpers::block_on_large_stack("admin-pdf-export-cancel-auth", || async {
    let (app, pool, auth_store) = helpers::setup_app().await;
    let (admin_id, admin_session) = helpers::seed_admin(&pool, &auth_store).await;
    let (owner_id, owner_session) = helpers::seed_user(&pool, &auth_store, "pdf-export-owner").await;
    let workspace_id = helpers::create_workspace(&pool, owner_id).await;
    let doc_id = helpers::create_doc(&pool, workspace_id, owner_id).await;
    let job_id = insert_queued_pdf_export_job(&pool, workspace_id, doc_id, owner_id).await;

    let mutation = r#"
      mutation AdminCancelPdfExportJob($jobId: String!) {
        admin {
          cancelPdfExportJob(jobId: $jobId)
        }
      }
    "#;
    let variables = json!({ "jobId": job_id.to_string() });

    let owner = helpers::gql(
      &app,
      owner_session,
      json!({ "query": mutation, "variables": variables.clone() }),
    )
    .await;
    assert_graphql_rejected(&owner, "job owner must not use AdminRoot cancel");

    let status: String = sqlx::query_scalar("SELECT status::TEXT FROM pdf_export_jobs WHERE id = $1")
      .bind(job_id)
      .fetch_one(&pool)
      .await
      .expect("job row");
    assert_eq!(status, "queued", "rejected AdminRoot cancel must not mutate job row");

    let admin = helpers::gql(
      &app,
      admin_session,
      json!({ "query": mutation, "variables": variables }),
    )
    .await;
    assert_no_graphql_errors(&admin, "admin pdf export cancel");
    assert_eq!(admin["data"]["admin"]["cancelPdfExportJob"], true);

    let (status, error_detail): (String, Option<String>) =
      sqlx::query_as("SELECT status::TEXT, error_detail FROM pdf_export_jobs WHERE id = $1")
        .bind(job_id)
        .fetch_one(&pool)
        .await
        .expect("job row after admin cancel");
    assert_eq!(status, "failed");
    assert_eq!(error_detail.as_deref(), Some("cancelled by admin"));

    cleanup_pdf_export_jobs(&pool, workspace_id).await;
    helpers::cleanup_users(&pool, &[admin_id, owner_id]).await;
  });
}
