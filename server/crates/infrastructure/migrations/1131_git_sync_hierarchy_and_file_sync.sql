-- SPDX-License-Identifier: AGPL-3.0-or-later
-- Git Sync bidirectional Organizer hierarchy, Office/PDF document bindings,
-- run diagnostics, structural conflict payloads, and content-addressed blob
-- extracted search text.

LOCK TABLE git_sync_bindings IN ACCESS EXCLUSIVE MODE;

ALTER TABLE git_sync_bindings
  ADD COLUMN baseline_repo_path TEXT,
  ADD COLUMN baseline_myoxus_path TEXT,
  ADD COLUMN source_format TEXT,
  ADD COLUMN source_blob_key TEXT;

-- Existing document bindings default to Markdown. Backfill `baseline_repo_path`
-- for active baselined rows while leaving `baseline_myoxus_path = NULL` so the
-- first post-upgrade run heals flattened subfolders or seeds casing without
-- spurious renames. File rows keep all four columns NULL.
UPDATE git_sync_bindings
SET source_format = 'markdown',
    baseline_repo_path = CASE
      WHEN NOT tombstone AND baseline_content_hash IS NOT NULL THEN repo_path
      ELSE NULL
    END
WHERE binding_kind = 'document';

SET CONSTRAINTS ALL IMMEDIATE;

ALTER TABLE git_sync_bindings
  DROP CONSTRAINT git_sync_binding_shape,
  ADD CONSTRAINT git_sync_binding_shape CHECK (
    (
      blob_key IS NULL
      AND doc_id IS NOT NULL
      AND sync_id IS NOT NULL
      AND mime_type IS NULL
      AND file_size IS NULL
      AND source_format IS NOT NULL
      AND source_format IN ('markdown', 'docx', 'odt', 'pptx', 'binary_document')
      AND (source_blob_key IS NULL OR (source_format = 'binary_document' AND btrim(source_blob_key) <> ''))
    )
    OR
    (
      blob_key IS NOT NULL
      AND doc_id IS NULL
      AND sync_id IS NULL
      AND mime_type IS NOT NULL
      AND file_size IS NOT NULL
      AND content_hash IS NOT NULL
      AND last_commit_oid IS NULL
      AND structure_hash IS NULL
      AND baseline_content_hash IS NULL
      AND baseline_repo_path IS NULL
      AND baseline_myoxus_path IS NULL
      AND source_format IS NULL
      AND source_blob_key IS NULL
    )
  );

CREATE INDEX idx_git_sync_bindings_source_blob_key
  ON git_sync_bindings (workspace_id, source_blob_key)
  WHERE binding_kind = 'document' AND NOT tombstone AND source_blob_key IS NOT NULL;

CREATE OR REPLACE VIEW git_sync_document_bindings AS
SELECT id, binding_kind, profile_id, workspace_id, doc_id, sync_id, repo_path, last_commit_oid,
       content_hash, structure_hash, tombstone, created_at, updated_at, baseline_content_hash,
       baseline_commit_oid, baseline_myoxus_updated_at, baseline_captured_at,
       baseline_repo_path, baseline_myoxus_path, source_format, source_blob_key
FROM git_sync_bindings WHERE binding_kind = 'document' WITH LOCAL CHECK OPTION;

ALTER VIEW git_sync_document_bindings ALTER COLUMN source_format SET DEFAULT 'markdown';

ALTER TABLE blobs
  ADD COLUMN extracted_search_text TEXT
    CONSTRAINT chk_blobs_extracted_search_text_size
    CHECK (extracted_search_text IS NULL OR octet_length(extracted_search_text) <= 65536);

ALTER TABLE git_sync_profiles
  ADD COLUMN office_sync_mode TEXT NOT NULL DEFAULT 'convert_bidirectional'
    CONSTRAINT chk_git_sync_profiles_office_sync_mode
    CHECK (office_sync_mode IN ('convert_bidirectional', 'attachment_page'));

ALTER TABLE git_sync_runs
  ADD COLUMN files_pulled INT NOT NULL DEFAULT 0,
  ADD COLUMN files_pushed INT NOT NULL DEFAULT 0,
  ADD COLUMN files_deleted INT NOT NULL DEFAULT 0,
  ADD COLUMN files_denied INT NOT NULL DEFAULT 0,
  ADD COLUMN files_warned INT NOT NULL DEFAULT 0,
  ADD COLUMN folders_synced INT NOT NULL DEFAULT 0,
  ADD COLUMN file_diagnostics_json JSONB NOT NULL DEFAULT '[]'::jsonb
    CONSTRAINT chk_git_sync_runs_file_diagnostics_array
    CHECK (jsonb_typeof(file_diagnostics_json) = 'array');

ALTER TABLE git_sync_conflicts
  ADD COLUMN myoxus_repo_path TEXT,
  ADD COLUMN git_repo_path TEXT,
  ADD COLUMN baseline_repo_path TEXT,
  ADD COLUMN myoxus_hash TEXT,
  ADD COLUMN git_hash TEXT;
