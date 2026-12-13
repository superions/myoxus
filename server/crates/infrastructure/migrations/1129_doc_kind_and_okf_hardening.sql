-- SPDX-License-Identifier: AGPL-3.0-or-later

-- Harden doc_kind public_mode, attached database row deletion, metadata
-- rematerialization, and workspace_imports deletion/cleanup invariants.

-- (1) Clear any historical 'none' sentinel or non-publishable doc_kind
-- public_mode values and enforce the invariant at the database layer.
UPDATE public.docs
   SET public_mode = NULL
 WHERE public_mode = 'none'
    OR (public_mode IS NOT NULL AND doc_kind IN ('database_row', 'system', 'internal'));

-- Flush any deferred constraint triggers queued by the backfill UPDATE above
-- before altering `public.docs` and replacing its delete trigger in this TX.
SET CONSTRAINTS ALL IMMEDIATE;

ALTER TABLE public.docs
  DROP CONSTRAINT IF EXISTS chk_docs_public_mode_non_sentinel,
  ADD CONSTRAINT chk_docs_public_mode_non_sentinel
    CHECK (
      public_mode IS NULL
      OR (
        public_mode <> 'none'
        AND doc_kind NOT IN ('database_row', 'system', 'internal')
      )
    );

-- (2) Clear non-owned attached database rows whenever any non-`database_row`
-- document is hard-deleted (including `template` docs in Empty Trash and
-- migrated `overview` docs on delete/retention purge). Owned `database_row`
-- documents remain strictly protected by `workspace_database_rows_owned_doc_fkey`.
DROP TRIGGER IF EXISTS trg_docs_clear_attached_database_rows_on_delete ON public.docs;
CREATE TRIGGER trg_docs_clear_attached_database_rows_on_delete
  AFTER DELETE ON public.docs
  FOR EACH ROW
  WHEN (OLD.doc_kind <> 'database_row')
  EXECUTE FUNCTION public.docs_clear_attached_database_rows_on_delete();

-- (3) Align `document_metadata_rematerialize_workspace_defaults` with
-- `document_metadata_initial_defaults` so membership/settings triggers never
-- materialize business defaults onto non-business document kinds.
CREATE OR REPLACE FUNCTION public.document_metadata_rematerialize_workspace_defaults(
  p_workspace_id uuid,
  p_actor_id uuid DEFAULT NULL::uuid
) RETURNS TABLE(scanned_count bigint, changed_count bigint, materialized_count bigint)
LANGUAGE plpgsql
AS $$
DECLARE
  materialized_at TIMESTAMPTZ := now();
