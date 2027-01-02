-- SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
-- SPDX-License-Identifier: AGPL-3.0-or-later

-- Consolidate canonical `docs.editor_kind` (`standard` | `workbook` | `text_document`)
-- as a materialized, immutable, 1:1-bijection-guarded column on `public.docs`,
-- and complete the pre-GA `document_word_docs` -> `document_text_docs` schema
-- consolidation without modifying immutable applied migrations 1153/1154.

-- 1. Materialize `docs.editor_kind` and deterministically backfill from satellites.
ALTER TABLE public.docs
  ADD COLUMN editor_kind TEXT NOT NULL DEFAULT 'standard';

DO $$
DECLARE
  dual_bound_count BIGINT;
BEGIN
  SELECT COUNT(*) INTO dual_bound_count
  FROM public.document_workbooks w
  JOIN public.document_word_docs wd ON wd.doc_id = w.doc_id;

  IF dual_bound_count > 0 THEN
    RAISE EXCEPTION 'cannot consolidate docs.editor_kind: % document(s) exist in both document_workbooks and document_word_docs', dual_bound_count
      USING ERRCODE = '23514';
  END IF;
END;
$$;

UPDATE public.docs d
SET editor_kind = 'workbook'
FROM public.document_workbooks w
WHERE w.doc_id = d.id;

UPDATE public.docs d
SET editor_kind = 'text_document'
FROM public.document_word_docs wd
WHERE wd.doc_id = d.id;

-- 2. Drop obsolete pairwise exclusivity, redundant workspace-scope, and old word_doc triggers/functions.
DROP TRIGGER document_workbooks_exclude_word_docs ON public.document_workbooks;
DROP TRIGGER document_word_docs_exclude_workbooks ON public.document_word_docs;
DROP FUNCTION public.enforce_doc_editor_exclusivity();

DROP TRIGGER document_word_docs_require_workspace ON public.document_word_docs;
DROP TRIGGER docs_word_doc_require_workspace ON public.docs;
DROP FUNCTION public.enforce_word_doc_workspace_scope();
DROP FUNCTION public.prevent_word_doc_workspace_clear();

DROP TRIGGER document_word_doc_packages_immutable ON public.document_word_doc_packages;
DROP FUNCTION public.reject_word_doc_package_update();

DROP TRIGGER release_word_doc_history ON public.doc_histories;
DROP TRIGGER release_word_doc_head_package ON public.document_word_docs;
DROP FUNCTION public.release_word_doc_pin();
DROP FUNCTION public.release_word_doc_package(uuid, uuid);

-- 3. Rename Word-named tables, columns, indexes, and constraints to canonical TextDocument names.
ALTER TABLE public.document_word_docs RENAME TO document_text_docs;
ALTER TABLE public.document_text_docs
  RENAME CONSTRAINT document_word_docs_pkey TO document_text_docs_pkey;
ALTER TABLE public.document_text_docs
  RENAME CONSTRAINT document_word_docs_protected_flags_check TO document_text_docs_protected_flags_check;
ALTER TABLE public.document_text_docs
  RENAME CONSTRAINT document_word_docs_doc_id_original_package_id_fkey TO document_text_docs_doc_id_original_package_id_fkey;
ALTER TABLE public.document_text_docs
  RENAME CONSTRAINT document_word_docs_doc_id_head_package_id_fkey TO document_text_docs_doc_id_head_package_id_fkey;

ALTER TABLE public.document_word_doc_packages RENAME TO document_text_doc_packages;
ALTER INDEX public.document_word_doc_packages_object_key_idx
  RENAME TO document_text_doc_packages_object_key_idx;
ALTER TABLE public.document_text_doc_packages
  RENAME CONSTRAINT document_word_doc_packages_pkey TO document_text_doc_packages_pkey;
ALTER TABLE public.document_text_doc_packages
  RENAME CONSTRAINT document_word_doc_packages_doc_id_fkey TO document_text_doc_packages_doc_id_fkey;
ALTER TABLE public.document_text_doc_packages
  RENAME CONSTRAINT document_word_doc_packages_package_sha256_check TO document_text_doc_packages_package_sha256_check;
ALTER TABLE public.document_text_doc_packages
  RENAME CONSTRAINT document_word_doc_packages_package_bytes_check TO document_text_doc_packages_package_bytes_check;
