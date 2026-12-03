// SPDX-License-Identifier: AGPL-3.0-or-later
//! Database Notion HTML/ZIP import, people resolution, and optimistic concurrency tests (PDB-29).

use super::*;

// ─────────────────────────────────────────────────────────────────────
// P-DB-29: Notion HTML / ZIP import + export GraphQL surface.
// ─────────────────────────────────────────────────────────────────────

/// P-DB-29: Notion HTML preview surfaces row count and title via
/// `previewDatabaseNotionImport`. The preview shares the JSON input
/// shape; the service detects the Notion flavour from the bytes and
/// returns the same diagnostic-rich preview object.
#[test]
fn pdb29_notion_html_preview_reports_row_count_and_title() {
  helpers::block_on_large_stack("pdb29-notion-html-preview", || async {
    let (app, pool, auth_store) = helpers::setup_app().await;
    let (owner_id, owner_session) = helpers::seed_user(&pool, &auth_store, "pdb29-notion-html-preview-owner").await;
    let workspace_id = helpers::create_workspace(&pool, owner_id).await;
    let notion_html = r#"<html>
  <head><title>Engineering Roadmap</title></head>
  <body>
    <h1>Engineering Roadmap</h1>
    <table class="collection-content">
      <thead>
        <tr>
          <th data-property-name="Task" data-property-type="title">Task</th>
          <th data-property-name="Status" data-property-type="select">Status</th>
        </tr>
      </thead>
      <tbody>
        <tr><td>Write spec</td><td>Doing</td></tr>
        <tr><td>Send for review</td><td>Todo</td></tr>
      </tbody>
    </table>
  </body>
</html>"#;
    let resp = gql_json_upload(
      &app,
      owner_session,
      json!({
        "query": r#"
          mutation PreviewNotion($file: Upload!, $input: PreviewDatabaseJsonImportInput!) {
            previewDatabaseNotionImport(file: $file, input: $input) {
              schemaVersion title fieldCount rowCount viewCount defaultMode errors { code path message } warnings { code path message }
            }
          }
        "#,
        "variables": {
          "file": null,
          "input": { "workspaceId": workspace_id.to_string() }
        }
      }),
      "roadmap.html",
      notion_html.as_bytes(),
    )
    .await;
    let preview = gql_data(&resp, &["previewDatabaseNotionImport"]);
    assert_eq!(preview["schemaVersion"], DATABASE_SNAPSHOT_SCHEMA_VERSION);
    // <title>Engineering Roadmap</title> is propagated into the snapshot
    // so the preview surfaces the original page title.
    assert_eq!(preview["title"], "Engineering Roadmap");
    assert_eq!(preview["fieldCount"], 2);
    assert_eq!(preview["rowCount"], 2);
    assert_eq!(preview["viewCount"], 1);
    assert!(
      preview["errors"].as_array().expect("errors").is_empty(),
      "Notion HTML preview must not error on a valid page: {preview:#}"
    );

    helpers::cleanup_users(&pool, &[owner_id]).await;
  });
}

/// P-DB-29: Notion HTML apply creates a new database with rows, then
/// the Web-side can read rows through the standard GraphQL surface.
#[test]
fn pdb29_notion_html_apply_creates_database_with_persisted_rows() {
  helpers::block_on_large_stack("pdb29-notion-html-apply", || async {
    let (app, pool, auth_store) = helpers::setup_app().await;
    let (owner_id, owner_session) = helpers::seed_user(&pool, &auth_store, "pdb29-notion-html-apply-owner").await;
    let workspace_id = helpers::create_workspace(&pool, owner_id).await;
    let notion_html = r#"<html>
  <head><title>Bug Tracker</title></head>
  <body>
    <table class="collection-content">
      <thead>
        <tr>
          <th data-property-name="Title" data-property-type="title">Title</th>
          <th data-property-name="Done" data-property-type="checkbox">Done</th>
        </tr>
      </thead>
      <tbody>
        <tr><td>Login fails</td><td>true</td></tr>
        <tr><td>Empty tray</td><td>false</td></tr>
      </tbody>
    </table>
  </body>
</html>"#;
    let resp = gql_json_upload(
      &app,
      owner_session,
      json!({
        "query": r#"
          mutation ImportNotion($file: Upload!, $input: ImportDatabaseJsonInput!) {
            importDatabaseNotion(file: $file, input: $input) {
              database {
                database { id title }
                rowCount
                fields { name fieldType }
              }
              mode dryRun createdRowCount warnings { code path message }
            }
          }
        "#,
        "variables": {
          "file": null,
          "input": { "workspaceId": workspace_id.to_string() }
        }
      }),
      "bug-tracker.html",
      notion_html.as_bytes(),
    )
    .await;
    let imported = gql_data(&resp, &["importDatabaseNotion"]);
    assert_eq!(imported["dryRun"], false);
    assert_eq!(imported["createdRowCount"], 2);
    assert_eq!(imported["database"]["database"]["title"], "Bug Tracker");
    assert_eq!(imported["database"]["rowCount"], 2);
    let fields = imported["database"]["fields"].as_array().expect("fields");
    assert!(
      fields
        .iter()
        .any(|field| field["name"] == "Title" && field["fieldType"] == "Title")
    );
    assert!(
      fields
        .iter()
        .any(|field| field["name"] == "Done" && field["fieldType"] == "Checkbox")
    );

    helpers::cleanup_users(&pool, &[owner_id]).await;
  });
}

/// P-DB-29: a Notion HTML page that lacks a `<table class="collection-content">`
/// (e.g. an empty document) is surfaced as a preview error rather than silently
/// accepted as an empty database.
#[test]
fn pdb29_notion_html_without_table_reports_diagnostic_and_zero_rows() {
  helpers::block_on_large_stack("pdb29-notion-html-no-table", || async {
    let (app, pool, auth_store) = helpers::setup_app().await;
    let (owner_id, owner_session) = helpers::seed_user(&pool, &auth_store, "pdb29-notion-html-empty-owner").await;
    let workspace_id = helpers::create_workspace(&pool, owner_id).await;
    let html = "<html><head><title>Not a database</title></head><body><p>Body only</p></body></html>";
    let resp = gql_json_upload(
      &app,
      owner_session,
      json!({
        "query": r#"
          mutation PreviewNotion($file: Upload!, $input: PreviewDatabaseJsonImportInput!) {
            previewDatabaseNotionImport(file: $file, input: $input) {
              rowCount fieldCount errors { code path message } warnings { code path message }
            }
          }
        "#,
        "variables": {
          "file": null,
          "input": { "workspaceId": workspace_id.to_string() }
        }
      }),
      "not-a-database.html",
      html.as_bytes(),
    )
    .await;
    let preview = gql_data(&resp, &["previewDatabaseNotionImport"]);
    // The snapshot adapter always synthesises a placeholder Database
    // (one Title field) when the parser yields zero documents so the
    // Web UI still has something to render — so we do not assert
    // `fieldCount == 0`. The crucial guarantees are:
    //   1. No real rows were synthesised.
    //   2. The preview surfaces at least one Notion-specific
    //      diagnostic (warning or error) so the operator sees the
    //      gap instead of seeing a misleading empty database.
    assert_eq!(preview["rowCount"], 0);
    let errors = preview["errors"].as_array().expect("errors");
    let warnings = preview["warnings"].as_array().expect("warnings");
    assert!(
      !errors.is_empty() || !warnings.is_empty(),
      "Notion HTML without a database table must produce at least one diagnostic: {preview:#}"
    );
    let combined = serde_json::to_string(preview).expect("serialize preview");
    assert!(
      combined.contains("MIX_DATABASE_NOTION_UNSUPPORTED")
        || combined.contains("MIX_DATABASE_NOTION_TEMPLATE_UNSUPPORTED"),
      "preview must surface a MIX_DATABASE_NOTION_* diagnostic: {combined}"
    );

    helpers::cleanup_users(&pool, &[owner_id]).await;
  });
}

