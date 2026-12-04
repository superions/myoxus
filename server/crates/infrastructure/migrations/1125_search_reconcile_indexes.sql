-- SPDX-License-Identifier: AGPL-3.0-or-later
-- Index-backed support for `reconcile_stale_search_content_batch` and
-- `search_content_doc_id_fkey` cascade deletes so periodic search cleanup and
-- document deletion do not sequentially scan all active `search_content` rows.

CREATE INDEX IF NOT EXISTS idx_search_content_doc_id
  ON public.search_content (doc_id);

CREATE INDEX IF NOT EXISTS idx_docs_search_ineligible_id
  ON public.docs (id)
  WHERE deleted_at IS NOT NULL
     OR blocked
     OR is_workspace_root
     OR COALESCE(external_id, '') LIKE 'db$%'
     OR COALESCE(external_id, '') LIKE 'userdata$%';

CREATE INDEX IF NOT EXISTS idx_page_registration_evidence_moved_doc
  ON public.page_registration_evidence (doc_id)
  WHERE state = 'moved';