ALTER TABLE public.document_text_doc_packages
  RENAME CONSTRAINT document_word_doc_packages_package_flavor_check TO document_text_doc_packages_package_flavor_check;

ALTER TABLE public.doc_histories
  RENAME COLUMN word_doc_package_id TO text_doc_package_id;
ALTER TABLE public.doc_histories
  RENAME COLUMN word_doc_is_original TO text_doc_is_original;
ALTER INDEX public.doc_histories_word_doc_package
  RENAME TO doc_histories_text_doc_package;
ALTER TABLE public.doc_histories
  RENAME CONSTRAINT doc_histories_doc_id_word_doc_package_id_fkey TO doc_histories_doc_id_text_doc_package_id_fkey;

ALTER TABLE public.comments
  RENAME COLUMN word_durable_id TO text_doc_durable_id;
ALTER INDEX public.comments_doc_word_durable_id_uidx
  RENAME TO comments_doc_text_doc_durable_id_uidx;

ALTER TABLE public.workspace_content_operation_staging
  DROP CONSTRAINT workspace_content_operation_staging_resource_kind_check;
UPDATE public.workspace_content_operation_staging
SET resource_kind = 'text_doc_package'
WHERE resource_kind = 'word_doc_package';
ALTER TABLE public.workspace_content_operation_staging
  ADD CONSTRAINT workspace_content_operation_staging_resource_kind_check
    CHECK (resource_kind IN ('document', 'database', 'collection', 'folder', 'tag', 'blob', 'text_doc_package'));

ALTER TABLE public.workspace_content_operation_compensations
  DROP CONSTRAINT workspace_content_operation_compensations_target_kind_check;
UPDATE public.workspace_content_operation_compensations
SET target_kind = 'text_doc_package'
WHERE target_kind = 'word_doc_package';
ALTER TABLE public.workspace_content_operation_compensations
  ADD CONSTRAINT workspace_content_operation_compensations_target_kind_check
    CHECK (target_kind IN ('document', 'database', 'collection', 'folder', 'tag', 'blob', 'text_doc_package'));

-- One-shot JSONB key cleanup for unshipped dev preference keys so Rust
-- `#[serde(deny_unknown_fields)]` requires zero runtime compatibility aliases.
UPDATE public.user_preferences
SET "values" = (
  ("values" - 'wordDocShowRuler' - 'wordDocShowPageGuides')
  || CASE
       WHEN "values" ? 'wordDocShowRuler' AND NOT ("values" ? 'textDocShowRuler')
       THEN jsonb_build_object('textDocShowRuler', "values"->'wordDocShowRuler')
       ELSE '{}'::jsonb
     END
  || CASE
       WHEN "values" ? 'wordDocShowPageGuides' AND NOT ("values" ? 'textDocShowPageGuides')
       THEN jsonb_build_object('textDocShowPageGuides', "values"->'wordDocShowPageGuides')
       ELSE '{}'::jsonb
     END
),
updated_at = now()
WHERE "values" ? 'wordDocShowRuler' OR "values" ? 'wordDocShowPageGuides';

-- 4. Recreate package immutability, snapshot accounting, and canonical-lock release triggers/functions.
CREATE FUNCTION public.reject_text_doc_package_update() RETURNS trigger
LANGUAGE plpgsql AS $$
BEGIN
  RAISE EXCEPTION 'text document packages are immutable';
END
$$;

CREATE TRIGGER document_text_doc_packages_immutable
  BEFORE UPDATE ON public.document_text_doc_packages
  FOR EACH ROW EXECUTE FUNCTION public.reject_text_doc_package_update();

CREATE OR REPLACE FUNCTION public.workspace_snapshot_bytes(target_workspace uuid) RETURNS bigint
LANGUAGE sql STABLE AS $$
  SELECT COALESCE((SELECT sum(octet_length(payload)) FROM public.doc_snapshots WHERE workspace_id = target_workspace), 0)
       + COALESCE((SELECT sum(octet_length(r.package)) FROM public.workbook_revisions r
                   JOIN public.docs d ON d.id = r.doc_id WHERE d.workspace_id = target_workspace), 0)
       + COALESCE((SELECT sum(u.package_bytes) FROM (
                       SELECT max(p.package_bytes) AS package_bytes
                       FROM public.document_text_doc_packages p
                       JOIN public.docs d ON d.id = p.doc_id
                       WHERE d.workspace_id = target_workspace
                       GROUP BY p.object_key
                   ) u), 0)::bigint
