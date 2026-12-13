-- SPDX-License-Identifier: AGPL-3.0-or-later
-- Existing Content documents remain unchanged. Only an explicit creation
-- transaction may bind a workbook to a document.
CREATE TABLE document_workbooks (
    doc_id uuid PRIMARY KEY REFERENCES docs(id) ON DELETE CASCADE,
    original_revision_id uuid NOT NULL,
    head_revision_id uuid NOT NULL
);

CREATE TABLE workbook_revisions (
    doc_id uuid NOT NULL REFERENCES document_workbooks(doc_id) ON DELETE CASCADE,
    revision_id uuid NOT NULL,
    package bytea NOT NULL CHECK (octet_length(package) BETWEEN 1 AND 33554432),
    package_sha256 bytea GENERATED ALWAYS AS (sha256(package)) STORED,
    sheets jsonb NOT NULL CHECK (jsonb_typeof(sheets) = 'array' AND jsonb_array_length(sheets) BETWEEN 1 AND 256),
    calculation jsonb NOT NULL CHECK (jsonb_typeof(calculation) = 'object'),
    signed boolean NOT NULL,
    created_at timestamptz NOT NULL,
    PRIMARY KEY (doc_id, revision_id)
);

-- Deferral permits a single atomic first insert and a cascading document
-- purge. Neither pointer can ever commit a reference to another document.
ALTER TABLE document_workbooks
    ADD FOREIGN KEY (doc_id, original_revision_id)
        REFERENCES workbook_revisions(doc_id, revision_id) DEFERRABLE INITIALLY DEFERRED,
    ADD FOREIGN KEY (doc_id, head_revision_id)
        REFERENCES workbook_revisions(doc_id, revision_id) DEFERRABLE INITIALLY DEFERRED;

CREATE FUNCTION reject_workbook_revision_update() RETURNS trigger
LANGUAGE plpgsql AS $$
BEGIN
    RAISE EXCEPTION 'workbook revisions are immutable';
END
$$;
CREATE TRIGGER workbook_revisions_immutable BEFORE UPDATE ON workbook_revisions
    FOR EACH ROW EXECUTE FUNCTION reject_workbook_revision_update();

-- Each retained revision counts once even if multiple pointers select it.
CREATE FUNCTION workspace_snapshot_bytes(target_workspace uuid) RETURNS bigint
LANGUAGE sql STABLE AS $$
    SELECT COALESCE((SELECT sum(octet_length(payload)) FROM doc_snapshots WHERE workspace_id = target_workspace), 0)
         + COALESCE((SELECT sum(octet_length(r.package)) FROM workbook_revisions r
                     JOIN docs d ON d.id = r.doc_id WHERE d.workspace_id = target_workspace), 0)
$$;