/// P-DB-29: a Notion ZIP that contains an HTML page with a real
/// reference to an asset inside the archive (e.g. `cover.png`) is
/// previewed with `fileManifestCount > 0` so the Web UI knows the
/// upload would have side effects.
#[test]
fn pdb29_notion_zip_preview_reports_files_manifest_entry_for_referenced_asset() {
  helpers::block_on_large_stack("pdb29-notion-zip-preview", || async {
    use std::io::Write;

    let (app, pool, auth_store) = helpers::setup_app().await;
    let (owner_id, owner_session) = helpers::seed_user(&pool, &auth_store, "pdb29-notion-zip-preview-owner").await;
    let workspace_id = helpers::create_workspace(&pool, owner_id).await;

    // Build a Notion-style ZIP archive: one HTML page whose `Cover`
    // cell holds the bare archive path `cover.png` (Notion exports
    // file references as raw paths, not `<img>` tags), plus a real
    // PNG blob inside the archive.
    let mut zip_bytes = Vec::new();
    {
      let cursor = std::io::Cursor::new(&mut zip_bytes);
      let mut zip = zip::ZipWriter::new(cursor);
      let options: zip::write::SimpleFileOptions =
        zip::write::SimpleFileOptions::default().compression_method(zip::CompressionMethod::Stored);
      zip
        .start_file("Roadmap 5f3a4b6c7d8e901234567890abcdef12.html", options)
        .expect("start html entry");
      let html = r#"<html>
  <head><title>Roadmap</title></head>
  <body>
    <table class="collection-content">
      <thead><tr>
        <th data-property-name="Milestone" data-property-type="title">Milestone</th>
        <th data-property-name="Cover" data-property-type="files">Cover</th>
      </tr></thead>
      <tbody>
        <tr><td>Phase 1</td><td>cover.png</td></tr>
      </tbody>
    </table>
  </body>
</html>"#;
      zip.write_all(html.as_bytes()).expect("write html");
      zip.start_file("cover.png", options).expect("start png entry");
      // 1×1 transparent PNG.
      let png_bytes: [u8; 67] = [
        0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A, 0x00, 0x00, 0x00, 0x0D, 0x49, 0x48, 0x44, 0x52, 0x00, 0x00,
        0x00, 0x01, 0x00, 0x00, 0x00, 0x01, 0x08, 0x06, 0x00, 0x00, 0x00, 0x1F, 0x15, 0xC4, 0x89, 0x00, 0x00, 0x00,
        0x0D, 0x49, 0x44, 0x41, 0x54, 0x78, 0x9C, 0x62, 0x00, 0x01, 0x00, 0x00, 0x05, 0x00, 0x01, 0x0D, 0x0A, 0x2D,
        0xB4, 0x00, 0x00, 0x00, 0x00, 0x49, 0x45, 0x4E, 0x44, 0xAE, 0x42, 0x60, 0x82,
      ];
      zip.write_all(&png_bytes).expect("write png");
      zip.finish().expect("finish zip");
    }

    let resp = gql_json_upload(
      &app,
      owner_session,
      json!({
        "query": r#"
          mutation PreviewNotion($file: Upload!, $input: PreviewDatabaseJsonImportInput!) {
            previewDatabaseNotionImport(file: $file, input: $input) {
              schemaVersion title rowCount fieldCount fileManifestCount warnings { code path message } errors { code path message }
            }
          }
        "#,
        "variables": {
          "file": null,
          "input": { "workspaceId": workspace_id.to_string() }
        }
      }),
      "roadmap.zip",
      &zip_bytes,
    )
    .await;
    let preview = gql_data(&resp, &["previewDatabaseNotionImport"]);
    assert_eq!(preview["title"], "Roadmap");
    assert_eq!(preview["rowCount"], 1);
    assert!(
      preview["fileManifestCount"].as_i64().unwrap_or(0) >= 1,
      "Notion ZIP preview must surface at least one referenced asset in fileManifestCount: {preview:#}"
    );
    assert!(
      preview["errors"].as_array().expect("errors").is_empty(),
      "Notion ZIP preview with a real asset must not error: {preview:#}"
    );

    helpers::cleanup_users(&pool, &[owner_id]).await;
  });
}

/// P-DB-29: Notion upload that exceeds the configured `notion_max_bytes`
/// is rejected by the GraphQL layer with an `MIX_DATABASE_JSON_INVALID`
/// error rather than crashing the worker.
#[test]
fn pdb29_notion_html_apply_rejects_payload_over_size_limit() {
  helpers::block_on_large_stack("pdb29-notion-html-oversize", || async {
    // Lower the configured notion_max_bytes to a small value so we can
    // exercise the size-limit branch without shipping multi-megabyte
    // test payloads through the multipart transport.
    let (app, pool, auth_store) = helpers::setup_app_with_config_override(|config| {
      config.databases.notion_max_bytes = 1024;
    })
    .await;
    let (owner_id, owner_session) = helpers::seed_user(&pool, &auth_store, "pdb29-notion-html-oversize-owner").await;
    let workspace_id = helpers::create_workspace(&pool, owner_id).await;
    // 4 KiB payload, comfortably over the 1 KiB notion_max_bytes cap.
    let oversized = vec![b'x'; 4 * 1024];
    let resp = gql_json_upload(
      &app,
      owner_session,
      json!({
        "query": r#"
          mutation ImportNotion($file: Upload!, $input: ImportDatabaseJsonInput!) {
            importDatabaseNotion(file: $file, input: $input) {
              database { database { id } }
            }
          }
        "#,
        "variables": {
          "file": null,
          "input": { "workspaceId": workspace_id.to_string() }
        }
      }),
      "oversize.html",
      &oversized,
    )
    .await;
    let errors = gql_errors(&resp);
    assert!(
      !errors.is_empty(),
      "oversized Notion payload must produce a GraphQL error: {resp:#}"
    );
    let combined = serde_json::to_string(&errors).expect("serialize errors");
    assert!(
      combined.contains("MIX_DATABASE_JSON_INVALID") || combined.contains("size limit"),
      "oversized Notion payload must surface MIX_DATABASE_JSON_INVALID: {combined}"
    );

    helpers::cleanup_users(&pool, &[owner_id]).await;
  });
}

