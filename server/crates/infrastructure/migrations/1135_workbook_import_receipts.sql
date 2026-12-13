-- SPDX-License-Identifier: AGPL-3.0-or-later
-- Keep the key occupied on purge so a delayed retry cannot resurrect content.
-- The FK permits reservation before the first leaf write in the same transaction.
CREATE TABLE workbook_import_receipts (
    workspace_id uuid NOT NULL REFERENCES workspaces(id) ON DELETE CASCADE,
    actor_id uuid NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    operation_id uuid NOT NULL,
    request_sha256 bytea NOT NULL CHECK (octet_length(request_sha256) = 32),
    doc_id uuid REFERENCES document_workbooks(doc_id) ON DELETE SET NULL DEFERRABLE INITIALLY DEFERRED,
    PRIMARY KEY (workspace_id,actor_id,operation_id)
);
CREATE INDEX workbook_import_receipts_doc ON workbook_import_receipts(doc_id) WHERE doc_id IS NOT NULL;
