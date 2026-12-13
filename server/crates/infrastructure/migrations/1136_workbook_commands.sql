-- SPDX-License-Identifier: AGPL-3.0-or-later
-- Operation receipts deliberately do not pin any package. The original
-- result identity survives undo eviction and cannot replay a stale delta.
CREATE TABLE workbook_command_receipts (
    doc_id uuid NOT NULL REFERENCES document_workbooks(doc_id) ON DELETE CASCADE,
    actor_id uuid NOT NULL,
    operation_id uuid NOT NULL,
    request_sha256 bytea NOT NULL CHECK (octet_length(request_sha256) = 32),
    revision_id uuid NOT NULL,
    changed boolean NOT NULL,
    PRIMARY KEY (doc_id, actor_id, operation_id)
);

-- Earlier schemas reserve the pin table but cannot write undo entries.
-- A pin from before ownership was recorded cannot authorize an undo.
ALTER TABLE workbook_undo_revisions
    ADD COLUMN actor_id uuid,
    ADD COLUMN position bigint GENERATED ALWAYS AS IDENTITY,
    ADD CONSTRAINT workbook_undo_actor_required CHECK (actor_id IS NOT NULL) NOT VALID;