BEGIN
  SELECT COUNT(*)
  INTO scanned_count
  FROM docs
  WHERE workspace_id = p_workspace_id
    AND deleted_at IS NULL
    AND doc_kind IN ('content', 'template');

  WITH context AS (
    SELECT
      p_workspace_id AS workspace_id,
      document_metadata_effective_organization_id(p_workspace_id) AS organization_id
  ), defaults AS (
    SELECT
      ws.workspace_id,
      ws.status_schema_id AS ws_status_schema_id,
      ws.default_status_id AS ws_default_status_id,
      ws.default_document_type_id AS ws_default_document_type_id,
      ws.default_classification_id AS ws_default_classification_id,
      ws.default_retention_policy_id AS ws_default_retention_policy_id,
      ws.default_language_id AS ws_default_language_id,
      ws.default_responsible_user_id AS ws_default_responsible_user_id,
      org.status_schema_id AS org_status_schema_id,
      org.default_status_id AS org_default_status_id,
      org.default_document_type_id AS org_default_document_type_id,
      org.default_classification_id AS org_default_classification_id,
      org.default_retention_policy_id AS org_default_retention_policy_id,
      org.default_language_id AS org_default_language_id,
      org.default_responsible_user_id AS org_default_responsible_user_id
    FROM context ctx
    LEFT JOIN document_workspace_settings ws ON ws.workspace_id = ctx.workspace_id
    LEFT JOIN organization_document_settings org ON org.organization_id = ctx.organization_id
  ), fallback_status AS (
    SELECT v.id
    FROM document_status_value v
    JOIN document_status_schema s ON s.id = v.schema_id
    WHERE v.is_active
      AND (s.key = 'simple' OR NOT EXISTS (SELECT 1 FROM document_status_schema WHERE key = 'simple' AND is_active))
    ORDER BY CASE WHEN s.key = 'simple' THEN 0 ELSE 1 END, v.sort_order, v.key
    LIMIT 1
  ), fallback_language AS (
    SELECT id
    FROM language_definition
    WHERE key = 'de' AND is_active
    LIMIT 1
  ), target AS (
    SELECT
      d.id,
      d.created_by,
      COALESCE(d.document_type_id, defs.ws_default_document_type_id, defs.org_default_document_type_id) AS effective_type_id,
      COALESCE(defs.ws_status_schema_id, defs.org_status_schema_id) AS effective_schema_id,
      defs.*,
      CASE
        WHEN document_metadata_is_valid_responsible_user(p_workspace_id, defs.ws_default_responsible_user_id)
        THEN defs.ws_default_responsible_user_id
        ELSE NULL
      END AS ws_valid_responsible_user_id,
      CASE
        WHEN document_metadata_is_valid_responsible_user(p_workspace_id, defs.org_default_responsible_user_id)
        THEN defs.org_default_responsible_user_id
        ELSE NULL
      END AS org_valid_responsible_user_id,
      fs.id AS fallback_status_id,
      fl.id AS fallback_language_id,
      document_metadata_resolve_responsible_fallback(p_workspace_id, d.created_by) AS fallback_responsible_id
    FROM docs d
    CROSS JOIN defaults defs
    CROSS JOIN fallback_status fs
    CROSS JOIN fallback_language fl
    WHERE d.workspace_id = p_workspace_id
      AND d.deleted_at IS NULL
      AND d.doc_kind IN ('content', 'template')
  ), computed AS (
    SELECT
      d.id,
      CASE WHEN d.status_source = 'document'
        THEN d.status_id
        ELSE COALESCE(t.ws_default_status_id, type_status.status_id, t.org_default_status_id, t.fallback_status_id)
      END AS status_id,
      CASE WHEN d.status_source = 'document'
        THEN d.status_source
        WHEN t.ws_default_status_id IS NOT NULL OR type_status.status_id IS NOT NULL THEN 'workspace'
        WHEN t.org_default_status_id IS NOT NULL THEN 'organization'
        ELSE 'fallback'
      END AS status_source,
      CASE WHEN d.document_type_source = 'document'
        THEN d.document_type_id
        ELSE t.effective_type_id
      END AS document_type_id,
      CASE WHEN d.document_type_source = 'document'
        THEN d.document_type_source
        WHEN t.ws_default_document_type_id IS NOT NULL THEN 'workspace'
        WHEN t.org_default_document_type_id IS NOT NULL THEN 'organization'
        ELSE 'fallback'
      END AS document_type_source,
      CASE WHEN d.classification_source = 'document'
        THEN d.classification_id
        ELSE COALESCE(t.ws_default_classification_id, t.org_default_classification_id)
      END AS classification_id,
      CASE WHEN d.classification_source = 'document'
        THEN d.classification_source
        WHEN t.ws_default_classification_id IS NOT NULL THEN 'workspace'
        WHEN t.org_default_classification_id IS NOT NULL THEN 'organization'
        ELSE 'fallback'
      END AS classification_source,
      CASE WHEN d.retention_policy_source = 'document'
        THEN d.retention_policy_id
        ELSE COALESCE(t.ws_default_retention_policy_id, t.org_default_retention_policy_id)
      END AS retention_policy_id,
      CASE WHEN d.retention_policy_source = 'document'
        THEN d.retention_policy_source
        WHEN t.ws_default_retention_policy_id IS NOT NULL THEN 'workspace'
        WHEN t.org_default_retention_policy_id IS NOT NULL THEN 'organization'
        ELSE 'fallback'
      END AS retention_policy_source,
      CASE WHEN d.language_source = 'document'
        THEN d.language_id
        ELSE COALESCE(t.ws_default_language_id, t.org_default_language_id, t.fallback_language_id)
      END AS language_id,
      CASE WHEN d.language_source = 'document'
        THEN d.language_source
        WHEN t.ws_default_language_id IS NOT NULL THEN 'workspace'
        WHEN t.org_default_language_id IS NOT NULL THEN 'organization'
        ELSE 'fallback'
      END AS language_source,
      CASE WHEN d.responsible_source = 'document' AND d.responsible_user_id IS NULL
        THEN NULL
        WHEN d.responsible_source = 'document' AND document_metadata_is_valid_responsible_user(p_workspace_id, d.responsible_user_id)
        THEN d.responsible_user_id
        ELSE COALESCE(t.ws_valid_responsible_user_id, t.org_valid_responsible_user_id, t.fallback_responsible_id)
      END AS responsible_user_id,
      CASE WHEN d.responsible_source = 'document' AND d.responsible_user_id IS NULL
        THEN d.responsible_source
        WHEN d.responsible_source = 'document' AND document_metadata_is_valid_responsible_user(p_workspace_id, d.responsible_user_id)
        THEN d.responsible_source
        WHEN t.ws_valid_responsible_user_id IS NOT NULL THEN 'workspace'
        WHEN t.org_valid_responsible_user_id IS NOT NULL THEN 'organization'
        ELSE 'fallback'
      END AS responsible_source
    FROM docs d
    JOIN target t ON t.id = d.id
    LEFT JOIN document_type_status_default type_status
      ON type_status.document_type_id = t.effective_type_id
     AND type_status.status_schema_id = t.effective_schema_id
  ), changed AS (
    UPDATE docs d
    SET status_id = c.status_id,
        status_source = c.status_source,
        document_type_id = c.document_type_id,
        document_type_source = c.document_type_source,
        classification_id = c.classification_id,
        classification_source = c.classification_source,
        retention_policy_id = c.retention_policy_id,
        retention_policy_source = c.retention_policy_source,
        language_id = c.language_id,
        language_source = c.language_source,
        responsible_user_id = c.responsible_user_id,
        responsible_source = c.responsible_source,
        metadata_materialized_at = materialized_at,
        metadata_updated_at = materialized_at,
        metadata_updated_by = p_actor_id
    FROM computed c
    WHERE d.id = c.id
      AND (
        d.status_id IS DISTINCT FROM c.status_id OR
        d.status_source IS DISTINCT FROM c.status_source OR
        d.document_type_id IS DISTINCT FROM c.document_type_id OR
        d.document_type_source IS DISTINCT FROM c.document_type_source OR
        d.classification_id IS DISTINCT FROM c.classification_id OR
        d.classification_source IS DISTINCT FROM c.classification_source OR
        d.retention_policy_id IS DISTINCT FROM c.retention_policy_id OR
        d.retention_policy_source IS DISTINCT FROM c.retention_policy_source OR
        d.language_id IS DISTINCT FROM c.language_id OR
        d.language_source IS DISTINCT FROM c.language_source OR
        d.responsible_user_id IS DISTINCT FROM c.responsible_user_id OR
        d.responsible_source IS DISTINCT FROM c.responsible_source
      )
    RETURNING d.id
  )
  SELECT COUNT(*) INTO changed_count FROM changed;

  UPDATE docs
  SET metadata_materialized_at = materialized_at
  WHERE workspace_id = p_workspace_id
    AND deleted_at IS NULL
    AND doc_kind IN ('content', 'template')
    AND metadata_materialized_at IS DISTINCT FROM materialized_at;

  GET DIAGNOSTICS materialized_count = ROW_COUNT;

  RETURN NEXT;
