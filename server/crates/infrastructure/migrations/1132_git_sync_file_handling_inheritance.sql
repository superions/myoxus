-- SPDX-License-Identifier: AGPL-3.0-or-later
-- Git Sync Admin->Workspace file-handling policy inheritance.
--
-- Makes `git_sync_profiles.office_sync_mode` a nullable workspace override
-- (`NULL` = inherit live Admin `git_sync.default_office_sync_mode`) with
-- three values (`convert_documents_only`, `convert_all`, `attachment_page`),
-- migrating prior default `'convert_bidirectional'` rows to `NULL` while
-- preserving explicit `'attachment_page'` overrides.
-- Adds nullable `git_sync_profiles.standalone_file_mode` (`NULL` = inherit
-- live Admin `git_sync.default_standalone_file_mode`) with values
-- (`attachment_pages`, `documents_only`, `raw_files`).

ALTER TABLE git_sync_profiles
  DROP CONSTRAINT chk_git_sync_profiles_office_sync_mode;

ALTER TABLE git_sync_profiles
  ALTER COLUMN office_sync_mode DROP NOT NULL,
  ALTER COLUMN office_sync_mode SET DEFAULT NULL;

UPDATE git_sync_profiles
SET office_sync_mode = NULL
WHERE office_sync_mode = 'convert_bidirectional';

ALTER TABLE git_sync_profiles
  ADD CONSTRAINT chk_git_sync_profiles_office_sync_mode
    CHECK (
      office_sync_mode IS NULL
      OR office_sync_mode IN ('convert_documents_only', 'convert_all', 'attachment_page')
    ),
  ADD COLUMN standalone_file_mode TEXT DEFAULT NULL
    CONSTRAINT chk_git_sync_profiles_standalone_file_mode
    CHECK (
      standalone_file_mode IS NULL
      OR standalone_file_mode IN ('attachment_pages', 'documents_only', 'raw_files')
    );