/// P-DB-29R: Notion ZIP apply uploads referenced archive entries to the
/// workspace blob store via `BlobService::upload_single_part_blob` and
/// rewrites the resulting Files cell `blob_key` to the new workspace
/// key. The `DatabaseJsonImportResultObjectType` GraphQL schema does not
/// expose row-level cell values, so the test verifies the persisted
/// Files cell directly through `workspace_database_cell_values` (the same
/// pattern used by the People apply tests below) and confirms the blob
/// metadata row exists in the workspace's `blobs` table with the
/// expected size and content-type.
#[test]
fn pdb29r_notion_zip_apply_uploads_assets_and_rewrites_files_cells() {
  helpers::block_on_large_stack("pdb29r-notion-zip-upload", || async {
    use std::io::Write;

    let (app, pool, auth_store) = helpers::setup_app().await;
    let (owner_id, owner_session) = helpers::seed_user(&pool, &auth_store, "pdb29r-notion-zip-upload-owner").await;
    let workspace_id = helpers::create_workspace(&pool, owner_id).await;

    // Build a Notion-style ZIP archive: one HTML page whose `Cover`
    // cell holds the bare archive path `cover.png` (Notion exports
    // file references as raw paths, not `<img>` tags), plus a real
    // PNG blob inside the archive.
    let mut zip_bytes = Vec::new();
    {
      let cursor = std::io::Cursor::new(&mut zip_bytes);
      let mut zip = zip::ZipWriter::new(cursor);
      let options: zip::write::SimpleFileOptions =
        zip::write::SimpleFileOptions::default().compression_method(zip::CompressionMethod::Stored);
      zip
        .start_file("Roadmap 5f3a4b6c7d8e901234567890abcdef12.html", options)
        .expect("start html entry");
      let html = r#"<html>
  <head><title>Roadmap</title></head>
  <body>
    <table class="collection-content">
      <thead><tr>
        <th data-property-name="Milestone" data-property-type="title">Milestone</th>
        <th data-property-name="Cover" data-property-type="files">Cover</th>
      </tr></thead>
      <tbody>
        <tr><td>Phase 1</td><td>cover.png</td></tr>
      </tbody>
    </table>
  </body>
</html>"#;
      zip.write_all(html.as_bytes()).expect("write html");
      zip.start_file("cover.png", options).expect("start png entry");
      // 1×1 transparent PNG.
      let png_bytes: [u8; 67] = [
        0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A, 0x00, 0x00, 0x00, 0x0D, 0x49, 0x48, 0x44, 0x52, 0x00, 0x00,
        0x00, 0x01, 0x00, 0x00, 0x00, 0x01, 0x08, 0x06, 0x00, 0x00, 0x00, 0x1F, 0x15, 0xC4, 0x89, 0x00, 0x00, 0x00,
        0x0D, 0x49, 0x44, 0x41, 0x54, 0x78, 0x9C, 0x62, 0x00, 0x01, 0x00, 0x00, 0x05, 0x00, 0x01, 0x0D, 0x0A, 0x2D,
        0xB4, 0x00, 0x00, 0x00, 0x00, 0x49, 0x45, 0x4E, 0x44, 0xAE, 0x42, 0x60, 0x82,
      ];
      zip.write_all(&png_bytes).expect("write png");
      zip.finish().expect("finish zip");
    }

    let resp = gql_json_upload(
      &app,
      owner_session,
      json!({
        "query": r#"
          mutation ImportNotion($file: Upload!, $input: ImportDatabaseJsonInput!) {
            importDatabaseNotion(file: $file, input: $input) {
              database { database { id title } rowCount }
              mode createdRowCount warnings { code path message }
            }
          }
        "#,
        "variables": {
          "file": null,
          "input": { "workspaceId": workspace_id.to_string() }
        }
      }),
      "roadmap.zip",
      &zip_bytes,
    )
    .await;
    let imported = gql_data(&resp, &["importDatabaseNotion"]);
    assert_eq!(imported["createdRowCount"], 1);
    assert_eq!(imported["database"]["database"]["title"], "Roadmap");
    assert_eq!(imported["database"]["rowCount"], 1);
    // Clean Notion ZIP apply still surfaces informational warnings
    // (asset-materialised, view-unavailable, templates-missing, etc.),
    // but no failure-class diagnostic must fire. The presence of the
    // `MIX_DATABASE_NOTION_ASSET_REJECTED` code would mean the upload
    // pipeline rejected a valid asset — that must not happen here.
    let warnings = imported["warnings"].as_array().expect("warnings");
    assert!(
      warnings
        .iter()
        .all(|warning| warning["code"] != "MIX_DATABASE_NOTION_ASSET_REJECTED"),
      "clean Notion ZIP apply must not surface MIX_DATABASE_NOTION_ASSET_REJECTED; got {warnings:?}"
    );

    // The Notion ZIP apply must rewrite the Files cell value to the
    // workspace-local `notion/...` key and persist a completed blob
    // metadata row in the workspace's blob store. The
    // `DatabaseJsonImportResultObjectType` schema does not expose row-
    // level cells, so we read them straight from the cell values table
    // (the same approach the People apply tests use).
    let database_id: uuid::Uuid = sqlx::query_scalar::<_, uuid::Uuid>(
      "SELECT id FROM workspace_databases WHERE workspace_id = $1 AND system_role IS NULL ORDER BY created_at ASC LIMIT 1",
    )
    .bind(workspace_id)
    .fetch_one(&pool)
    .await
    .expect("database id");
    let files_field_id: uuid::Uuid = sqlx::query_scalar::<_, uuid::Uuid>(
      "SELECT id FROM workspace_database_fields WHERE database_id = $1 AND field_type = 'files' LIMIT 1",
    )
    .bind(database_id)
    .fetch_one(&pool)
    .await
    .expect("files field id");
    let value_json: serde_json::Value = sqlx::query_scalar::<_, serde_json::Value>(
      "SELECT value_json FROM workspace_database_cell_values WHERE field_id = $1 LIMIT 1",
    )
    .bind(files_field_id)
    .fetch_one(&pool)
    .await
    .expect("files cell value_json");

    // Files cell values are persisted as `{ files: [{ blobKey, name, mime, size, cover }] }`.
    let files_array = value_json
      .get("files")
      .and_then(|files| files.as_array())
      .expect("files cell value_json must contain a files array");
    assert_eq!(
      files_array.len(),
      1,
      "Cover cell must contain exactly one uploaded blob after Notion ZIP apply"
    );
    let file_entry = &files_array[0];
    let blob_key = file_entry
      .get("blobKey")
      .and_then(|value| value.as_str())
      .expect("blob key");
    assert!(
      blob_key.starts_with("notion/"),
      "Notion ZIP apply must rewrite the cell blobKey to a workspace `notion/` key; got {blob_key}"
    );
    assert!(
      blob_key.ends_with("cover.png"),
      "rewritten blobKey must preserve the archive basename for traceability; got {blob_key}"
    );
    assert_eq!(
      file_entry.get("name").and_then(|value| value.as_str()),
      Some("cover.png"),
      "rewritten file entry must preserve the original archive name"
    );
    assert_eq!(
      file_entry.get("mime").and_then(|value| value.as_str()),
      Some("image/png"),
      "rewritten file entry must surface the archived PNG MIME type"
    );
    // The Notion snapshot adapter currently sets `cover: false` on
    // every Files cell because Notion does not carry cover semantics
    // in the HTML/ZIP export — the cover marker is purely a Myoxus
    // concept. All we require here is that the field exists and is
    // a boolean so consumers can rely on the schema.
    assert!(
      file_entry.get("cover").and_then(|value| value.as_bool()).is_some(),
      "rewritten file entry must include a boolean `cover` flag"
    );

    // Persisted blob metadata must exist in the workspace's blob store.
    let metadata_count: i64 =
      sqlx::query_scalar("SELECT COUNT(*) FROM blobs WHERE workspace_id = $1 AND key = $2 AND status = 'completed'")
        .bind(workspace_id)
        .bind(blob_key)
        .fetch_one(&pool)
        .await
        .expect("count blob metadata");
    assert_eq!(
      metadata_count, 1,
      "Notion ZIP apply must produce a completed blob metadata row for the rewritten key"
    );

    // And the workspace-blob size must match the bytes we shipped.
    let stored_size: i64 = sqlx::query_scalar("SELECT size FROM blobs WHERE workspace_id = $1 AND key = $2")
      .bind(workspace_id)
      .bind(blob_key)
      .fetch_one(&pool)
      .await
      .expect("blob size");
    assert_eq!(
      stored_size, 67,
      "uploaded blob size must match the archived PNG payload"
    );

    // The stored MIME must match the value the Files cell advertises so
    // downstream consumers (download, preview) read a coherent record.
    let stored_mime: String = sqlx::query_scalar("SELECT mime FROM blobs WHERE workspace_id = $1 AND key = $2")
      .bind(workspace_id)
      .bind(blob_key)
      .fetch_one(&pool)
      .await
      .expect("blob mime");
    assert_eq!(
      stored_mime, "image/png",
      "uploaded blob metadata must preserve the PNG MIME type"
    );

    helpers::cleanup_users(&pool, &[owner_id]).await;
  });
}

/// P-DB-29R: a forced downstream apply failure after asset upload must
/// soft-delete every uploaded blob key so the workspace blob store is
/// left without orphan references. The Notion ZIP apply runs asset
/// materialisation before the JSON apply step, so we force a failure
/// in the cell-value validation that fires AFTER the upload but
/// BEFORE the surrounding transaction commits. The clearest trigger
/// is to ship a Notion ZIP whose body column carries a value that
/// exceeds the configured `max_cell_text_bytes`; the snapshot adapter
/// maps the Notion `rich_text` column to a `Text` field type whose
/// `validate_cell_value` enforces the byte limit on the persisted
/// cell value (`Title` cells are filtered before validation and
/// therefore cannot trigger this check, which is why we use a
/// `rich_text` body column instead of a `title` one).
#[test]
fn pdb29r_notion_zip_apply_rolls_back_uploaded_blobs_on_apply_failure() {
  helpers::block_on_large_stack("pdb29r-notion-zip-rollback", || async {
    use std::io::Write;

    // Tighten the per-cell text limit so the rich-text body cell value
    // is rejected by `validate_cell_value` on the JSON apply step
    // while still leaving room for the HTML/ZIP parsing and asset
    // upload to succeed. The asset upload runs first; the cell-value
    // validation rejects the oversized body second; the rollback path
    // is then responsible for soft-deleting every uploaded blob key.
    let (app, pool, auth_store) = helpers::setup_app_with_config_override(|config| {
      config.databases.max_cell_text_bytes = 32;
    })
    .await;
    let (owner_id, owner_session) = helpers::seed_user(&pool, &auth_store, "pdb29r-notion-zip-rollback-owner").await;
    let workspace_id = helpers::create_workspace(&pool, owner_id).await;

    let mut zip_bytes = Vec::new();
    {
      let cursor = std::io::Cursor::new(&mut zip_bytes);
      let mut zip = zip::ZipWriter::new(cursor);
      let options: zip::write::SimpleFileOptions =
        zip::write::SimpleFileOptions::default().compression_method(zip::CompressionMethod::Stored);
      zip
        .start_file("Roadmap 5f3a4b6c7d8e901234567890abcdef12.html", options)
        .expect("start html entry");
      // Two columns: a `title` column with a small value (titles are
      // filter-validated and bypass `max_cell_text_bytes`) and a
      // `rich_text` body column whose value exceeds 32 bytes. The
      // `rich_text` cell is what trips the apply-side validator.
      let html = r#"<html>
  <head><title>Roadmap</title></head>
  <body>
    <table class="collection-content">
      <thead><tr>
        <th data-property-name="Milestone" data-property-type="title">Milestone</th>
        <th data-property-name="Body" data-property-type="rich_text">Body</th>
        <th data-property-name="Cover" data-property-type="files">Cover</th>
      </tr></thead>
      <tbody>
        <tr><td>Phase 1</td><td>this rich_text body is intentionally longer than the configured max cell text bytes</td><td>cover.png</td></tr>
      </tbody>
    </table>
  </body>
</html>"#;
      zip.write_all(html.as_bytes()).expect("write html");
      zip.start_file("cover.png", options).expect("start png entry");
      let png_bytes: [u8; 67] = [
        0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A, 0x00, 0x00, 0x00, 0x0D, 0x49, 0x48, 0x44, 0x52, 0x00, 0x00,
        0x00, 0x01, 0x00, 0x00, 0x00, 0x01, 0x08, 0x06, 0x00, 0x00, 0x00, 0x1F, 0x15, 0xC4, 0x89, 0x00, 0x00, 0x00,
        0x0D, 0x49, 0x44, 0x41, 0x54, 0x78, 0x9C, 0x62, 0x00, 0x01, 0x00, 0x00, 0x05, 0x00, 0x01, 0x0D, 0x0A, 0x2D,
        0xB4, 0x00, 0x00, 0x00, 0x00, 0x49, 0x45, 0x4E, 0x44, 0xAE, 0x42, 0x60, 0x82,
      ];
      zip.write_all(&png_bytes).expect("write png");
      zip.finish().expect("finish zip");
    }

    let resp = gql_json_upload(
      &app,
      owner_session,
      json!({
        "query": r#"
          mutation ImportNotion($file: Upload!, $input: ImportDatabaseJsonInput!) {
            importDatabaseNotion(file: $file, input: $input) {
              database { database { id title } }
              mode createdRowCount
              warnings { code path message }
            }
          }
        "#,
        "variables": {
          "file": null,
          "input": { "workspaceId": workspace_id.to_string() }
        }
      }),
      "roadmap.zip",
      &zip_bytes,
    )
    .await;
    let errors = gql_errors(&resp);
    assert!(
      !errors.is_empty(),
      "oversized Notion rich-text body must surface a GraphQL error from the JSON apply step: {resp:#}"
    );
    let combined = serde_json::to_string(&errors).expect("serialize errors");
    assert!(
      combined.contains("MIX_DATABASE_LIMIT_EXCEEDED") || combined.contains("max_cell_text_bytes"),
      "forced apply failure must surface the cell-value-limit diagnostic; got {combined}"
    );

    // After the failed apply, the workspace blob store must hold no
    // live (non-soft-deleted) blob metadata rows for the rewritten
    // workspace key. `soft_delete_blob_metadata` flips `deleted_at` to
    // a non-null value but leaves `status = 'completed'` in place (the
    // row stays for the GC sweep), so we check `deleted_at IS NULL`
    // rather than `status = 'completed'`. A row that survives with
    // `deleted_at IS NULL` would still be visible to downstream
    // consumers (download / preview) and would defeat the rollback
    // contract.
    let live_blob_count: i64 = sqlx::query_scalar(
      "SELECT COUNT(*) FROM blobs WHERE workspace_id = $1 AND key LIKE 'notion/%' AND deleted_at IS NULL",
    )
    .bind(workspace_id)
    .fetch_one(&pool)
    .await
    .expect("count live notion blobs after rollback");
    assert_eq!(
      live_blob_count, 0,
      "forced apply failure must soft-delete every uploaded Notion asset (deleted_at must be set)"
    );

    helpers::cleanup_users(&pool, &[owner_id]).await;
  });
}

