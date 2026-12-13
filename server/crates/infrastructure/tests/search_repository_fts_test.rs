//! Integration tests for the PostgreSQL FTS search repository (index, query, rank).
use chrono::Utc;
use sqlx::PgPool;
use uuid::Uuid;

use myoxus_domain::entities::SearchDocument;
use myoxus_domain::repositories::{PageRequest, SearchPageRequest, SearchRepository, SearchSortBy, SortDirection};
use myoxus_domain::workspace_tags::{WorkspaceTagColorRole, WorkspaceTagSearchProjection};
use myoxus_infrastructure::search::{SqlxSearchRepository, hybrid_search};

async fn setup_pool() -> PgPool {
  let database_url = std::env::var("TEST_DATABASE_URL")
    .or_else(|_| std::env::var("DATABASE_URL"))
    .unwrap_or_else(|_| "postgres://myoxus_test:myoxus_test@localhost:5434/myoxus_test".to_string());
  let pool = PgPool::connect(&database_url)
    .await
    .expect("postgres must be reachable for search repository tests");
  myoxus_infrastructure::migrations::run(&pool)
    .await
    .expect("migrations must succeed");
  pool
}

async fn seed_workspace(pool: &PgPool) -> (Uuid, Uuid) {
  let user_id = Uuid::new_v4();
  let workspace_id = Uuid::new_v4();

  sqlx::query("INSERT INTO users (id, email, name, status) VALUES ($1, $2, $3, 'active')")
    .bind(user_id)
    .bind(format!("search-repo-{user_id}@example.test"))
    .bind("Search Repo User")
    .execute(pool)
    .await
    .expect("seed user");

  sqlx::query("INSERT INTO workspaces (id, owner_user_id, name) VALUES ($1, $2, $3)")
    .bind(workspace_id)
    .bind(user_id)
    .bind("Search Repo Workspace")
    .execute(pool)
    .await
    .expect("seed workspace");

  (workspace_id, user_id)
}

async fn seed_doc(pool: &PgPool, workspace_id: Uuid, user_id: Uuid, title: &str) -> Uuid {
  let doc_id = Uuid::new_v4();

  sqlx::query(
        "INSERT INTO docs (id, workspace_id, title, is_workspace_root, created_by, updated_by) VALUES ($1, $2, $3, false, $4, $4)",
    )
    .bind(doc_id)
    .bind(workspace_id)
    .bind(title)
    .bind(user_id)
    .execute(pool)
    .await
    .expect("seed doc");

  doc_id
}

async fn seed_doc_with_external_id(
  pool: &PgPool,
  workspace_id: Uuid,
  user_id: Uuid,
  title: &str,
  external_id: &str,
) -> Uuid {
  let doc_id = Uuid::new_v4();

  sqlx::query(
    "INSERT INTO docs (id, workspace_id, external_id, title, is_workspace_root, created_by, updated_by) VALUES ($1, $2, $3, $4, false, $5, $5)",
  )
  .bind(doc_id)
  .bind(workspace_id)
  .bind(external_id)
  .bind(title)
  .bind(user_id)
  .execute(pool)
  .await
  .expect("seed doc with external_id");

  doc_id
}

async fn mark_doc_template(pool: &PgPool, doc_id: Uuid, metadata_json: Option<&str>) {
  let mut tx = pool.begin().await.expect("begin template mark tx");
  sqlx::query("UPDATE docs SET doc_kind = 'template' WHERE id = $1")
    .bind(doc_id)
    .execute(&mut *tx)
    .await
    .expect("set doc_kind template");
  if let Some(metadata) = metadata_json {
    sqlx::query(
      "INSERT INTO document_template_state (doc_id, state, source, metadata) VALUES ($1, 'managed', 'workspace', $2::jsonb)",
    )
    .bind(doc_id)
    .bind(metadata)
    .execute(&mut *tx)
    .await
    .expect("mark template state with metadata");
  } else {
    sqlx::query("INSERT INTO document_template_state (doc_id, state, source) VALUES ($1, 'managed', 'workspace')")
      .bind(doc_id)
      .execute(&mut *tx)
      .await
      .expect("mark template state");
  }
  tx.commit().await.expect("commit template mark tx");
}

