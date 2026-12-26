-- SPDX-License-Identifier: AGPL-3.0-or-later
-- Align document-field search refresh and the partial search-ineligible index
-- with `DocumentInventoryScope::SearchableContent` admitting `doc_kind = 'guide'`.
CREATE OR REPLACE FUNCTION public.enqueue_document_field_search_refresh(
  p_workspace_id UUID, p_doc_id UUID, p_user_id UUID
) RETURNS BIGINT LANGUAGE plpgsql AS $$
DECLARE enqueued BIGINT;
BEGIN
  INSERT INTO outbox_events(id,aggregate_type,aggregate_id,event_type,payload)
    SELECT gen_random_uuid(),'doc',d.id::text,'doc_updated',
      jsonb_build_object('workspaceId',d.workspace_id,'docId',d.id,'fieldContextChanged',true)
    FROM docs d LEFT JOIN search_content s ON d.workspace_id=s.workspace_id AND d.id=s.doc_id
    JOIN workspaces w ON w.id=d.workspace_id AND w.lifecycle_state='active' AND w.deleted_at IS NULL
    LEFT JOIN page_registration_evidence e ON e.workspace_id=d.workspace_id AND e.doc_id=d.id
    WHERE d.workspace_id IS NOT NULL
      AND d.deleted_at IS NULL
      AND NOT d.blocked
      AND d.doc_kind IN ('content', 'database_row', 'guide')
      AND COALESCE(e.state,'legacy')<>'deleted'
      AND (p_workspace_id IS NULL OR d.workspace_id=p_workspace_id)
      AND (p_doc_id IS NULL OR d.id=p_doc_id)
      AND (p_user_id IS NULL OR p_user_id IN (d.created_by,d.updated_by,d.responsible_user_id))
      AND (s.has_document_fields OR s.field_source_revision IS NULL OR s.field_source_revision <> GREATEST(
        COALESCE((SELECT MAX(sequence) FROM doc_updates WHERE workspace_id=d.workspace_id AND doc_id=d.id),0),
        COALESCE((SELECT last_sequence FROM doc_snapshots WHERE workspace_id=d.workspace_id AND doc_id=d.id),0)));
  GET DIAGNOSTICS enqueued = ROW_COUNT;
  RETURN enqueued;
END;
$$;

DROP INDEX IF EXISTS public.idx_docs_search_ineligible_id;
CREATE INDEX idx_docs_search_ineligible_id
  ON public.docs (id)
  WHERE deleted_at IS NOT NULL
     OR blocked
     OR doc_kind NOT IN ('content', 'database_row', 'guide');