/// P-DB-29R: Notion ZIP apply must surface
/// `MIX_DATABASE_NOTION_ASSET_REJECTED` in the GraphQL `warnings`
/// list when the BlobService rejects an upload. The test ships a
/// Notion ZIP whose referenced asset entry has an unsafe archive
/// path (ZipSlip) so the snapshot adapter already marks the entry
/// as `AssetRejected`; the apply path must propagate that
/// diagnostic to the GraphQL response.
#[test]
fn pdb29r_notion_zip_apply_emits_asset_rejected_warning_when_unsafe_path() {
  helpers::block_on_large_stack("pdb29r-notion-zip-rejected", || async {
    use std::io::Write;

    let (app, pool, auth_store) = helpers::setup_app().await;
    let (owner_id, owner_session) = helpers::seed_user(&pool, &auth_store, "pdb29r-notion-zip-rejected-owner").await;
    let workspace_id = helpers::create_workspace(&pool, owner_id).await;

    // Build a Notion-style ZIP where the HTML cell references a
    // file with an unsafe archive path. The snapshot adapter is
    // expected to emit `MIX_DATABASE_NOTION_ASSET_REJECTED` for
    // unsafe paths; the apply path must propagate that diagnostic.
    let mut zip_bytes = Vec::new();
    {
      let cursor = std::io::Cursor::new(&mut zip_bytes);
      let mut zip = zip::ZipWriter::new(cursor);
      let options: zip::write::SimpleFileOptions =
        zip::write::SimpleFileOptions::default().compression_method(zip::CompressionMethod::Stored);
      zip
        .start_file("Roadmap 5f3a4b6c7d8e901234567890abcdef12.html", options)
        .expect("start html entry");
      let html = r#"<html>
  <head><title>Roadmap</title></head>
  <body>
    <table class="collection-content">
      <thead><tr>
        <th data-property-name="Milestone" data-property-type="title">Milestone</th>
        <th data-property-name="Cover" data-property-type="files">Cover</th>
      </tr></thead>
      <tbody>
        <tr><td>Phase 1</td><td>../etc/passwd</td></tr>
      </tbody>
    </table>
  </body>
</html>"#;
      zip.write_all(html.as_bytes()).expect("write html");
      zip.start_file("../etc/passwd", options).expect("start unsafe entry");
      zip.write_all(b"placeholder").expect("write unsafe body");
      zip.finish().expect("finish zip");
    }

    let resp = gql_json_upload(
      &app,
      owner_session,
      json!({
        "query": r#"
          mutation ImportNotion($file: Upload!, $input: ImportDatabaseJsonInput!) {
            importDatabaseNotion(file: $file, input: $input) {
              database { database { id title } rowCount }
              createdRowCount
              warnings { code path message }
            }
          }
        "#,
        "variables": {
          "file": null,
          "input": { "workspaceId": workspace_id.to_string() }
        }
      }),
      "roadmap.zip",
      &zip_bytes,
    )
    .await;
    let imported = gql_data(&resp, &["importDatabaseNotion"]);
    assert_eq!(imported["createdRowCount"], 1);
    let warnings = imported["warnings"].as_array().expect("warnings");
    assert!(
      warnings
        .iter()
        .any(|warning| warning["code"] == "MIX_DATABASE_NOTION_ASSET_REJECTED"),
      "Notion ZIP apply with an unsafe asset path must surface MIX_DATABASE_NOTION_ASSET_REJECTED; got {warnings:?}"
    );
    // No workspace blob should have been materialised for the unsafe
    // entry.
    let live_blob_count: i64 =
      sqlx::query_scalar("SELECT COUNT(*) FROM blobs WHERE workspace_id = $1 AND key LIKE 'notion/%'")
        .bind(workspace_id)
        .fetch_one(&pool)
        .await
        .expect("count live notion blobs");
    assert_eq!(
      live_blob_count, 0,
      "unsafe asset paths must never produce a workspace blob"
    );

    helpers::cleanup_users(&pool, &[owner_id]).await;
  });
}