#[tokio::test]
async fn search_docs_are_workspace_scoped_and_ranked() {
  let pool = setup_pool().await;
  let repo = SqlxSearchRepository::new(pool.clone());

  let (workspace_a, user_a) = seed_workspace(&pool).await;
  let doc_a1 = seed_doc(&pool, workspace_a, user_a, "Rust Deep Dive").await;
  let doc_a2 = seed_doc(&pool, workspace_a, user_a, "Rust Notes").await;
  let doc_trashed = seed_doc(&pool, workspace_a, user_a, "Rust Trashed").await;
  let doc_unindexed = seed_doc(&pool, workspace_a, user_a, "Urlaubsantrag 2026").await;
  let doc_template = seed_doc(&pool, workspace_a, user_a, "Rust Vorlage").await;
  let doc_building_block = seed_doc(&pool, workspace_a, user_a, "Rust Baustein").await;
  mark_doc_template(&pool, doc_template, None).await;
  mark_doc_template(&pool, doc_building_block, Some("{\"category\":\"building-blocks\"}")).await;
  let doc_internal =
    seed_doc_with_external_id(&pool, workspace_a, user_a, "Rust Internal", "db$internal$folders").await;
  let (workspace_b, user_b) = seed_workspace(&pool).await;
  let doc_b1 = seed_doc(&pool, workspace_b, user_b, "Foreign").await;

  repo
    .upsert_search_doc(&SearchDocument {
      workspace_id: workspace_a,
      doc_id: doc_a1,
      title: "Rust Deep Dive".to_string(),
      plain_text: "rust rust rust rust rust ranking signals".to_string(),
      workspace_tags: Vec::new(),
      search_vector: None,
      updated_at: Utc::now(),
    })
    .await
    .expect("upsert doc a1");

  repo
    .upsert_search_doc(&SearchDocument {
      workspace_id: workspace_a,
      doc_id: doc_a2,
      title: "Rust Notes".to_string(),
      plain_text: "rust ranking notes and snippets".to_string(),
      workspace_tags: vec![WorkspaceTagSearchProjection {
        id: Uuid::new_v4(),
        name: "Release Ready".to_string(),
        slug: "release-ready".to_string(),
        color_role: WorkspaceTagColorRole::Green,
      }],
      search_vector: None,
      updated_at: Utc::now(),
    })
    .await
    .expect("upsert doc a2");

  repo
    .upsert_search_doc(&SearchDocument {
      workspace_id: workspace_a,
      doc_id: doc_trashed,
      title: "Rust Trashed".to_string(),
      plain_text: "rust trashed stale index row".to_string(),
      workspace_tags: Vec::new(),
      search_vector: None,
      updated_at: Utc::now(),
    })
    .await
    .expect("upsert trashed doc before soft delete");
  sqlx::query("UPDATE docs SET deleted_at = now() WHERE id = $1")
    .bind(doc_trashed)
    .execute(&pool)
    .await
    .expect("soft delete doc");

  assert!(
    repo
      .upsert_search_doc(&SearchDocument {
        workspace_id: workspace_a,
        doc_id: doc_internal,
        title: "Rust Internal".to_string(),
        plain_text: "rust internal folders".to_string(),
        workspace_tags: Vec::new(),
        search_vector: None,
        updated_at: Utc::now(),
      })
      .await
      .is_err(),
    "write_search_doc must reject internal db$ CRDT docs"
  );
  // Seed a pre-existing legacy internal row directly to prove search_docs excludes it too.
  sqlx::query(
    "INSERT INTO search_content (workspace_id, doc_id, title, plain_text, workspace_tags, search_vector, updated_at)
     VALUES ($1, $2, 'Rust Internal', 'rust internal folders', '[]'::jsonb, to_tsvector('simple', 'rust internal folders'), now())",
  )
  .bind(workspace_a)
  .bind(doc_internal)
  .execute(&pool)
  .await
  .expect("seed legacy internal search_content row");

  for (doc_id, title, body) in [
    (doc_template, "Rust Vorlage", "rust template boilerplate signals"),
    (
      doc_building_block,
      "Rust Baustein",
      "rust building block reusable snippet",
    ),
  ] {
    assert!(
      repo
        .upsert_search_doc(&SearchDocument {
          workspace_id: workspace_a,
          doc_id,
          title: title.to_string(),
          plain_text: body.to_string(),
          workspace_tags: Vec::new(),
          search_vector: None,
          updated_at: Utc::now(),
        })
        .await
        .is_err(),
      "write_search_doc must reject non-searchable template docs"
    );
    // Seed a pre-existing stale search_content row to prove read-side search excludes it too.
    sqlx::query(
      "INSERT INTO search_content (workspace_id, doc_id, title, plain_text, workspace_tags, search_vector, updated_at)
       VALUES ($1, $2, $3, $4, '[]'::jsonb, to_tsvector('simple', $3 || ' ' || $4), now())",
    )
    .bind(workspace_a)
    .bind(doc_id)
    .bind(title)
    .bind(body)
    .execute(&pool)
    .await
    .expect("seed stale template search_content row");
  }

  repo
    .upsert_search_doc(&SearchDocument {
      workspace_id: workspace_b,
      doc_id: doc_b1,
      title: "Foreign".to_string(),
      plain_text: "rust rust rust ranking signals".to_string(),
      workspace_tags: Vec::new(),
      search_vector: None,
      updated_at: Utc::now(),
    })
    .await
    .expect("upsert doc b1");

  let results = repo
    .search_docs(SearchPageRequest {
      query: "rust".to_string(),
      language: Some("en-US".to_string()),
      sort_by: SearchSortBy::Relevance,
      sort_direction: SortDirection::Desc,
      workspace_id: workspace_a,
      page: PageRequest { limit: 10, offset: 0 },
    })
    .await
    .expect("search docs");

  assert_eq!(results.len(), 2, "only ordinary docs in workspace A should be visible");
  assert_eq!(results[0].doc_id, doc_a1, "higher relevance doc must rank first");
  assert_eq!(results[1].doc_id, doc_a2);
  assert!(results.iter().all(|d| d.workspace_id == workspace_a));

  let field_results = repo
    .search_docs_in_field(
      workspace_a,
      "plainText",
      "rust",
      Some("en-US"),
      PageRequest { limit: 10, offset: 0 },
    )
    .await
    .expect("field search must exclude templates and building blocks");
  let field_ids: Vec<Uuid> = field_results.iter().map(|d| d.doc_id).collect();
  assert!(!field_ids.contains(&doc_template), "template leaked into field search");
  assert!(
    !field_ids.contains(&doc_building_block),
    "building block leaked into field search"
  );

  let listed_ids = repo
    .list_doc_ids_in_workspace(workspace_a, 100)
    .await
    .expect("list_doc_ids_in_workspace");
  assert!(!listed_ids.contains(&doc_template));
  assert!(!listed_ids.contains(&doc_building_block));

  let exists_ids = repo
    .list_doc_ids_with_field_exists(workspace_a, "plainText")
    .await
    .expect("list_doc_ids_with_field_exists");
  assert!(!exists_ids.contains(&doc_template));
  assert!(!exists_ids.contains(&doc_building_block));

  let mention_results = repo
    .search_plain_text_any_terms(workspace_a, doc_a1, &["rust".to_string()], 20)
    .await
    .expect("search_plain_text_any_terms");
  let mention_ids: Vec<Uuid> = mention_results.iter().map(|d| d.doc_id).collect();
  assert!(!mention_ids.contains(&doc_template));
  assert!(!mention_ids.contains(&doc_building_block));

  let tag_results = repo
    .search_docs(SearchPageRequest {
      query: "release-ready".to_string(),
      language: Some("en-US".to_string()),
      sort_by: SearchSortBy::Relevance,
      sort_direction: SortDirection::Desc,
      workspace_id: workspace_a,
      page: PageRequest { limit: 10, offset: 0 },
    })
    .await
    .expect("search by canonical workspace tag slug");
  assert_eq!(tag_results.len(), 1);
  assert_eq!(tag_results[0].doc_id, doc_a2);
  assert_eq!(tag_results[0].workspace_tags[0].name, "Release Ready");
  assert_eq!(tag_results[0].workspace_tags[0].slug, "release-ready");
  assert_eq!(
    tag_results[0].workspace_tags[0].color_role,
    WorkspaceTagColorRole::Green
  );

  let compound_unindexed = repo
    .search_docs(SearchPageRequest {
      query: "Urlaub 2026".to_string(),
      language: Some("de-DE".to_string()),
      sort_by: SearchSortBy::Relevance,
      sort_direction: SortDirection::Desc,
      workspace_id: workspace_a,
      page: PageRequest { limit: 10, offset: 0 },
    })
    .await
    .expect("search unindexed live doc with multi-word partial tokens");
  assert_eq!(
    compound_unindexed.iter().map(|d| d.doc_id).collect::<Vec<_>>(),
    vec![doc_unindexed],
    "unindexed live doc must match multi-word compound substring query"
  );

  let empty = repo
    .search_docs(SearchPageRequest {
      query: "   ".to_string(),
      language: Some("de-DE".to_string()),
      sort_by: SearchSortBy::Relevance,
      sort_direction: SortDirection::Desc,
      workspace_id: workspace_a,
      page: PageRequest { limit: 10, offset: 0 },
    })
    .await
    .expect("empty query should not fail");
  assert!(empty.is_empty());

  // Reconcile stale search_content via the partial ineligible-docs + doc_id
  // indexes: trashed and internal db$ rows must be removed while active rows
  // remain indexed.
  let reconciled = myoxus_application::search::SearchStore::reconcile_stale_search_content_batch(&repo, 100)
    .await
    .expect("reconcile stale search_content batch");
  assert!(
    reconciled.removed >= 2,
    "reconciliation must remove stale trashed and internal rows"
  );
  let remaining: Vec<Uuid> =
    sqlx::query_scalar("SELECT doc_id FROM search_content WHERE doc_id = ANY($1) ORDER BY doc_id")
      .bind(&[doc_a1, doc_a2, doc_trashed, doc_internal, doc_b1][..])
      .fetch_all(&pool)
      .await
      .expect("query remaining search_content rows");
  assert!(remaining.contains(&doc_a1) && remaining.contains(&doc_a2) && remaining.contains(&doc_b1));
  assert!(!remaining.contains(&doc_trashed));
  assert!(!remaining.contains(&doc_internal));

  // Scoped cleanup — only remove data this test created
  for &doc_id in &[
    doc_a1,
    doc_a2,
    doc_trashed,
    doc_unindexed,
    doc_template,
    doc_building_block,
    doc_internal,
    doc_b1,
  ] {
    sqlx::query("DELETE FROM search_content WHERE doc_id = $1")
      .bind(doc_id)
      .execute(&pool)
      .await
      .ok();
    sqlx::query("DELETE FROM docs WHERE id = $1")
      .bind(doc_id)
      .execute(&pool)
      .await
      .ok();
  }
  for &(ws, u) in &[(workspace_a, user_a), (workspace_b, user_b)] {
    sqlx::query("DELETE FROM workspaces WHERE id = $1")
      .bind(ws)
      .execute(&pool)
      .await
      .ok();
    sqlx::query("DELETE FROM users WHERE id = $1")
      .bind(u)
      .execute(&pool)
      .await
      .ok();
  }
}