$$;

CREATE FUNCTION public.release_text_doc_package(target_doc uuid, target_package uuid)
RETURNS void LANGUAGE plpgsql AS $$
DECLARE
  scope_id uuid;
  removed_object_key text;
  removed_bytes bigint;
BEGIN
  IF target_package IS NULL THEN
    RETURN;
  END IF;

  SELECT workspace_id INTO scope_id FROM public.docs WHERE id = target_doc;
  IF scope_id IS NULL THEN
    RETURN;
  END IF;

  -- Canonical lock order: workspace_storage_stats FOR UPDATE BEFORE document_text_docs / packages.
  INSERT INTO public.workspace_storage_stats (workspace_id, snapshot_size, blob_size)
  SELECT id, 0, 0 FROM public.workspaces WHERE id = scope_id
  ON CONFLICT (workspace_id) DO NOTHING;
  PERFORM 1 FROM public.workspace_storage_stats WHERE workspace_id = scope_id FOR UPDATE;

  PERFORM 1 FROM public.document_text_docs WHERE doc_id = target_doc FOR UPDATE;
  IF NOT FOUND THEN
    RETURN;
  END IF;

  DELETE FROM public.document_text_doc_packages p
  WHERE p.doc_id = target_doc
    AND p.package_id = target_package
    AND NOT EXISTS (
        SELECT 1 FROM public.document_text_docs t
        WHERE t.doc_id = target_doc
          AND target_package IN (t.original_package_id, t.head_package_id)
    )
    AND NOT EXISTS (
        SELECT 1 FROM public.doc_histories h
        WHERE h.doc_id = target_doc
          AND h.text_doc_package_id = target_package
    )
  RETURNING p.object_key, p.package_bytes INTO removed_object_key, removed_bytes;

  IF removed_object_key IS NOT NULL THEN
    IF NOT EXISTS (
        SELECT 1
        FROM public.document_text_doc_packages p
        JOIN public.docs d ON d.id = p.doc_id
        WHERE d.workspace_id = scope_id
          AND p.object_key = removed_object_key
    ) THEN
      UPDATE public.workspace_storage_stats
      SET snapshot_size = GREATEST(0, snapshot_size - removed_bytes),
          updated_at = now()
      WHERE workspace_id = scope_id;
    END IF;
  END IF;
END
$$;

CREATE FUNCTION public.release_text_doc_pin() RETURNS trigger
LANGUAGE plpgsql AS $$
BEGIN
  IF TG_TABLE_NAME = 'doc_histories' THEN
    PERFORM public.release_text_doc_package(OLD.doc_id, OLD.text_doc_package_id);
    RETURN OLD;
  ELSIF TG_TABLE_NAME = 'document_text_docs' THEN
    PERFORM public.release_text_doc_package(NEW.doc_id, OLD.head_package_id);
    RETURN NEW;
  END IF;
  RETURN NULL;
END
$$;

CREATE TRIGGER release_text_doc_history
  AFTER DELETE ON public.doc_histories
  FOR EACH ROW
  WHEN (OLD.text_doc_package_id IS NOT NULL)
  EXECUTE FUNCTION public.release_text_doc_pin();

CREATE TRIGGER release_text_doc_head_package
  AFTER UPDATE OF head_package_id ON public.document_text_docs
  FOR EACH ROW
  WHEN (OLD.head_package_id IS DISTINCT FROM NEW.head_package_id)
  EXECUTE FUNCTION public.release_text_doc_pin();

-- 5. Enforce `docs.editor_kind` domain, scope, immutability, and 1:1 satellite bijection.
ALTER TABLE public.docs
  ADD CONSTRAINT docs_editor_kind_check CHECK (
    editor_kind IN ('standard', 'workbook', 'text_document')
  ),
  ADD CONSTRAINT docs_editor_kind_scope_check CHECK (
    editor_kind = 'standard' OR (workspace_id IS NOT NULL AND doc_kind IN ('content', 'template'))
  ),
  ADD CONSTRAINT docs_id_editor_kind_key UNIQUE (id, editor_kind);