END;
$$;

-- (4) Preserve `cleanup_required` compensation rows and allow active `running`
-- Mode (a) workers to compensate cleanly when `target_workspace_id` is hard-deleted.
ALTER TABLE public.workspace_imports
  DROP CONSTRAINT IF EXISTS workspace_imports_existing_target_guard,
  ADD CONSTRAINT workspace_imports_existing_target_guard
    CHECK (
      target_mode <> 'existing_workspace'
      OR target_workspace_id IS NOT NULL
      OR status IN ('succeeded', 'failed', 'cancelled', 'expired', 'cleanup_required')
      OR (status = 'running' AND cancel_requested)
    );

CREATE OR REPLACE FUNCTION public.cancel_existing_workspace_imports_on_workspace_delete()
RETURNS trigger
LANGUAGE plpgsql
AS $$
BEGIN
  -- Running workers may have staged uncommitted blobs; flag `cancel_requested`
  -- without clobbering `status = 'running'` so the worker compensates cleanly
  -- and can still record `cleanup_required` if blob deletion fails.
  UPDATE public.workspace_imports
     SET cancel_requested = true,
         error_code = COALESCE(error_code, 'MIX_WORKSPACE_IMPORT_CANCELLED'),
         error_message = COALESCE(error_message, 'target workspace was deleted'),
         updated_at = now()
   WHERE target_workspace_id = OLD.id
     AND target_mode = 'existing_workspace'
     AND status = 'running';

  -- Non-running pre-commit imports have no active Phase 1 blob staging; cancel
  -- immediately while preserving `cleanup_required` rows for compensation retry.
  UPDATE public.workspace_imports
     SET status = 'cancelled',
         cancel_requested = true,
         queued_operation = NULL,
         error_code = COALESCE(error_code, 'MIX_WORKSPACE_IMPORT_CANCELLED'),
         error_message = COALESCE(error_message, 'target workspace was deleted'),
         updated_at = now()
   WHERE target_workspace_id = OLD.id
     AND target_mode = 'existing_workspace'
     AND status NOT IN ('succeeded', 'failed', 'cancelled', 'expired', 'cleanup_required', 'running');

  RETURN OLD;
END;
$$;