/// P-DB-29R: Notion HTML apply with a People column whose values match
/// active workspace members must produce real `Users` cell values, not
/// readable text placeholders. The matched identities must surface
/// `MIX_DATABASE_NOTION_PEOPLE_MATCHED` info diagnostics in the
/// apply result.
#[test]
fn pdb29r_notion_people_apply_resolves_matched_workspace_members() {
  helpers::block_on_large_stack("pdb29r-notion-people-matched", || async {
    let (app, pool, auth_store) = helpers::setup_app().await;
    let (owner_id, owner_session) = helpers::seed_user(&pool, &auth_store, "pdb29r-notion-people-matched-owner").await;
    // Match-by-display-name candidate.
    let (alice_id, _) =
      helpers::seed_user_with_name(&pool, &auth_store, "pdb29r-notion-people-alice", "Alice Example").await;
    // Match-by-email candidate (handle should win over display name
    // when both are unique, but with one candidate per identity the
    // behaviour is indistinguishable — we just need every value to
    // resolve).
    let (bob_id, _) = helpers::seed_user_with_name(&pool, &auth_store, "pdb29r-notion-people-bob", "Bob Builder").await;
    let workspace_id = helpers::create_workspace(&pool, owner_id).await;
    helpers::add_workspace_member(&pool, workspace_id, owner_id).await;
    helpers::add_workspace_member(&pool, workspace_id, alice_id).await;
    helpers::add_workspace_member(&pool, workspace_id, bob_id).await;

    let html = r#"<html><body>
      <h1>Tasks</h1>
      <table class="collection-content">
        <thead><tr>
          <th data-property-name="Name" data-property-type="title">Name</th>
          <th data-property-name="Owners" data-property-type="people">Owners</th>
        </tr></thead>
        <tbody>
          <tr><td>Phase 1</td><td>Alice Example, Bob Builder</td></tr>
        </tbody>
      </table>
    </body></html>"#;

    let resp = gql_json_upload(
      &app,
      owner_session,
      json!({
        "query": r#"
          mutation ImportNotion($file: Upload!, $input: ImportDatabaseJsonInput!) {
            importDatabaseNotion(file: $file, input: $input) {
              database { database { id title } }
              mode createdRowCount
              warnings { code path message }
            }
          }
        "#,
        "variables": {
          "file": null,
          "input": { "workspaceId": workspace_id.to_string() }
        }
      }),
      "tasks.html",
      html.as_bytes(),
    )
    .await;
    let imported = gql_data(&resp, &["importDatabaseNotion"]);
    assert_eq!(imported["createdRowCount"], 1);
    let warnings = imported["warnings"].as_array().expect("warnings");
    assert!(
      warnings
        .iter()
        .any(|w| w["code"] == "MIX_DATABASE_NOTION_PEOPLE_MATCHED"),
      "matched People values must surface MIX_DATABASE_NOTION_PEOPLE_MATCHED; got {warnings:?}"
    );
    assert!(
      !warnings
        .iter()
        .any(|w| w["code"] == "MIX_DATABASE_NOTION_PEOPLE_UNMATCHED"),
      "matched People values must not emit MIX_DATABASE_NOTION_PEOPLE_UNMATCHED"
    );

    // Verify the persisted cell value is a Users cell referencing both
    // matched member ids.
    let database_id: uuid::Uuid = sqlx::query_scalar::<_, uuid::Uuid>(
      "SELECT id FROM workspace_databases WHERE workspace_id = $1 AND system_role IS NULL ORDER BY created_at ASC LIMIT 1",
    )
    .bind(workspace_id)
    .fetch_one(&pool)
    .await
    .expect("database id");
    let field_id: uuid::Uuid = sqlx::query_scalar::<_, uuid::Uuid>(
      "SELECT id FROM workspace_database_fields WHERE database_id = $1 AND field_type = 'users' LIMIT 1",
    )
    .bind(database_id)
    .fetch_one(&pool)
    .await
    .expect("users field id");
    let value_json: serde_json::Value = sqlx::query_scalar::<_, serde_json::Value>(
      "SELECT value_json FROM workspace_database_cell_values WHERE field_id = $1 LIMIT 1",
    )
    .bind(field_id)
    .fetch_one(&pool)
    .await
    .expect("users cell value_json");
    let user_ids: Vec<uuid::Uuid> = value_json
      .as_array()
      .expect("users cell array")
      .iter()
      .map(|v| {
        let raw = v.as_str().expect("user id string");
        uuid::Uuid::parse_str(raw).expect("valid persisted user uuid")
      })
      .collect();
    let mut resolved = user_ids.clone();
    resolved.sort();
    let mut expected = vec![alice_id, bob_id];
    expected.sort();
    assert_eq!(
      resolved, expected,
      "matched People values must be persisted as Users cell ids; got {resolved:?}"
    );

    helpers::cleanup_users(&pool, &[owner_id, alice_id, bob_id]).await;
  });
}

/// P-DB-29R: Notion HTML apply with a People column whose values do
/// not match any active workspace member must leave the `Users` cells
/// empty and surface `MIX_DATABASE_NOTION_PEOPLE_UNMATCHED` warnings.
#[test]
fn pdb29r_notion_people_apply_keeps_unmatched_value_as_empty_users_cell() {
  helpers::block_on_large_stack("pdb29r-notion-people-unmatched", || async {
    let (app, pool, auth_store) = helpers::setup_app().await;
    let (owner_id, owner_session) =
      helpers::seed_user(&pool, &auth_store, "pdb29r-notion-people-unmatched-owner").await;
    let workspace_id = helpers::create_workspace(&pool, owner_id).await;
    helpers::add_workspace_member(&pool, workspace_id, owner_id).await;

    let html = r#"<html><body>
      <h1>Tasks</h1>
      <table class="collection-content">
        <thead><tr>
          <th data-property-name="Name" data-property-type="title">Name</th>
          <th data-property-name="Owners" data-property-type="people">Owners</th>
        </tr></thead>
        <tbody>
          <tr><td>Phase 1</td><td>Stranger Person, Another Stranger</td></tr>
        </tbody>
      </table>
    </body></html>"#;

    let resp = gql_json_upload(
      &app,
      owner_session,
      json!({
        "query": r#"
          mutation ImportNotion($file: Upload!, $input: ImportDatabaseJsonInput!) {
            importDatabaseNotion(file: $file, input: $input) {
              database { database { id title } }
              createdRowCount
              warnings { code path message }
            }
          }
        "#,
        "variables": {
          "file": null,
          "input": { "workspaceId": workspace_id.to_string() }
        }
      }),
      "tasks.html",
      html.as_bytes(),
    )
    .await;
    let imported = gql_data(&resp, &["importDatabaseNotion"]);
    assert_eq!(imported["createdRowCount"], 1);
    let warnings = imported["warnings"].as_array().expect("warnings");
    assert!(
      warnings
        .iter()
        .filter(|w| w["code"] == "MIX_DATABASE_NOTION_PEOPLE_UNMATCHED")
        .count()
        >= 2,
      "every unmatched People identity must surface a UNMATCHED warning; got {warnings:?}"
    );
    assert!(
      !warnings
        .iter()
        .any(|w| w["code"] == "MIX_DATABASE_NOTION_PEOPLE_MATCHED"),
      "no People identity is matched, MATCHED must not be emitted"
    );

    // Verify no Users cell values were persisted.
    let database_id: uuid::Uuid = sqlx::query_scalar::<_, uuid::Uuid>(
      "SELECT id FROM workspace_databases WHERE workspace_id = $1 AND system_role IS NULL ORDER BY created_at ASC LIMIT 1",
    )
    .bind(workspace_id)
    .fetch_one(&pool)
    .await
    .expect("database id");
    let live_users_count: i64 = sqlx::query_scalar::<_, i64>(
      "SELECT COUNT(*) FROM workspace_database_cell_values cv
       JOIN workspace_database_fields f ON f.id = cv.field_id
       WHERE f.database_id = $1
         AND f.field_type = 'users'
         AND CASE WHEN jsonb_typeof(cv.value_json) = 'array'
                  THEN jsonb_array_length(cv.value_json) > 0
                  ELSE false END",
    )
    .bind(database_id)
    .fetch_one(&pool)
    .await
    .expect("count users cells");
    assert_eq!(
      live_users_count, 0,
      "unmatched People identities must not produce a Users cell"
    );

    helpers::cleanup_users(&pool, &[owner_id]).await;
  });
}

/// P-DB-29R: Notion HTML apply with two active workspace members that
/// both share the same display name as a Notion People value must
/// emit `MIX_DATABASE_NOTION_PEOPLE_AMBIGUOUS` and leave the `Users`
/// cell empty (the operator must pick one manually).
#[test]
fn pdb29r_notion_people_apply_keeps_ambiguous_match_as_empty_users_cell() {
  helpers::block_on_large_stack("pdb29r-notion-people-ambiguous", || async {
    let (app, pool, auth_store) = helpers::setup_app().await;
    let (owner_id, owner_session) =
      helpers::seed_user(&pool, &auth_store, "pdb29r-notion-people-ambiguous-owner").await;
    // Two members sharing the same display name produce an ambiguous
    // match when the People value matches both. We seed both with the
    // same display name "Dupe Person" and a unique email each.
    let (dupe1_id, _) =
      helpers::seed_user_with_name(&pool, &auth_store, "pdb29r-notion-people-ambiguous-1", "Dupe Person").await;
    let (dupe2_id, _) =
      helpers::seed_user_with_name(&pool, &auth_store, "pdb29r-notion-people-ambiguous-2", "Dupe Person").await;
    let workspace_id = helpers::create_workspace(&pool, owner_id).await;
    helpers::add_workspace_member(&pool, workspace_id, owner_id).await;
    helpers::add_workspace_member(&pool, workspace_id, dupe1_id).await;
    helpers::add_workspace_member(&pool, workspace_id, dupe2_id).await;

    let html = r#"<html><body>
      <h1>Tasks</h1>
      <table class="collection-content">
        <thead><tr>
          <th data-property-name="Name" data-property-type="title">Name</th>
          <th data-property-name="Owners" data-property-type="people">Owners</th>
        </tr></thead>
        <tbody>
          <tr><td>Phase 1</td><td>Dupe Person</td></tr>
        </tbody>
      </table>
    </body></html>"#;

    let resp = gql_json_upload(
      &app,
      owner_session,
      json!({
        "query": r#"
          mutation ImportNotion($file: Upload!, $input: ImportDatabaseJsonInput!) {
            importDatabaseNotion(file: $file, input: $input) {
              database { database { id title } }
              createdRowCount
              warnings { code path message }
            }
          }
        "#,
        "variables": {
          "file": null,
          "input": { "workspaceId": workspace_id.to_string() }
        }
      }),
      "tasks.html",
      html.as_bytes(),
    )
    .await;
    let imported = gql_data(&resp, &["importDatabaseNotion"]);
    assert_eq!(imported["createdRowCount"], 1);
    let warnings = imported["warnings"].as_array().expect("warnings");
    assert!(
      warnings
        .iter()
        .any(|w| w["code"] == "MIX_DATABASE_NOTION_PEOPLE_AMBIGUOUS"),
      "ambiguous People identity must surface MIX_DATABASE_NOTION_PEOPLE_AMBIGUOUS; got {warnings:?}"
    );
    assert!(
      !warnings
        .iter()
        .any(|w| w["code"] == "MIX_DATABASE_NOTION_PEOPLE_MATCHED"),
      "ambiguous People identity must not surface MATCHED"
    );

    // Verify no Users cell value was persisted for the ambiguous row.
    let database_id: uuid::Uuid = sqlx::query_scalar::<_, uuid::Uuid>(
      "SELECT id FROM workspace_databases WHERE workspace_id = $1 AND system_role IS NULL ORDER BY created_at ASC LIMIT 1",
    )
    .bind(workspace_id)
    .fetch_one(&pool)
    .await
    .expect("database id");
    let live_users_count: i64 = sqlx::query_scalar::<_, i64>(
      "SELECT COUNT(*) FROM workspace_database_cell_values cv
       JOIN workspace_database_fields f ON f.id = cv.field_id
       WHERE f.database_id = $1
         AND f.field_type = 'users'
         AND CASE WHEN jsonb_typeof(cv.value_json) = 'array'
                  THEN jsonb_array_length(cv.value_json) > 0
                  ELSE false END",
    )
    .bind(database_id)
    .fetch_one(&pool)
    .await
    .expect("count users cells");
    assert_eq!(
      live_users_count, 0,
      "ambiguous People identities must not produce a Users cell"
    );

    helpers::cleanup_users(&pool, &[owner_id, dupe1_id, dupe2_id]).await;
  });
}

