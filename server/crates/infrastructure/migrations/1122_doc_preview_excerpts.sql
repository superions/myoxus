-- Persist bounded, sanitized, theme-independent structured Page preview
-- excerpts keyed by (workspace_id, doc_id) so All Content / Explorer grids
-- can serve batched card previews directly from PostgreSQL without re-decoding
-- Yjs or running SVG/font rendering on cold starts or across replicas.

CREATE TABLE IF NOT EXISTS public.doc_preview_excerpts (
  workspace_id UUID NOT NULL,
  doc_id UUID NOT NULL,
  revision BIGINT NOT NULL,
  metadata_revision BIGINT NOT NULL,
  title TEXT NOT NULL,
  public_mode TEXT NOT NULL,
  excerpt_version TEXT NOT NULL,
  policy_revision TEXT NOT NULL,
  payload JSONB NOT NULL,
  asset_revisions JSONB NOT NULL DEFAULT '[]'::jsonb,
  empty BOOLEAN NOT NULL DEFAULT FALSE,
  updated_at TIMESTAMPTZ NOT NULL DEFAULT now(),
  PRIMARY KEY (workspace_id, doc_id),
  CONSTRAINT fk_doc_preview_excerpts_doc
    FOREIGN KEY (doc_id) REFERENCES public.docs(id) ON DELETE CASCADE
);
