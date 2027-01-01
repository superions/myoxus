// SPDX-License-Identifier: AGPL-3.0-or-later
//! Invariant test for zero-bloat system PDF template metadata reconciliation
//! and in-memory catalog materialisation (`UT10-02` / `P-PDF-TPL-06-07`).
//!
//! `inv_reg03_seed_templates_are_present_after_migration` verifies:
//! 1. Reconciling from a clean slate inserts all 7 lightweight `pdf_templates`
//!    metadata rows and writes **0** rows to `pdf_template_files` and **0** blobs.
//! 2. Existing workspace default assignments are repaired and new workspaces
//!    receive the default assignment via the DB trigger.
//! 3. Every system template loads byte-exact manifest & files via
//!    `PgPdfTemplateRegistry` directly from the in-memory `CapturedPdfCatalog`
//!    (even with a completely empty blob store).
//! 4. Repeated reconciliation is idempotent (`0` changes).
//! 5. Legacy `pdf_template_files` rows on a system row (`created_by IS NULL`)
//!    are cleanly purged back to `0` on startup reconciliation.
//! 6. Downgrades and Admin-owned reserved-slug overrides are preserved untouched.
//! 7. Deterministic `.zip` export produces byte-identical re-uploadable bundles
//!    for system templates without DB/blob reads.

use futures_util::FutureExt;
use sqlx::postgres::PgConnectOptions;
use std::path::Path;
use std::str::FromStr;
use std::sync::Arc;

use opendal::Operator;
use opendal::services::Memory;
use sqlx::PgPool;
use uuid::Uuid;

use myoxus_application::feature_bundle::CapturedPdfCatalog;
use myoxus_domain::entities::PdfTemplateFile;
use myoxus_domain::repositories::PdfTemplateRepository;
use myoxus_infrastructure::feature_bundles::capture_shipped_feature_source_set;
use myoxus_infrastructure::pdf_export::{
  PdfBlobStore, PgPdfTemplateRegistry, PgPdfTemplateRepository, SYSTEM_TEMPLATE_SLUGS,
  ensure_default_pdf_template_assignments, export_pdf_template_zip, reconcile_system_pdf_templates, system_template_id,
  verify_active_pdf_template_engines,
};
use myoxus_pdf_export::template_v2::PdfTemplateRegistry;

const REQUIRED_BUNDLE_FILES: &[&str] = &["main.typ", "preamble.typ", "theme.typ", "i18n/en.json", "i18n/de.json"];

fn load_system_catalog() -> Arc<CapturedPdfCatalog> {
  capture_shipped_feature_source_set(&Path::new(env!("CARGO_MANIFEST_DIR")).join("../../templates"))
    .expect("capture shipped Feature source set")
    .resolved
    .pdf_catalog
    .expect("shipped system PDF catalog")
}

async fn setup_pool() -> PgPool {
  let database_url =
    std::env::var("TEST_DATABASE_URL").expect("TEST_DATABASE_URL must be set for pdf_template_seeding tests");
  let options = PgConnectOptions::from_str(&database_url).expect("test database URL");
  assert_eq!(options.get_database(), Some("myoxus_test"));
  assert_eq!(options.get_port(), 5434, "seeding tests require the isolated stack");
  let pool = PgPool::connect(&database_url)
    .await
    .expect("postgres must be reachable");
  myoxus_infrastructure::migrations::run(&pool)
    .await
    .expect("migrations must succeed");
  pool
}

async fn wipe_system_templates(pool: &PgPool) {
  sqlx::query("DELETE FROM pdf_workspace_template_assignments WHERE template_id = ANY($1)")
    .bind(
      SYSTEM_TEMPLATE_SLUGS
        .iter()
        .map(|slug| system_template_id(slug))
        .collect::<Vec<_>>(),
    )
    .execute(pool)
    .await
    .expect("pre-test assignment wipe must succeed");
  for slug in SYSTEM_TEMPLATE_SLUGS {
    sqlx::query("DELETE FROM pdf_templates WHERE slug = $1")
      .bind(slug)
      .execute(pool)
      .await
      .expect("pre-test wipe of system template must succeed");
  }
}

async fn count_system_file_rows(pool: &PgPool) -> i64 {
  sqlx::query_scalar(
    "SELECT count(*) FROM pdf_template_files f JOIN pdf_templates t ON t.id = f.template_id WHERE t.created_by IS NULL",
  )
  .fetch_one(pool)
  .await
  .expect("count system pdf_template_files rows")
}