CREATE FUNCTION public.docs_guard_editor_kind_transition() RETURNS trigger
LANGUAGE plpgsql AS $$
BEGIN
  IF NEW.editor_kind IS DISTINCT FROM OLD.editor_kind THEN
    RAISE EXCEPTION 'docs.editor_kind is immutable for document % (% -> %)', NEW.id, OLD.editor_kind, NEW.editor_kind
      USING ERRCODE = '23514';
  END IF;
  RETURN NEW;
END;
$$;

CREATE TRIGGER docs_04_guard_editor_kind_transition
  BEFORE UPDATE OF editor_kind ON public.docs
  FOR EACH ROW
  EXECUTE FUNCTION public.docs_guard_editor_kind_transition();

ALTER TABLE public.document_workbooks
  ADD COLUMN editor_kind TEXT NOT NULL DEFAULT 'workbook',
  ADD CONSTRAINT document_workbooks_editor_kind_check CHECK (editor_kind = 'workbook'),
  DROP CONSTRAINT document_workbooks_doc_id_fkey,
  ADD CONSTRAINT document_workbooks_doc_id_editor_kind_fkey
    FOREIGN KEY (doc_id, editor_kind)
    REFERENCES public.docs (id, editor_kind)
    ON DELETE CASCADE
    ON UPDATE NO ACTION
    DEFERRABLE INITIALLY DEFERRED;

ALTER TABLE public.document_text_docs
  ADD COLUMN editor_kind TEXT NOT NULL DEFAULT 'text_document',
  ADD CONSTRAINT document_text_docs_editor_kind_check CHECK (editor_kind = 'text_document'),
  DROP CONSTRAINT document_word_docs_doc_id_fkey,
  ADD CONSTRAINT document_text_docs_doc_id_editor_kind_fkey
    FOREIGN KEY (doc_id, editor_kind)
    REFERENCES public.docs (id, editor_kind)
    ON DELETE CASCADE
    ON UPDATE NO ACTION
    DEFERRABLE INITIALLY DEFERRED;

-- Deferred reverse bijection triggers matching migration 1126 lock order (`docs` before satellite).
CREATE FUNCTION public.docs_assert_workbook_exists() RETURNS trigger
LANGUAGE plpgsql AS $$
DECLARE
  current_editor_kind TEXT;
BEGIN
  SELECT editor_kind INTO current_editor_kind
  FROM public.docs
  WHERE id = NEW.id
  FOR SHARE;

  IF current_editor_kind = 'workbook' THEN
    PERFORM 1
    FROM public.document_workbooks
    WHERE doc_id = NEW.id
    FOR SHARE;

    IF NOT FOUND THEN
      RAISE EXCEPTION 'workbook document % requires a document_workbooks row', NEW.id
        USING ERRCODE = '23514';
    END IF;
  END IF;

  RETURN NULL;
END;
$$;

CREATE CONSTRAINT TRIGGER trg_docs_assert_workbook_exists
  AFTER INSERT OR UPDATE OF editor_kind ON public.docs
  DEFERRABLE INITIALLY DEFERRED
  FOR EACH ROW
  WHEN (NEW.editor_kind = 'workbook')
  EXECUTE FUNCTION public.docs_assert_workbook_exists();

CREATE FUNCTION public.document_workbooks_assert_not_orphaned() RETURNS trigger
LANGUAGE plpgsql AS $$
DECLARE
  current_editor_kind TEXT;
BEGIN
  IF TG_OP = 'UPDATE' AND OLD.doc_id IS NOT DISTINCT FROM NEW.doc_id THEN
    RETURN NULL;
  END IF;

  SELECT editor_kind INTO current_editor_kind
  FROM public.docs
  WHERE id = OLD.doc_id
  FOR SHARE;

  IF current_editor_kind = 'workbook' THEN
    PERFORM 1
    FROM public.document_workbooks
    WHERE doc_id = OLD.doc_id
    FOR SHARE;

    IF NOT FOUND THEN
      RAISE EXCEPTION 'cannot delete document_workbooks while docs.editor_kind is workbook for document %', OLD.doc_id
        USING ERRCODE = '23514';
    END IF;
  END IF;

  RETURN NULL;