// ────────────────────────────────────────────────────────────────────────────
// P-DB-29B-C: GraphQL-level precondition + conflict contract
//
// The service emits `MIX_DATABASE_*_CONFLICT` codes on stale writes; the
// `map_database_error` helper surfaces them as `extensions.code` on the
// GraphQL error and exposes the `latest_state` payload as a sibling
// `extensions.latestState` field. These tests pin that contract so the
// client conflict-resolution modal can rely on it.
// ────────────────────────────────────────────────────────────────────────────

#[test]
fn pdb29b_graphql_stale_cell_update_returns_cell_conflict_with_latest_state() {
  helpers::block_on_large_stack("pdb29b-gql-cell-conflict", || async {
    let (app, pool, auth_store) = helpers::setup_app().await;
    let (owner_id, owner_session) = helpers::seed_user(&pool, &auth_store, "pdb29b-gql-cell-owner").await;
    let workspace_id = helpers::create_workspace(&pool, owner_id).await;

    let create = helpers::gql(
      &app,
      owner_session,
      json!({
        "query": r#"
          mutation($input: CreateDatabaseInput!) {
            createDatabase(input: $input) {
              database { id }
              fields { id fieldType }
            }
          }
        "#,
        "variables": {
          "input": {
            "workspaceId": workspace_id.to_string(),
            "title": "Stale-cell",
            "initialViewKind": "Table",
          }
        }
      }),
    )
    .await;
    let created = gql_data(&create, &["createDatabase"]);
    let database_id = created["database"]["id"].as_str().expect("database id").to_string();
    let title_field_id = created["fields"][0]["id"].as_str().expect("title field id").to_string();

    // Add a dedicated Text field so we can target a non-Title cell value.
    let text_field = helpers::gql(
      &app,
      owner_session,
      json!({
        "query": r#"
          mutation($input: CreateDatabaseFieldInput!) {
            createDatabaseField(input: $input) { id }
          }
        "#,
        "variables": {
          "input": {
            "databaseId": database_id.clone(),
            "name": "Body",
            "fieldType": "Text",
            "config": { "text": { "multiline": false } },
            "required": false
          }
        }
      }),
    )
    .await;
    let text_field_id = gql_data(&text_field, &["createDatabaseField", "id"])
      .as_str()
      .expect("text field id")
      .to_string();

    let row = helpers::gql(
      &app,
      owner_session,
      json!({
        "query": r#"mutation($input: CreateDatabaseRowInput!) {
          createDatabaseRow(input: $input) { row { id editRevision } }
        }"#,
        "variables": {
          "input": {
            "databaseId": database_id.clone(),
            "title": "Stale",
          }
        }
      }),
    )
    .await;
    let row_data = gql_data(&row, &["createDatabaseRow", "row"]);
    let row_id = row_data["id"].as_str().expect("row id").to_string();
    assert_eq!(row_data["editRevision"], 1);

    let stale_call = helpers::gql(
      &app,
      owner_session,
      json!({
        "query": r#"mutation($input: UpdateDatabaseCellValueInput!) {
          updateDatabaseCellValue(input: $input) { fieldId editRevision }
        }"#,
        "variables": {
          "input": {
            "databaseId": database_id.clone(),
            "rowId": row_id.clone(),
            "fieldId": text_field_id,
            "value": { "text": "stale" },
            // A never-written cell has revision 0. Revision 1 therefore
            // deterministically represents a stale baseline.
            "expectedEditRevision": 1,
            "force": false,
          }
        }
      }),
    )
    .await;
    let errors = gql_errors(&stale_call);
    assert!(
      !errors.is_empty(),
      "stale write must produce a GraphQL error; got {stale_call}"
    );
    let extensions = &errors[0]["extensions"];
    assert_eq!(
      extensions["code"], "MIX_DATABASE_CELL_CONFLICT",
      "conflict code must be propagated to extensions.code; got {errors:?}"
    );
    let latest = &extensions["latestState"];
    assert!(
      latest.is_string(),
      "latestState must be a JSON-encoded string, got {latest}"
    );
    let parsed: serde_json::Value = serde_json::from_str(latest.as_str().expect("latestState string"))
      .expect("latestState must be a valid JSON object");
    assert!(parsed.is_object(), "latestState must decode to an object");
    assert_eq!(parsed["rowId"], row_id);
    assert_eq!(parsed["databaseId"], database_id);

    // Drain the title field reference so the linter does not flag it as
    // unused; the test contract guarantees both fields exist on the
    // created database but the assertion only targets the text field.
    assert!(!title_field_id.is_empty());

    helpers::cleanup_workspaces(&pool, &[workspace_id]).await;
    helpers::cleanup_users(&pool, &[owner_id]).await;
  });
}

