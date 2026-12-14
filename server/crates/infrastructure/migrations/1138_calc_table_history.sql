-- SPDX-License-Identifier: AGPL-3.0-or-later
-- Bind historical Page Calc Table embeds to the exact workbook revision and
-- resolved selection captured with that Page history entry. Retain each
-- referenced revision strictly for the life of the capture without blocking
-- permanent deletion of the source workbook.
CREATE TABLE doc_history_calc_embeds (
    history_id bigint NOT NULL REFERENCES doc_histories(id) ON DELETE CASCADE,
    block_id text NOT NULL,
    workbook_doc_id uuid NOT NULL,
    workbook_revision_id uuid NOT NULL,
    anchor_id uuid NOT NULL,
    selection jsonb NOT NULL CHECK (jsonb_typeof(selection) = 'object'),
    PRIMARY KEY (history_id, block_id),
    FOREIGN KEY (workbook_doc_id, workbook_revision_id)
        REFERENCES workbook_revisions(doc_id, revision_id) ON DELETE CASCADE
);

CREATE INDEX doc_history_calc_embeds_workbook_revision
    ON doc_history_calc_embeds(workbook_doc_id, workbook_revision_id);

CREATE OR REPLACE FUNCTION release_workbook_revision(target_doc uuid, target_revision uuid)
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
      AND NOT EXISTS (SELECT 1 FROM doc_history_calc_embeds e WHERE e.workbook_doc_id=target_doc AND e.workbook_revision_id=target_revision)
    RETURNING octet_length(r.package) INTO removed_bytes;
    IF removed_bytes IS NOT NULL THEN
        UPDATE workspace_storage_stats SET snapshot_size=snapshot_size-removed_bytes,updated_at=now()
        WHERE workspace_id=scope_id;
    END IF;
END
$$;

CREATE OR REPLACE FUNCTION release_workbook_pin() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
    IF TG_TABLE_NAME='doc_histories' THEN
        PERFORM release_workbook_revision(OLD.doc_id,OLD.workbook_revision_id);
    ELSIF TG_TABLE_NAME='doc_history_calc_embeds' THEN
        PERFORM release_workbook_revision(OLD.workbook_doc_id,OLD.workbook_revision_id);
    ELSE
        PERFORM release_workbook_revision(OLD.doc_id,OLD.revision_id);
    END IF;
    RETURN OLD;
END
$$;

CREATE TRIGGER release_workbook_calc_history AFTER DELETE ON doc_history_calc_embeds
    FOR EACH ROW EXECUTE FUNCTION release_workbook_pin();