END;
$$;

CREATE CONSTRAINT TRIGGER trg_document_workbooks_assert_not_orphaned
  AFTER DELETE OR UPDATE OF doc_id ON public.document_workbooks
  DEFERRABLE INITIALLY DEFERRED
  FOR EACH ROW
  EXECUTE FUNCTION public.document_workbooks_assert_not_orphaned();

CREATE FUNCTION public.docs_assert_text_doc_exists() RETURNS trigger
LANGUAGE plpgsql AS $$
DECLARE
  current_editor_kind TEXT;
BEGIN
  SELECT editor_kind INTO current_editor_kind
  FROM public.docs
  WHERE id = NEW.id
  FOR SHARE;

  IF current_editor_kind = 'text_document' THEN
    PERFORM 1
    FROM public.document_text_docs
    WHERE doc_id = NEW.id
    FOR SHARE;

    IF NOT FOUND THEN
      RAISE EXCEPTION 'text_document % requires a document_text_docs row', NEW.id
        USING ERRCODE = '23514';
    END IF;
  END IF;

  RETURN NULL;
END;
$$;

CREATE CONSTRAINT TRIGGER trg_docs_assert_text_doc_exists
  AFTER INSERT OR UPDATE OF editor_kind ON public.docs
  DEFERRABLE INITIALLY DEFERRED
  FOR EACH ROW
  WHEN (NEW.editor_kind = 'text_document')
  EXECUTE FUNCTION public.docs_assert_text_doc_exists();

CREATE FUNCTION public.document_text_docs_assert_not_orphaned() RETURNS trigger
LANGUAGE plpgsql AS $$
DECLARE
  current_editor_kind TEXT;
BEGIN
  IF TG_OP = 'UPDATE' AND OLD.doc_id IS NOT DISTINCT FROM NEW.doc_id THEN
    RETURN NULL;
  END IF;

  SELECT editor_kind INTO current_editor_kind
  FROM public.docs
  WHERE id = OLD.doc_id
  FOR SHARE;

  IF current_editor_kind = 'text_document' THEN
    PERFORM 1
    FROM public.document_text_docs
    WHERE doc_id = OLD.doc_id
    FOR SHARE;

    IF NOT FOUND THEN
      RAISE EXCEPTION 'cannot delete document_text_docs while docs.editor_kind is text_document for document %', OLD.doc_id
        USING ERRCODE = '23514';
    END IF;
  END IF;

  RETURN NULL;
END;
$$;

CREATE CONSTRAINT TRIGGER trg_document_text_docs_assert_not_orphaned
  AFTER DELETE OR UPDATE OF doc_id ON public.document_text_docs
  DEFERRABLE INITIALLY DEFERRED
  FOR EACH ROW
  EXECUTE FUNCTION public.document_text_docs_assert_not_orphaned();

-- 6. Extend metadata revision and index freshness triggers to cover `editor_kind`,
-- and add the live `(workspace_id, doc_kind, editor_kind)` partial index.
CREATE OR REPLACE FUNCTION public.docs_touch_metadata_revision() RETURNS trigger
LANGUAGE plpgsql AS $$
BEGIN
  IF
    NEW.workspace_id IS DISTINCT FROM OLD.workspace_id OR
    NEW.doc_kind IS DISTINCT FROM OLD.doc_kind OR
    NEW.editor_kind IS DISTINCT FROM OLD.editor_kind OR
    NEW.created_at IS DISTINCT FROM OLD.created_at OR
    NEW.created_by IS DISTINCT FROM OLD.created_by OR
    NEW.updated_at IS DISTINCT FROM OLD.updated_at OR
    NEW.updated_by IS DISTINCT FROM OLD.updated_by OR
    NEW.deleted_at IS DISTINCT FROM OLD.deleted_at OR
    NEW.status_id IS DISTINCT FROM OLD.status_id OR
    NEW.status_source IS DISTINCT FROM OLD.status_source OR
    NEW.document_type_id IS DISTINCT FROM OLD.document_type_id OR
    NEW.document_type_source IS DISTINCT FROM OLD.document_type_source OR
    NEW.classification_id IS DISTINCT FROM OLD.classification_id OR
    NEW.classification_source IS DISTINCT FROM OLD.classification_source OR
    NEW.retention_policy_id IS DISTINCT FROM OLD.retention_policy_id OR
    NEW.retention_policy_source IS DISTINCT FROM OLD.retention_policy_source OR
    NEW.language_id IS DISTINCT FROM OLD.language_id OR
    NEW.language_source IS DISTINCT FROM OLD.language_source OR
    NEW.responsible_user_id IS DISTINCT FROM OLD.responsible_user_id OR
    NEW.responsible_source IS DISTINCT FROM OLD.responsible_source OR
    NEW.document_number IS DISTINCT FROM OLD.document_number OR
    NEW.review_due_at IS DISTINCT FROM OLD.review_due_at OR
    NEW.valid_from IS DISTINCT FROM OLD.valid_from OR
    NEW.valid_until IS DISTINCT FROM OLD.valid_until OR
    NEW.journal_date IS DISTINCT FROM OLD.journal_date OR
    NEW.current_version_id IS DISTINCT FROM OLD.current_version_id OR
    NEW.dirty_since_current_version IS DISTINCT FROM OLD.dirty_since_current_version OR
    NEW.version_display_mode IS DISTINCT FROM OLD.version_display_mode OR
    NEW.last_versioned_at IS DISTINCT FROM OLD.last_versioned_at
  THEN
    NEW.metadata_revision = OLD.metadata_revision + 1;
  END IF;
  RETURN NEW;