#[tokio::test]
async fn inv_reg03_seed_templates_are_present_after_migration() {
  let pool = setup_pool().await;
  wipe_system_templates(&pool).await;

  let owner_id: Uuid = sqlx::query_scalar("INSERT INTO users (email, name) VALUES ($1, 'PDF seed owner') RETURNING id")
    .bind(format!("pdf-seed-owner-{}@example.com", Uuid::new_v4().simple()))
    .fetch_one(&pool)
    .await
    .expect("create PDF seed owner");

  let result = std::panic::AssertUnwindSafe(async {
    let existing_workspace_id: Uuid = sqlx::query_scalar(
      "INSERT INTO workspaces (owner_user_id, created_by_user_id, name) VALUES ($1, $1, 'PDF pre-seed workspace') RETURNING id",
    )
    .bind(owner_id)
    .fetch_one(&pool)
    .await
    .expect("create pre-seed workspace");

    let system_catalog = load_system_catalog();
    let blob_store = Arc::new(PdfBlobStore::new(Operator::new(Memory::default()).expect("memory op")));
    let tpl_repo: Arc<dyn PdfTemplateRepository> = Arc::new(PgPdfTemplateRepository::new(pool.clone()));

    // ── Step 1: initial reconciliation seeds 7 metadata rows, 0 file rows ────
    let inserted = reconcile_system_pdf_templates(tpl_repo.clone(), &pool, &system_catalog)
      .await
      .expect("first reconcile pass must succeed");
    assert_eq!(inserted, SYSTEM_TEMPLATE_SLUGS.len());
    assert_eq!(
      count_system_file_rows(&pool).await,
      0,
      "system templates must store 0 rows in pdf_template_files"
    );

    // ── Step 2: workspace default repair and creation trigger ────────────────
    ensure_default_pdf_template_assignments(&pool)
      .await
      .expect("repair existing test inventory");
    sqlx::query("DELETE FROM pdf_workspace_template_assignments WHERE workspace_id = $1")
      .bind(existing_workspace_id)
      .execute(&pool)
      .await
      .expect("prepare owned repair case");
    assert_eq!(
      ensure_default_pdf_template_assignments(&pool)
        .await
        .expect("repair existing workspace assignment"),
      1
    );
    assert_eq!(
      ensure_default_pdf_template_assignments(&pool)
        .await
        .expect("repeat workspace assignment repair"),
      0
    );

    let new_workspace_id: Uuid = sqlx::query_scalar(
      "INSERT INTO workspaces (owner_user_id, created_by_user_id, name) VALUES ($1, $1, 'PDF post-seed workspace') RETURNING id",
    )
    .bind(owner_id)
    .fetch_one(&pool)
    .await
    .expect("create post-seed workspace");
    let triggered_assignment: (Uuid, bool) =
      sqlx::query_as("SELECT template_id, is_default FROM pdf_workspace_template_assignments WHERE workspace_id = $1")
        .bind(new_workspace_id)
        .fetch_one(&pool)
        .await
        .expect("triggered default assignment must exist");
    assert_eq!(triggered_assignment, (system_template_id("default"), true));

    // ── Step 3: registry serves system templates from RAM (empty blob store) ─
    let registry = PgPdfTemplateRegistry::new(pool.clone(), tpl_repo.clone(), blob_store.clone())
      .with_system_catalog(system_catalog.clone());
    for slug in SYSTEM_TEMPLATE_SLUGS {
      let id = system_template_id(slug);
      let loaded = registry
        .load(id)
        .await
        .unwrap_or_else(|err| panic!("system template `{slug}` ({id}) must load from RAM catalog: {err}"));
      assert_eq!(loaded.slug, *slug);
      assert_eq!(loaded.manifest.id, *slug);
      assert_eq!(loaded.files.len(), loaded.manifest.assets.len());
      for required in REQUIRED_BUNDLE_FILES {
        assert!(!loaded.files[*required].is_empty());
      }
      // Deterministic ZIP export succeeds without any blob reads.
      let row = tpl_repo.get_by_id(id).await.unwrap().unwrap();
      let zip_a = export_pdf_template_zip(&pool, &row, Some(&system_catalog), |_| async {
        panic!("system template export must not read blob store")
      })
      .await
      .expect("export system PDF template zip");
      let zip_b = export_pdf_template_zip(&pool, &row, Some(&system_catalog), |_| async {
        panic!("system template export must not read blob store")
      })
      .await
      .expect("repeat export system PDF template zip");
      assert_eq!(zip_a.bytes, zip_b.bytes);
      assert_eq!(zip_a.file_count, loaded.files.len() + 1);
    }

    // ── Step 4: idempotency ──────────────────────────────────────────────────
    assert_eq!(
      reconcile_system_pdf_templates(tpl_repo.clone(), &pool, &system_catalog)
        .await
        .expect("second reconcile must be a no-op"),
      0
    );

    // ── Step 5: legacy system pdf_template_files rows are purged cleanly ─────
    let default_id = system_template_id("default");
    sqlx::query(
      "INSERT INTO pdf_template_files (template_id, file_path, blob_key, content_hash) VALUES ($1, 'preamble.typ', 'legacy/key', 'stale')",
    )
    .bind(default_id)
    .execute(&pool)
    .await
    .expect("inject legacy system pdf_template_files row");
    assert_eq!(count_system_file_rows(&pool).await, 1);

    let reconciled = reconcile_system_pdf_templates(tpl_repo.clone(), &pool, &system_catalog)
      .await
      .expect("reconcile must purge legacy system file rows");
    assert_eq!(reconciled, 1);
    assert_eq!(count_system_file_rows(&pool).await, 0);
    assert_eq!(
      reconcile_system_pdf_templates(tpl_repo.clone(), &pool, &system_catalog)
        .await
        .expect("post-purge reconcile must be idempotent"),
      0
    );

    // ── Step 6: metadata drift reconciles; newer version refuses downgrade ───
    let documentation_id = system_template_id("myoxus-doc");
    assert_eq!(documentation_id, uuid::uuid!("9359aaf5-be1f-5817-92e4-12b4cb79b354"));
    sqlx::query("UPDATE pdf_templates SET version = '0.9.0' WHERE id = $1")
      .bind(documentation_id)
      .execute(&pool)
      .await
      .expect("simulate older system version");
    assert_eq!(
      reconcile_system_pdf_templates(tpl_repo.clone(), &pool, &system_catalog)
        .await
        .expect("reconcile older metadata"),
      1
    );
    assert_eq!(
      tpl_repo.get_by_id(documentation_id).await.unwrap().unwrap().version,
      system_catalog.get("myoxus-doc").unwrap().manifest.version
    );

    sqlx::query("UPDATE pdf_templates SET version = '9.0.0' WHERE id = $1")
      .bind(default_id)
      .execute(&pool)
      .await
      .expect("simulate newer system template during rolling upgrade");
    assert_eq!(
      reconcile_system_pdf_templates(tpl_repo.clone(), &pool, &system_catalog)
        .await
        .expect("older release must not downgrade newer stored version"),
      0
    );
    assert_eq!(tpl_repo.get_by_id(default_id).await.unwrap().unwrap().version, "9.0.0");

    // ── Step 7: Admin-owned override on a reserved slug is preserved ─────────
    sqlx::query("DELETE FROM pdf_workspace_template_assignments WHERE template_id = $1")
      .bind(documentation_id)
      .execute(&pool)
      .await
      .unwrap();
    let doc_row = tpl_repo.get_by_id(documentation_id).await.unwrap().unwrap();
    sqlx::query("DELETE FROM pdf_templates WHERE id = $1")
      .bind(documentation_id)
      .execute(&pool)
      .await
      .unwrap();
    let admin_id = Uuid::new_v4();
    let mut admin_row = doc_row;
    admin_row.id = admin_id;
    admin_row.created_by = Some(owner_id);
    admin_row.name = "Administrator documentation".into();
    let doc_bundle = system_catalog.get("myoxus-doc").unwrap();
    let mut admin_files = Vec::new();
    for (path, bytes) in &doc_bundle.files {
      let (blob_key, sha) = blob_store
        .put_template_file(admin_id, path, bytes)
        .await
        .expect("put custom admin file");
      admin_files.push(PdfTemplateFile {
        template_id: admin_id,
        file_path: path.clone(),
        blob_key,
        content_hash: sha,
      });
    }
    tpl_repo
      .create(&admin_row, &admin_files, None)
      .await
      .expect("create admin override on reserved slug");
    assert_eq!(
      reconcile_system_pdf_templates(tpl_repo.clone(), &pool, &system_catalog)
        .await
        .expect("preserve admin ownership on reserved slug"),
      0
    );
    let preserved = tpl_repo.get_by_slug("myoxus-doc").await.unwrap().unwrap();
    assert_eq!(preserved.id, admin_id);
    assert_eq!(preserved.created_by, Some(owner_id));
    assert_eq!(preserved.name, "Administrator documentation");
    assert_eq!(registry.load(admin_id).await.unwrap().files.len(), doc_bundle.files.len());
    let report = verify_active_pdf_template_engines(&pool)
      .await
      .expect("protected Admin-owned reserved slug must pass readiness");
    assert!(report.incompatible_admin_templates.is_empty());
  })
  .catch_unwind()
  .await;

  sqlx::query("DELETE FROM workspaces WHERE owner_user_id = $1")
    .bind(owner_id)
    .execute(&pool)
    .await
    .expect("cleanup owned workspaces");
  wipe_system_templates(&pool).await;
  sqlx::query("DELETE FROM users WHERE id = $1")
    .bind(owner_id)
    .execute(&pool)
    .await
    .expect("cleanup owner");
  if let Err(panic) = result {
    std::panic::resume_unwind(panic);
  }
}