#[test]
fn persisted_legacy_database_graphql_preview_apply_acl_and_blocking_contract() {
  helpers::block_on_large_stack("legacy-database-migration-graphql", || async {
    let (app, pool, auth_store) = helpers::setup_app().await;
    let (owner_id, owner_session) = helpers::seed_user(&pool, &auth_store, "legacy-db-migration-owner").await;
    let (outsider_id, outsider_session) = helpers::seed_user(&pool, &auth_store, "legacy-db-migration-outsider").await;
    let workspace_id = helpers::create_workspace(&pool, owner_id).await;
    let valid_document_id = persist_legacy_database_document(
      &pool,
      workspace_id,
      owner_id,
      "Legacy Databases",
      legacy_database_fixture_update("workspace-snapshot-valid.zip"),
    )
    .await;

    let preview_query = r#"
      query PreviewLegacyDatabaseMigration($input: LegacyDatabaseMigrationInput!) {
        previewLegacyDatabaseMigration(input: $input) {
          databaseIds
          blockReferences {
            sourceDocumentId
            blockId
            targetDatabaseId
            targetViewId
            alreadyMigrated
          }
          fieldCount
          rowCount
          cellCount
          viewCount
          diagnostics { code severity message context }
          applyAllowed
        }
      }
    "#;
    let input = json!({
      "workspaceId": workspace_id.to_string(),
      "documentIds": [valid_document_id.to_string()],
    });
    let preview = helpers::gql(
      &app,
      owner_session,
      json!({ "query": preview_query, "variables": { "input": input.clone() } }),
    )
    .await;
    let plan = gql_data(&preview, &["previewLegacyDatabaseMigration"]);
    assert_eq!(plan["applyAllowed"], true);
    assert_eq!(plan["databaseIds"].as_array().map(Vec::len), Some(2));
    assert_eq!(plan["blockReferences"].as_array().map(Vec::len), Some(2));
    assert_eq!(plan["fieldCount"], 18);
    assert_eq!(plan["rowCount"], 3);
    assert_eq!(plan["cellCount"], 24);
    assert_eq!(plan["viewCount"], 3);
    let encoded_preview = preview.to_string();
    for prohibited in ["Server-owned migration", "Reference-only embed", "asset-logo.png"] {
      assert!(
        !encoded_preview.contains(prohibited),
        "GraphQL preview leaked {prohibited}"
      );
    }

    let denied = helpers::gql(
      &app,
      outsider_session,
      json!({ "query": preview_query, "variables": { "input": input.clone() } }),
    )
    .await;
    assert_eq!(gql_errors(&denied).len(), 1, "cross-workspace preview must be denied");

    let updates_before: i64 = sqlx::query_scalar("SELECT count(*) FROM doc_updates WHERE doc_id = $1")
      .bind(valid_document_id)
      .fetch_one(&pool)
      .await
      .expect("valid document update count");
    let apply_query = r#"
      mutation ApplyLegacyDatabaseMigration($input: LegacyDatabaseMigrationInput!) {
        applyLegacyDatabaseMigration(input: $input) {
          plan { databaseIds applyAllowed diagnostics { code severity message context } }
          createdDatabaseIds
          migratedBlockCount
        }
      }
    "#;
    let applied = helpers::gql(
      &app,
      owner_session,
      json!({ "query": apply_query, "variables": { "input": input.clone() } }),
    )
    .await;
    let result = gql_data(&applied, &["applyLegacyDatabaseMigration"]);
    assert_eq!(result["plan"]["applyAllowed"], true);
    assert_eq!(result["createdDatabaseIds"].as_array().map(Vec::len), Some(2));
    assert_eq!(result["migratedBlockCount"], 2);
    let updates_after: i64 = sqlx::query_scalar("SELECT count(*) FROM doc_updates WHERE doc_id = $1")
      .bind(valid_document_id)
      .fetch_one(&pool)
      .await
      .expect("migrated document update count");
    assert_eq!(updates_after, updates_before + 1);

    let retried = helpers::gql(
      &app,
      owner_session,
      json!({ "query": apply_query, "variables": { "input": input } }),
    )
    .await;
    let retry = gql_data(&retried, &["applyLegacyDatabaseMigration"]);
    assert!(retry["createdDatabaseIds"].as_array().is_some_and(Vec::is_empty));
    assert_eq!(retry["migratedBlockCount"], 0);

    let invalid_document_id = persist_legacy_database_document(
      &pool,
      workspace_id,
      owner_id,
      "Invalid legacy Database",
      legacy_database_fixture_update("invalid/database-invalid.zip"),
    )
    .await;
    let invalid_input = json!({
      "workspaceId": workspace_id.to_string(),
      "documentIds": [invalid_document_id.to_string()],
    });
    let invalid_preview = helpers::gql(
      &app,
      owner_session,
      json!({ "query": preview_query, "variables": { "input": invalid_input.clone() } }),
    )
    .await;
    let invalid_plan = gql_data(&invalid_preview, &["previewLegacyDatabaseMigration"]);
    assert_eq!(invalid_plan["applyAllowed"], false);
    assert!(invalid_plan["diagnostics"].as_array().is_some_and(|items| {
      items
        .iter()
        .any(|item| item["code"] == "MIX_WORKSPACE_IMPORT_DATABASE_INVALID" && item["severity"] == "blocking")
    }));
    let databases_before: i64 = sqlx::query_scalar("SELECT count(*) FROM workspace_databases WHERE workspace_id = $1")
      .bind(workspace_id)
      .fetch_one(&pool)
      .await
      .expect("Database count before blocked apply");
    let invalid_updates_before: i64 = sqlx::query_scalar("SELECT count(*) FROM doc_updates WHERE doc_id = $1")
      .bind(invalid_document_id)
      .fetch_one(&pool)
      .await
      .expect("invalid document update count");
    let blocked_apply = helpers::gql(
      &app,
      owner_session,
      json!({ "query": apply_query, "variables": { "input": invalid_input } }),
    )
    .await;
    let blocked = gql_data(&blocked_apply, &["applyLegacyDatabaseMigration"]);
    assert_eq!(blocked["plan"]["applyAllowed"], false);
    assert!(blocked["createdDatabaseIds"].as_array().is_some_and(Vec::is_empty));
    assert_eq!(blocked["migratedBlockCount"], 0);
    assert_eq!(
      sqlx::query_scalar::<_, i64>("SELECT count(*) FROM workspace_databases WHERE workspace_id = $1")
        .bind(workspace_id)
        .fetch_one(&pool)
        .await
        .expect("Database count after blocked apply"),
      databases_before
    );
    assert_eq!(
      sqlx::query_scalar::<_, i64>("SELECT count(*) FROM doc_updates WHERE doc_id = $1")
        .bind(invalid_document_id)
        .fetch_one(&pool)
        .await
        .expect("invalid document updates after blocked apply"),
      invalid_updates_before
    );

    helpers::cleanup_workspaces(&pool, &[workspace_id]).await;
    helpers::cleanup_users(&pool, &[owner_id, outsider_id]).await;
  });
}

#[test]
fn pdb29b_graphql_force_overwrite_acknowledges_stale_snapshot_and_succeeds() {
  helpers::block_on_large_stack("pdb29b-gql-cell-force", || async {
    let (app, pool, auth_store) = helpers::setup_app_with_audit().await;
    let (owner_id, owner_session) = helpers::seed_user(&pool, &auth_store, "pdb29b-gql-force-owner").await;
    let workspace_id = helpers::create_workspace(&pool, owner_id).await;

    let create = helpers::gql(
      &app,
      owner_session,
      json!({
        "query": r#"
          mutation($input: CreateDatabaseInput!) {
            createDatabase(input: $input) {
              database { id }
              fields { id fieldType }
            }
          }
        "#,
        "variables": {
          "input": {
            "workspaceId": workspace_id.to_string(),
            "title": "Force-cell",
            "initialViewKind": "Table",
          }
        }
      }),
    )
    .await;
    let created = gql_data(&create, &["createDatabase"]);
    let database_id = created["database"]["id"].as_str().expect("database id").to_string();

    let text_field = helpers::gql(
      &app,
      owner_session,
      json!({
        "query": r#"
          mutation($input: CreateDatabaseFieldInput!) {
            createDatabaseField(input: $input) { id }
          }
        "#,
        "variables": {
          "input": {
            "databaseId": database_id.clone(),
            "name": "Body",
            "fieldType": "Text",
            "config": { "text": { "multiline": false } },
            "required": false
          }
        }
      }),
    )
    .await;
    let text_field_id = gql_data(&text_field, &["createDatabaseField", "id"])
      .as_str()
      .expect("text field id")
      .to_string();

    let row = helpers::gql(
      &app,
      owner_session,
      json!({
        "query": r#"mutation($input: CreateDatabaseRowInput!) {
          createDatabaseRow(input: $input) { row { id editRevision } }
        }"#,
        "variables": {
          "input": {
            "databaseId": database_id.clone(),
            "title": "Forced",
          }
        }
      }),
    )
    .await;
    let row_data = gql_data(&row, &["createDatabaseRow", "row"]);
    let row_id = row_data["id"].as_str().expect("row id").to_string();
    assert_eq!(row_data["editRevision"], 1);

    let force_call = helpers::gql(
      &app,
      owner_session,
      json!({
        "query": r#"mutation($input: UpdateDatabaseCellValueInput!) {
          updateDatabaseCellValue(input: $input) { fieldId editRevision }
        }"#,
        "variables": {
          "input": {
            "databaseId": database_id,
            "rowId": row_id,
            "fieldId": text_field_id,
            "value": { "text": "after-force" },
            "expectedEditRevision": 1,
            "force": true,
          }
        }
      }),
    )
    .await;
    assert!(
      gql_errors(&force_call).is_empty(),
      "force=true must succeed even with a stale snapshot; got {force_call}"
    );
    assert_eq!(gql_data(&force_call, &["updateDatabaseCellValue"])["editRevision"], 1);
    let overwrite_audit_count: i64 = sqlx::query_scalar(
      "SELECT COUNT(*) FROM admin_audit_log WHERE actor_user_id = $1 AND event_key = 'database.cell.overwrite'",
    )
    .bind(owner_id)
    .fetch_one(&pool)
    .await
    .expect("forced overwrite audit count");
    assert_eq!(overwrite_audit_count, 1, "force must be explicitly auditable");
    let activity_deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(2);
    loop {
      let activity_count: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM database_activity_events WHERE actor_user_id = $1 AND database_id = $2 AND event_type = 'cell.changed'",
      )
      .bind(owner_id)
      .bind(database_id.parse::<uuid::Uuid>().expect("database UUID"))
      .fetch_one(&pool)
      .await
      .expect("forced overwrite activity count");
      if activity_count == 1 {
        break;
      }
      assert!(
        tokio::time::Instant::now() < activity_deadline,
        "forced overwrite must retain the ordinary workspace-visible cell activity"
      );
      tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }

    helpers::cleanup_workspaces(&pool, &[workspace_id]).await;
    helpers::cleanup_users(&pool, &[owner_id]).await;
  });
}