#[tokio::test]
async fn hybrid_search_fuses_fts_only_embedding_only_and_combined_results() {
  let pool = setup_pool().await;
  let repo = SqlxSearchRepository::new(pool.clone());
  let (workspace_id, user_id) = seed_workspace(&pool).await;
  let fts_only = seed_doc(&pool, workspace_id, user_id, "Orchid handbook").await;
  let embedding_only = seed_doc(&pool, workspace_id, user_id, "Vector handbook").await;
  let combined = seed_doc(&pool, workspace_id, user_id, "Orchid vector handbook").await;
  let legacy = seed_doc(&pool, workspace_id, user_id, "Legacy vector source").await;
  let system = seed_doc_with_external_id(
    &pool,
    workspace_id,
    user_id,
    "Reserved source",
    "userdata$hybrid-fixture",
  )
  .await;
  let template_block = seed_doc(&pool, workspace_id, user_id, "Orchid Baustein").await;
  mark_doc_template(&pool, template_block, Some("{\"category\":\"building-blocks\"}")).await;

  for (doc_id, title, body) in [
    (fts_only, "Orchid handbook", "orchid lexical signal"),
    (embedding_only, "Vector handbook", "semantic-only body"),
    (combined, "Orchid vector handbook", "orchid combined signal"),
  ] {
    repo
      .upsert_search_doc(&SearchDocument {
        workspace_id,
        doc_id,
        title: title.to_string(),
        plain_text: body.to_string(),
        workspace_tags: Vec::new(),
        search_vector: None,
        updated_at: Utc::now(),
      })
      .await
      .expect("upsert hybrid search content");
  }
  assert!(
    repo
      .upsert_search_doc(&SearchDocument {
        workspace_id,
        doc_id: template_block,
        title: "Orchid Baustein".to_string(),
        plain_text: "orchid reusable building block".to_string(),
        workspace_tags: Vec::new(),
        search_vector: None,
        updated_at: Utc::now(),
      })
      .await
      .is_err(),
    "write_search_doc must reject template_block"
  );
  // Seed a stale search_content row directly to prove hybrid search excludes templates at read time.
  sqlx::query(
    "INSERT INTO search_content (workspace_id, doc_id, title, plain_text, workspace_tags, search_vector, updated_at)
     VALUES ($1, $2, 'Orchid Baustein', 'orchid reusable building block', '[]'::jsonb,
             to_tsvector('simple', 'Orchid Baustein orchid reusable building block'), now())",
  )
  .bind(workspace_id)
  .bind(template_block)
  .execute(&pool)
  .await
  .expect("seed stale template_block search_content row");

  let query_embedding = {
    let mut values = vec![0.0_f32; 768];
    values[0] = 1.0;
    values
  };
  let vector_literal = format!(
    "[{}]",
    query_embedding.iter().map(f32::to_string).collect::<Vec<_>>().join(",")
  );
  for (doc_id, chunk_index, chunk_text) in [
    (embedding_only, 0, "embedding-only chunk"),
    (embedding_only, 1, "second chunk of the same document"),
    (combined, 0, "combined chunk"),
    (system, 0, "reserved CRDT state"),
    (template_block, 0, "orchid building block chunk"),
  ] {
    sqlx::query(
      "INSERT INTO copilot_embeddings
          (workspace_id, source_type, source_id, chunk_index, chunk_text, embedding, model)
        VALUES ($1, 'doc', $2, $5, $3, $4::vector, 'fixture-search-model')",
    )
    .bind(workspace_id)
    .bind(doc_id.to_string())
    .bind(chunk_text)
    .bind(&vector_literal)
    .bind(chunk_index)
    .execute(&pool)
    .await
    .expect("seed hybrid embedding");
  }

  for (model, dimensions) in [("fixture-search-model", 1536), ("legacy-search-model", 768)] {
    let values = format!("[{}]", vec!["0.1"; dimensions].join(","));
    sqlx::query("INSERT INTO copilot_embeddings(workspace_id,source_type,source_id,chunk_index,chunk_text,embedding,model) VALUES($1,'doc',$2,0,'legacy vector',$3::vector,$4)")
      .bind(workspace_id).bind(legacy.to_string()).bind(values).bind(model).execute(&pool).await.expect("seed retained legacy vectors");
  }
  let results = hybrid_search(
    &pool,
    workspace_id,
    "orchid",
    &query_embedding,
    "fixture-search-model",
    10,
    0,
  )
  .await
  .expect("hybrid search");
  let ids: Vec<_> = results.iter().map(|result| result.doc_id).collect();
  assert!(
    !ids.contains(&legacy),
    "hybrid vectors must match the query model and dimension"
  );
  assert!(
    !ids.contains(&template_block),
    "templates and building blocks must never appear in hybrid search"
  );
  assert_eq!(
    ids.len(),
    3,
    "one result per ordinary document; no reserved sources: {ids:?}"
  );
  assert_eq!(ids.first().copied(), Some(combined));
  assert!(ids.contains(&fts_only), "missing FTS-only result: {ids:?}");
  assert!(ids.contains(&embedding_only), "missing embedding-only result: {ids:?}");
  let combined_result = results
    .iter()
    .find(|result| result.doc_id == combined)
    .expect("combined result");
  let fts_result = results
    .iter()
    .find(|result| result.doc_id == fts_only)
    .expect("FTS-only result");
  let embedding_result = results
    .iter()
    .find(|result| result.doc_id == embedding_only)
    .expect("embedding-only result");
  assert!(combined_result.rrf_score > fts_result.rrf_score);
  assert!(combined_result.rrf_score > embedding_result.rrf_score);
  assert_eq!(embedding_result.chunk_text.as_deref(), Some("embedding-only chunk"));
  assert_eq!(embedding_result.title.as_deref(), Some("Vector handbook"));
  assert_eq!(fts_result.title.as_deref(), Some("Orchid handbook"));
  assert_eq!(fts_result.chunk_text.as_deref(), Some("orchid lexical signal"));

  sqlx::query("DELETE FROM copilot_embeddings WHERE workspace_id = $1")
    .bind(workspace_id)
    .execute(&pool)
    .await
    .expect("clean hybrid embeddings");
  sqlx::query("DELETE FROM search_content WHERE workspace_id = $1")
    .bind(workspace_id)
    .execute(&pool)
    .await
    .expect("clean hybrid search content");
  sqlx::query("DELETE FROM docs WHERE workspace_id = $1")
    .bind(workspace_id)
    .execute(&pool)
    .await
    .expect("clean hybrid documents");
  sqlx::query("DELETE FROM workspaces WHERE id = $1")
    .bind(workspace_id)
    .execute(&pool)
    .await
    .expect("clean hybrid workspace");
  sqlx::query("DELETE FROM users WHERE id = $1")
    .bind(user_id)
    .execute(&pool)
    .await
    .expect("clean hybrid user");
}