END;
$$;

DROP TRIGGER trg_docs_touch_metadata_revision ON public.docs;
CREATE TRIGGER trg_docs_touch_metadata_revision
BEFORE UPDATE OF
  workspace_id, doc_kind, editor_kind, created_at, created_by, updated_at, updated_by, deleted_at,
  status_id, status_source,
  document_type_id, document_type_source,
  classification_id, classification_source,
  retention_policy_id, retention_policy_source,
  language_id, language_source,
  responsible_user_id, responsible_source,
  document_number, review_due_at, valid_from, valid_until, journal_date,
  current_version_id, dirty_since_current_version, version_display_mode,
  last_versioned_at
ON public.docs FOR EACH ROW EXECUTE FUNCTION public.docs_touch_metadata_revision();

DROP TRIGGER trg_docs_document_metadata_index_facts ON public.docs;
CREATE TRIGGER trg_docs_document_metadata_index_facts
AFTER UPDATE OF
  workspace_id, external_id, doc_kind, editor_kind, blocked, created_by, updated_by, journal_date, deleted_at,
  status_id, document_type_id, current_version_id,
  dirty_since_current_version, review_due_at, valid_until, classification_id
ON public.docs FOR EACH ROW
WHEN (
  OLD.workspace_id IS DISTINCT FROM NEW.workspace_id OR
  OLD.external_id IS DISTINCT FROM NEW.external_id OR
  OLD.doc_kind IS DISTINCT FROM NEW.doc_kind OR
  OLD.editor_kind IS DISTINCT FROM NEW.editor_kind OR
  OLD.blocked IS DISTINCT FROM NEW.blocked OR
  OLD.created_by IS DISTINCT FROM NEW.created_by OR
  OLD.updated_by IS DISTINCT FROM NEW.updated_by OR
  OLD.journal_date IS DISTINCT FROM NEW.journal_date OR
  OLD.deleted_at IS DISTINCT FROM NEW.deleted_at OR
  OLD.status_id IS DISTINCT FROM NEW.status_id OR
  OLD.document_type_id IS DISTINCT FROM NEW.document_type_id OR
  OLD.current_version_id IS DISTINCT FROM NEW.current_version_id OR
  OLD.dirty_since_current_version IS DISTINCT FROM NEW.dirty_since_current_version OR
  OLD.review_due_at IS DISTINCT FROM NEW.review_due_at OR
  OLD.valid_until IS DISTINCT FROM NEW.valid_until OR
  OLD.classification_id IS DISTINCT FROM NEW.classification_id
)
EXECUTE FUNCTION public.document_metadata_index_touch_docs();

CREATE INDEX idx_docs_workspace_live_kind_editor
  ON public.docs (workspace_id, doc_kind, editor_kind, updated_at DESC, id DESC)
  WHERE workspace_id IS NOT NULL AND deleted_at IS NULL AND NOT blocked;
