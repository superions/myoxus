-- SPDX-License-Identifier: AGPL-3.0-or-later
-- Page history stays unchanged. Before native history support, a workbook can
-- only have its first package. Bind any such captures to that exact revision.
ALTER TABLE doc_histories ADD COLUMN workbook_revision_id uuid;
UPDATE doc_histories h SET workbook_revision_id=w.original_revision_id
    FROM document_workbooks w WHERE w.doc_id=h.doc_id;
ALTER TABLE doc_histories ADD FOREIGN KEY (doc_id,workbook_revision_id)
    REFERENCES workbook_revisions(doc_id,revision_id) DEFERRABLE INITIALLY DEFERRED;
CREATE INDEX doc_histories_workbook_revision ON doc_histories(doc_id,workbook_revision_id)
    WHERE workbook_revision_id IS NOT NULL;

-- The combined undo and redo window can pin at most 50 packages per document.
CREATE TABLE workbook_undo_revisions (
    doc_id uuid NOT NULL REFERENCES document_workbooks(doc_id) ON DELETE CASCADE,
    slot smallint NOT NULL CHECK (slot BETWEEN 0 AND 49),
    revision_id uuid NOT NULL,
    redo boolean NOT NULL,
    PRIMARY KEY (doc_id,slot),
    FOREIGN KEY (doc_id,revision_id) REFERENCES workbook_revisions(doc_id,revision_id)
        DEFERRABLE INITIALLY DEFERRED
);

-- Compare actual state, independent of the random identity of a restore.
CREATE FUNCTION workbook_content_hash(target_doc uuid, target_revision uuid)
RETURNS bytea LANGUAGE sql STABLE STRICT AS $$
    SELECT sha256(package_sha256 || convert_to(jsonb_build_array(sheets,calculation,signed)::text,'UTF8'))
    FROM workbook_revisions WHERE doc_id=target_doc AND revision_id=target_revision
$$;

-- Retention, explicit deletion and undo eviction share the same last-reference
-- check. Whole-document deletion uses the enclosing document transaction.
CREATE FUNCTION release_workbook_revision(target_doc uuid, target_revision uuid)
RETURNS void LANGUAGE plpgsql AS $$
DECLARE
    scope_id uuid;
    removed_bytes bigint;
BEGIN
    SELECT workspace_id INTO scope_id FROM docs WHERE id=target_doc;
    IF scope_id IS NULL THEN RETURN; END IF;
    PERFORM 1 FROM document_workbooks WHERE doc_id=target_doc FOR UPDATE;
    IF NOT FOUND THEN RETURN; END IF;
    DELETE FROM workbook_revisions r
    WHERE r.doc_id=target_doc AND r.revision_id=target_revision
      AND NOT EXISTS (SELECT 1 FROM document_workbooks w WHERE w.doc_id=target_doc
          AND target_revision IN (w.original_revision_id,w.head_revision_id))
      AND NOT EXISTS (SELECT 1 FROM doc_histories h WHERE h.doc_id=target_doc AND h.workbook_revision_id=target_revision)
      AND NOT EXISTS (SELECT 1 FROM workbook_undo_revisions u WHERE u.doc_id=target_doc AND u.revision_id=target_revision)
    RETURNING octet_length(r.package) INTO removed_bytes;
    IF removed_bytes IS NOT NULL THEN
        UPDATE workspace_storage_stats SET snapshot_size=snapshot_size-removed_bytes,updated_at=now()
        WHERE workspace_id=scope_id;
    END IF;
END
$$;
CREATE FUNCTION release_workbook_pin() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
    IF TG_TABLE_NAME='doc_histories' THEN
        PERFORM release_workbook_revision(OLD.doc_id,OLD.workbook_revision_id);
    ELSE
        PERFORM release_workbook_revision(OLD.doc_id,OLD.revision_id);
    END IF;
    RETURN OLD;
END
$$;
CREATE TRIGGER release_workbook_history AFTER DELETE ON doc_histories
    FOR EACH ROW WHEN (OLD.workbook_revision_id IS NOT NULL) EXECUTE FUNCTION release_workbook_pin();
CREATE TRIGGER release_workbook_undo AFTER DELETE ON workbook_undo_revisions
    FOR EACH ROW EXECUTE FUNCTION release_workbook_pin();