#[test]
fn pdb29b_graphql_revision_contract_covers_row_field_view_reorders_and_bulk() {
  helpers::block_on_large_stack("pdb29b-gql-revision-families", || async {
    let (app, pool, auth_store) = helpers::setup_app().await;
    let (owner_id, owner_session) = helpers::seed_user(&pool, &auth_store, "pdb29b-gql-family-owner").await;
    let workspace_id = helpers::create_workspace(&pool, owner_id).await;

    let created = helpers::gql(
      &app,
      owner_session,
      json!({
        "query": r#"
          mutation($input: CreateDatabaseInput!) {
            createDatabase(input: $input) {
              database { id editRevision }
              fields { id fieldType editRevision }
              views { id editRevision }
            }
          }
        "#,
        "variables": { "input": {
          "workspaceId": workspace_id.to_string(),
          "title": "Revision families",
          "initialViewKind": "Table"
        }}
      }),
    )
    .await;
    let record = gql_data(&created, &["createDatabase"]);
    let database_id = record["database"]["id"].as_str().expect("database id").to_string();
    let title_field_id = record["fields"][0]["id"].as_str().expect("title field").to_string();
    let first_view_id = record["views"][0]["id"].as_str().expect("initial view").to_string();
    assert_eq!(record["database"]["editRevision"], 1);
    assert_eq!(record["fields"][0]["editRevision"], 1);
    assert_eq!(record["views"][0]["editRevision"], 1);

    let field = helpers::gql(
      &app,
      owner_session,
      json!({
        "query": r#"mutation($input: CreateDatabaseFieldInput!) {
          createDatabaseField(input: $input) { id editRevision }
        }"#,
        "variables": { "input": {
          "databaseId": database_id,
          "name": "Body",
          "fieldType": "Text",
          "config": { "text": { "multiline": false } },
          "required": false
        }}
      }),
    )
    .await;
    let field_data = gql_data(&field, &["createDatabaseField"]);
    let field_id = field_data["id"].as_str().expect("field id").to_string();
    assert_eq!(field_data["editRevision"], 1);

    let second_view = helpers::gql(
      &app,
      owner_session,
      json!({
        "query": r#"mutation($input: CreateDatabaseViewInput!) {
          createDatabaseView(input: $input) { id editRevision }
        }"#,
        "variables": { "input": {
          "databaseId": database_id,
          "name": "Second",
          "viewKind": "Table",
          "config": { "table": {
            "titleFieldId": title_field_id,
            "visibleFieldIds": [title_field_id, field_id],
            "fieldWidths": [], "sort": [], "filter": []
          }}
        }}
      }),
    )
    .await;
    let second_view_data = gql_data(&second_view, &["createDatabaseView"]);
    let second_view_id = second_view_data["id"].as_str().expect("second view id").to_string();

    let row = helpers::gql(
      &app,
      owner_session,
      json!({
        "query": r#"mutation($input: CreateDatabaseRowInput!) {
          createDatabaseRow(input: $input) { row { id editRevision } }
        }"#,
        "variables": { "input": { "databaseId": database_id, "title": "Row" } }
      }),
    )
    .await;
    let row_data = gql_data(&row, &["createDatabaseRow", "row"]);
    let row_id = row_data["id"].as_str().expect("row id").to_string();

    let stale_row = helpers::gql(
      &app,
      owner_session,
      json!({
        "query": r#"mutation($input: UpdateDatabaseRowTitleInput!) {
          updateDatabaseRowTitle(input: $input) { rowId editRevision }
        }"#,
        "variables": { "input": {
          "databaseId": database_id, "rowId": row_id, "titleFieldId": title_field_id,
          "title": "Stale", "expectedEditRevision": 99, "force": false
        }}
      }),
    )
    .await;
    let latest_row = assert_database_conflict(&stale_row, "MIX_DATABASE_ROW_CONFLICT");
    assert_eq!(latest_row["editRevision"], 1);

    let stale_row_position = helpers::gql(
      &app,
      owner_session,
      json!({
        "query": r#"mutation($input: UpdateDatabaseRowPositionInput!) {
          updateDatabaseRowPosition(input: $input) { row { id editRevision } }
        }"#,
        "variables": { "input": {
          "databaseId": database_id, "rowId": row_id, "position": 50,
          "expectedEditRevision": 99, "force": false
        }}
      }),
    )
    .await;
    assert_eq!(
      assert_database_conflict(&stale_row_position, "MIX_DATABASE_ROW_CONFLICT")["editRevision"],
      1
    );

    let stale_row_delete = helpers::gql(
      &app,
      owner_session,
      json!({
        "query": r#"mutation($input: DeleteDatabaseRowInput!) {
          deleteDatabaseRow(input: $input)
        }"#,
        "variables": { "input": {
          "databaseId": database_id, "rowId": row_id,
          "expectedEditRevision": 99, "force": false
        }}
      }),
    )
    .await;
    assert_eq!(
      assert_database_conflict(&stale_row_delete, "MIX_DATABASE_ROW_CONFLICT")["editRevision"],
      1
    );

    let stale_field = helpers::gql(
      &app,
      owner_session,
      json!({
        "query": r#"mutation($input: UpdateDatabaseFieldInput!) {
          updateDatabaseField(input: $input) { id editRevision }
        }"#,
        "variables": { "input": {
          "databaseId": database_id, "fieldId": field_id, "name": "Stale",
          "expectedEditRevision": 99, "force": false
        }}
      }),
    )
    .await;
    assert_eq!(
      assert_database_conflict(&stale_field, "MIX_DATABASE_FIELD_CONFLICT")["editRevision"],
      1
    );

    let stale_field_delete = helpers::gql(
      &app,
      owner_session,
      json!({
        "query": r#"mutation($input: DeleteDatabaseFieldInput!) {
          deleteDatabaseField(input: $input)
        }"#,
        "variables": { "input": {
          "databaseId": database_id, "fieldId": field_id,
          "expectedEditRevision": 99, "force": false
        }}
      }),
    )
    .await;
    assert_eq!(
      assert_database_conflict(&stale_field_delete, "MIX_DATABASE_FIELD_CONFLICT")["editRevision"],
      1
    );

    let stale_view = helpers::gql(
      &app,
      owner_session,
      json!({
        "query": r#"mutation($input: UpdateDatabaseViewInput!) {
          updateDatabaseView(input: $input) { id editRevision }
        }"#,
        "variables": { "input": {
          "databaseId": database_id, "viewId": first_view_id, "name": "Stale",
          "expectedEditRevision": 99, "force": false
        }}
      }),
    )
    .await;
    assert_eq!(
      assert_database_conflict(&stale_view, "MIX_DATABASE_VIEW_CONFLICT")["editRevision"],
      1
    );

    let stale_view_delete = helpers::gql(
      &app,
      owner_session,
      json!({
        "query": r#"mutation($input: DeleteDatabaseViewInput!) {
          deleteDatabaseView(input: $input)
        }"#,
        "variables": { "input": {
          "databaseId": database_id, "viewId": second_view_id,
          "expectedEditRevision": 99, "force": false
        }}
      }),
    )
    .await;
    assert_eq!(
      assert_database_conflict(&stale_view_delete, "MIX_DATABASE_VIEW_CONFLICT")["editRevision"],
      1
    );

    let stale_field_order = helpers::gql(
      &app,
      owner_session,
      json!({
        "query": r#"mutation($input: ReorderDatabaseFieldsInput!) {
          reorderDatabaseFields(input: $input) { id editRevision }
        }"#,
        "variables": { "input": {
          "databaseId": database_id,
          "fieldIds": [field_id, title_field_id],
          "expectedEditRevisions": [
            { "fieldId": title_field_id, "expectedEditRevision": 1 },
            { "fieldId": field_id, "expectedEditRevision": 99 }
          ],
          "force": false
        }}
      }),
    )
    .await;
    let latest_fields = assert_database_conflict(&stale_field_order, "MIX_DATABASE_FIELD_CONFLICT");
    assert_eq!(latest_fields["fields"].as_array().map(Vec::len), Some(2));

    let stale_view_order = helpers::gql(
      &app,
      owner_session,
      json!({
        "query": r#"mutation($input: ReorderDatabaseViewsInput!) {
          reorderDatabaseViews(input: $input) { id editRevision }
        }"#,
        "variables": { "input": {
          "databaseId": database_id,
          "viewIds": [second_view_id, first_view_id],
          "expectedEditRevisions": [
            { "viewId": first_view_id, "expectedEditRevision": 1 },
            { "viewId": second_view_id, "expectedEditRevision": 99 }
          ],
          "force": false
        }}
      }),
    )
    .await;
    let latest_views = assert_database_conflict(&stale_view_order, "MIX_DATABASE_VIEW_CONFLICT");
    assert_eq!(latest_views["views"].as_array().map(Vec::len), Some(2));

    let stale_bulk = helpers::gql(
      &app,
      owner_session,
      json!({
        "query": r#"mutation($input: BulkSetDatabaseCellValueInput!) {
          bulkSetDatabaseCellValue(input: $input) { total transactionCommitted }
        }"#,
        "variables": { "input": {
          "databaseId": database_id, "fieldId": field_id,
          "rows": [{ "rowId": row_id, "value": { "text": "Stale" }, "expectedEditRevision": 1 }],
          "force": false
        }}
      }),
    )
    .await;
    let latest_bulk = assert_database_conflict(&stale_bulk, "MIX_DATABASE_BULK_CONFLICT");
    assert_eq!(latest_bulk["conflicts"].as_array().map(Vec::len), Some(1));

    helpers::cleanup_workspaces(&pool, &[workspace_id]).await;
    helpers::cleanup_users(&pool, &[owner_id]).await;
  });
}
