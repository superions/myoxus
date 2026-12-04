-- SPDX-License-Identifier: AGPL-3.0-or-later
-- Hot-path indexes for document creation, preview excerpt deletion/lookup,
-- outbox compaction checks, template authorization, and user-update triggers,
-- plus a HOT-friendly document_blob_usage trigger that skips workspace root
-- documents (which never contain Yjs "blocks" maps).

CREATE INDEX IF NOT EXISTS idx_doc_preview_excerpts_doc_id
  ON public.doc_preview_excerpts (doc_id);

CREATE INDEX IF NOT EXISTS idx_workspace_template_instances_ws_doc_id
  ON public.workspace_template_instances (workspace_id, workspace_doc_id)
  WHERE workspace_doc_id IS NOT NULL;

CREATE INDEX IF NOT EXISTS idx_page_registration_evidence_ws_state
  ON public.page_registration_evidence (workspace_id, state);

CREATE INDEX IF NOT EXISTS idx_outbox_events_pending_broadcast_agg
  ON public.outbox_events (aggregate_id)
  WHERE event_type = 'workspace_doc_broadcast' AND processed_at IS NULL;

CREATE INDEX IF NOT EXISTS idx_docs_created_by
  ON public.docs (created_by)
  WHERE created_by IS NOT NULL;

CREATE INDEX IF NOT EXISTS idx_docs_updated_by
  ON public.docs (updated_by)
  WHERE updated_by IS NOT NULL;

CREATE INDEX IF NOT EXISTS idx_docs_responsible_user_id
  ON public.docs (responsible_user_id)
  WHERE responsible_user_id IS NOT NULL;

CREATE OR REPLACE FUNCTION public.invalidate_document_blob_usage()
RETURNS trigger
LANGUAGE plpgsql
AS $$
BEGIN
  -- Workspace root CRDT documents store only workspace metadata and never
  -- carry a Yjs "blocks" map, so tracking blob usage on them would only cause
  -- repeated full-root Yjs decodes and index churn on every page creation.
  IF NEW.doc_id = NEW.workspace_id THEN
    RETURN NEW;
  END IF;

  INSERT INTO public.document_blob_usage (workspace_id, doc_id)
  VALUES (NEW.workspace_id, NEW.doc_id)
  ON CONFLICT (workspace_id, doc_id) DO UPDATE SET
    generation = public.document_blob_usage.generation + 1,
    dirty = true,
    -- Preserve an already-due timestamp so PostgreSQL can perform a HOT update
    -- instead of churning the partial index `document_blob_usage_due` on every
    -- rapid keystroke or sync update.
    available_at = CASE
      WHEN public.document_blob_usage.dirty
        AND public.document_blob_usage.available_at <= now()
      THEN public.document_blob_usage.available_at
      ELSE now()
    END;
  RETURN NEW;
END
$$;

-- Clear historical dirty markers on workspace root documents so unused-blob
-- cleanup and background blob refresh do not decode workspace roots.
UPDATE public.document_blob_usage
SET dirty = false, keys = '{}'
WHERE doc_id = workspace_id AND dirty;
