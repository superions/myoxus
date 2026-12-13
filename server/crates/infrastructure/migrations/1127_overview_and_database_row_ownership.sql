-- SPDX-License-Identifier: AGPL-3.0-or-later
-- Add exclusive workspace/folder overview document ownership (`workspace_overview_documents`),
-- the persistent Stage-2 overview cutover queue (`legacy_overview_migration_queue`),
-- exclusive 1:1 `database_row` ownership on `workspace_database_rows` with deferrable FKs
-- and non-owned content cleanup trigger, `git_sync_profiles.force_full_projection`,
-- and Stage-1 SQL backfill stripping legacy `introduction` keys from `workspaces.overview_settings`.
--
-- All DDL precedes Stage-1 DML so PostgreSQL never sees pending deferred trigger
-- events on `public.docs` while installing FKs or triggers referencing `public.docs`.

-- (a) Exclusive 1:1 workspace/folder overview document bindings.
--
-- The composite FK to `docs(id, workspace_id, doc_kind)` is `ON DELETE NO ACTION`
-- and `DEFERRABLE INITIALLY DEFERRED` so:
--   1. Direct `DELETE FROM docs` on an overview document fails at commit while a
--      binding still exists (forcing explicit scope deletion / unbinding first).
--   2. Whole-workspace `DELETE FROM workspaces` cascades both `workspace_overview_documents`
--      and `docs` in the same statement without diamond-cascade OID ordering failures.
CREATE TABLE workspace_overview_documents (
  id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
  workspace_id UUID NOT NULL REFERENCES public.workspaces (id) ON DELETE CASCADE,
  folder_id TEXT NULL CHECK (folder_id IS NULL OR length(btrim(folder_id)) > 0),
  doc_id UUID NOT NULL UNIQUE,
  doc_kind TEXT NOT NULL DEFAULT 'overview' CHECK (doc_kind = 'overview'),
  folder_deleted_at TIMESTAMPTZ NULL,
  created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
  updated_at TIMESTAMPTZ NOT NULL DEFAULT now(),
  CONSTRAINT workspace_overview_documents_doc_fk
    FOREIGN KEY (doc_id, workspace_id, doc_kind)
    REFERENCES public.docs (id, workspace_id, doc_kind)
    ON DELETE NO ACTION
    ON UPDATE NO ACTION
    DEFERRABLE INITIALLY DEFERRED
);

CREATE UNIQUE INDEX uq_workspace_overview_documents_root_live
  ON public.workspace_overview_documents (workspace_id)
  WHERE folder_id IS NULL AND folder_deleted_at IS NULL;

CREATE UNIQUE INDEX uq_workspace_overview_documents_folder_live
  ON public.workspace_overview_documents (workspace_id, folder_id)
  WHERE folder_id IS NOT NULL AND folder_deleted_at IS NULL;

CREATE INDEX idx_workspace_overview_documents_folder_deleted
  ON public.workspace_overview_documents (workspace_id, folder_deleted_at)
  WHERE folder_deleted_at IS NOT NULL;

-- (b) Persistent Stage-2 queue for legacy 1:N / template / guide overview bindings
-- that must be cloned into dedicated `doc_kind = 'overview'` documents by the
-- synchronous Rust Stage-2 cutover migrator. This table is never dropped at runtime.
CREATE TABLE legacy_overview_migration_queue (
  id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
  workspace_id UUID NOT NULL REFERENCES public.workspaces (id) ON DELETE CASCADE,
  folder_id TEXT NULL CHECK (folder_id IS NULL OR length(btrim(folder_id)) > 0),
  source_doc_id UUID NOT NULL REFERENCES public.docs (id) ON DELETE CASCADE,
  must_clone BOOLEAN NOT NULL DEFAULT TRUE,
  processed_at TIMESTAMPTZ NULL,
  created_at TIMESTAMPTZ NOT NULL DEFAULT now()
);

CREATE UNIQUE INDEX uq_legacy_overview_migration_queue_root
  ON public.legacy_overview_migration_queue (workspace_id)
  WHERE folder_id IS NULL;

CREATE UNIQUE INDEX uq_legacy_overview_migration_queue_folder
  ON public.legacy_overview_migration_queue (workspace_id, folder_id)
  WHERE folder_id IS NOT NULL;

CREATE INDEX idx_legacy_overview_migration_queue_pending
  ON public.legacy_overview_migration_queue (workspace_id, id)
  WHERE processed_at IS NULL;

-- (d) Exclusive 1:1 ownership of `doc_kind = 'database_row'` documents on
-- `workspace_database_rows`, while retaining attached non-owned `content` docs.
--
-- Both `workspace_database_rows_doc_id_fkey` and `workspace_database_rows_owned_doc_fkey`
-- use `ON DELETE NO ACTION DEFERRABLE INITIALLY DEFERRED`:
--   - Whole-workspace `DELETE FROM workspaces` cascades `docs` and `workspace_databases`
--     -> `workspace_database_rows` in the same statement without diamond-cascade failures.
--   - Deleting an attached non-owned `doc_kind = 'content'` document invokes the
--     `AFTER DELETE ON public.docs WHEN (OLD.doc_kind = 'content')` trigger below,
--     which nulls `doc_id` on non-owned rows at trigger depth 2 after the `docs` row
--     is gone (matching `myoxus_database_content_guard`'s exact FK-cleanup branch).
--   - Deleting an owned `doc_kind = 'database_row'` document directly while its
--     owning row still points to it fails at commit.
ALTER TABLE public.workspace_database_rows
  ADD COLUMN owns_content_doc BOOLEAN NOT NULL DEFAULT FALSE,
  ADD COLUMN owned_doc_kind TEXT GENERATED ALWAYS AS (
    CASE WHEN owns_content_doc THEN 'database_row' ELSE NULL END
  ) STORED,
  ADD CONSTRAINT chk_workspace_database_rows_owned_requires_doc
    CHECK (NOT owns_content_doc OR doc_id IS NOT NULL),
  DROP CONSTRAINT workspace_database_rows_doc_id_fkey,
  ADD CONSTRAINT workspace_database_rows_doc_id_fkey
    FOREIGN KEY (doc_id)
    REFERENCES public.docs (id)
    ON DELETE NO ACTION
    ON UPDATE NO ACTION
    DEFERRABLE INITIALLY DEFERRED,
  ADD CONSTRAINT workspace_database_rows_owned_doc_fkey
    FOREIGN KEY (doc_id, owned_doc_kind)
    REFERENCES public.docs (id, doc_kind)
    ON DELETE NO ACTION
    ON UPDATE NO ACTION
    DEFERRABLE INITIALLY DEFERRED;

CREATE UNIQUE INDEX uq_workspace_database_rows_owned_doc
  ON public.workspace_database_rows (doc_id)
  WHERE owns_content_doc;

CREATE FUNCTION public.docs_clear_attached_database_rows_on_delete() RETURNS trigger
LANGUAGE plpgsql AS $$
BEGIN
  -- Clear only attached non-owned rows (`NOT owns_content_doc`). Running AFTER
  -- DELETE guarantees `NOT EXISTS(SELECT 1 FROM docs WHERE id = OLD.id)` holds
  -- inside `myoxus_database_content_guard` at `pg_trigger_depth() > 1`, while
  -- owned `database_row` bindings remain protected by the deferred FKs.
  UPDATE public.workspace_database_rows
  SET doc_id = NULL
  WHERE doc_id = OLD.id
    AND NOT owns_content_doc;
  RETURN NULL;
END;
$$;

CREATE TRIGGER trg_docs_clear_attached_database_rows_on_delete
  AFTER DELETE ON public.docs
  FOR EACH ROW
  WHEN (OLD.doc_kind = 'content')
  EXECUTE FUNCTION public.docs_clear_attached_database_rows_on_delete();

-- (e) Single-wave Git-Sync full-projection flag (consumed in DKO-08).
ALTER TABLE public.git_sync_profiles
  ADD COLUMN force_full_projection BOOLEAN NOT NULL DEFAULT FALSE;

-- (c) Stage-1 SQL backfill of legacy `workspaces.overview_settings` introductions.
-- Match by `d.external_id = intro->>'resourceId' OR d.id::text = intro->>'resourceId'`
-- within the same workspace for live non-system documents:
--   - Unambiguous 1:1 `content` bindings migrate in place to `doc_kind = 'overview'`
--     and receive a live `workspace_overview_documents` binding.
--   - 1:N shared bindings or non-`content` targets (`template`, `guide`, etc.) are
--     queued in `legacy_overview_migration_queue` with `must_clone = true`.
--   - All `introduction` keys are stripped from `workspaces.overview_settings` JSONB
--     inside SQL so `WorkspaceOverviewSettings` (`#[serde(deny_unknown_fields)]`)
--     never fails deserialization after cutover.
WITH raw_bindings AS (
  SELECT
    w.id AS workspace_id,
    NULL::text AS folder_id,
    btrim(w.overview_settings -> 'introduction' ->> 'resourceId') AS resource_id
  FROM public.workspaces w
  WHERE jsonb_typeof(w.overview_settings -> 'introduction') = 'object'
    AND NULLIF(btrim(w.overview_settings -> 'introduction' ->> 'resourceId'), '') IS NOT NULL
  UNION ALL
  SELECT
    w.id AS workspace_id,
    f.key AS folder_id,
    btrim(f.value -> 'introduction' ->> 'resourceId') AS resource_id
  FROM public.workspaces w
  CROSS JOIN LATERAL jsonb_each(
    CASE
      WHEN jsonb_typeof(w.overview_settings -> 'folders') = 'object'
        THEN w.overview_settings -> 'folders'
      ELSE '{}'::jsonb
    END
  ) AS f(key, value)
  WHERE length(btrim(f.key)) > 0
    AND jsonb_typeof(f.value) = 'object'
    AND jsonb_typeof(f.value -> 'introduction') = 'object'
    AND NULLIF(btrim(f.value -> 'introduction' ->> 'resourceId'), '') IS NOT NULL
),
matched_bindings AS (
  SELECT DISTINCT ON (rb.workspace_id, rb.folder_id)
    rb.workspace_id,
    rb.folder_id,
    d.id AS doc_id,
    d.doc_kind
  FROM raw_bindings rb
  JOIN public.docs d
    ON d.workspace_id = rb.workspace_id
   AND d.deleted_at IS NULL
   AND d.doc_kind <> 'system'
   AND (d.external_id = rb.resource_id OR d.id::text = rb.resource_id)
  ORDER BY
    rb.workspace_id,
    rb.folder_id,
    (d.external_id = rb.resource_id) DESC,
    d.id
),
classified_bindings AS (
  SELECT
    workspace_id,
    folder_id,
    doc_id,
    doc_kind,
    COUNT(*) OVER (PARTITION BY doc_id) AS ref_count
  FROM matched_bindings
),
migrated_docs AS (
  UPDATE public.docs d
  SET doc_kind = 'overview'
  FROM classified_bindings cb
  WHERE d.id = cb.doc_id
    AND cb.ref_count = 1
    AND cb.doc_kind = 'content'
  RETURNING d.id, d.workspace_id
),
inserted_overviews AS (
  INSERT INTO public.workspace_overview_documents (workspace_id, folder_id, doc_id, doc_kind)
  SELECT
    cb.workspace_id,
    cb.folder_id,
    cb.doc_id,
    'overview'
  FROM classified_bindings cb
  WHERE cb.ref_count = 1
    AND (cb.doc_kind = 'content' OR cb.doc_kind = 'overview')
    AND (
      cb.doc_kind = 'overview'
      OR EXISTS (SELECT 1 FROM migrated_docs md WHERE md.id = cb.doc_id)
    )
  ON CONFLICT DO NOTHING
  RETURNING doc_id
)
INSERT INTO public.legacy_overview_migration_queue (workspace_id, folder_id, source_doc_id, must_clone)
SELECT
  cb.workspace_id,
  cb.folder_id,
  cb.doc_id,
  TRUE
FROM classified_bindings cb
WHERE cb.ref_count > 1
   OR cb.doc_kind NOT IN ('content', 'overview')
ON CONFLICT DO NOTHING;

UPDATE public.workspaces w
SET overview_settings = (
  CASE
    WHEN jsonb_typeof(w.overview_settings -> 'folders') = 'object' THEN
      jsonb_set(
        w.overview_settings - 'introduction',
        '{folders}',
        COALESCE(
          (
            SELECT jsonb_object_agg(f.key, f.value - 'introduction')
            FROM jsonb_each(w.overview_settings -> 'folders') AS f(key, value)
            WHERE CASE
              WHEN jsonb_typeof(f.value) = 'object' THEN
                (f.value - 'introduction') <> '{}'::jsonb
                AND (f.value - 'introduction') <> '{"registerPresentation": null}'::jsonb
              ELSE TRUE
            END
          ),
          '{}'::jsonb
        )
      )
    ELSE
      w.overview_settings - 'introduction'
  END
)
WHERE (w.overview_settings ? 'introduction')
   OR (
     jsonb_typeof(w.overview_settings -> 'folders') = 'object'
     AND EXISTS (
       SELECT 1
       FROM jsonb_each(w.overview_settings -> 'folders') AS f(key, value)
       WHERE jsonb_typeof(f.value) = 'object' AND (f.value ? 'introduction')
     )
   );
