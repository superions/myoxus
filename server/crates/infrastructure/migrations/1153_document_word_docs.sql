-- SPDX-License-Identifier: AGPL-3.0-or-later
-- Native collaborative Text documents (WordCraft / WordDocument):
-- 1. document_word_docs (workspace-scoped only) and immutable document_word_doc_packages.
-- 2. Mutual exclusivity between document_workbooks and document_word_docs.
-- 3. doc_histories package pinning and doc_history_blob_pins historical blob GC pins.
-- 4. Workspace unique object_key snapshot accounting and canonical-lock package release.
-- 5. Cross-Workspace staging/compensation admission for word_doc_package.

CREATE TABLE document_word_docs (
    doc_id uuid PRIMARY KEY REFERENCES docs(id) ON DELETE CASCADE,
    original_package_id uuid NOT NULL,
    head_package_id uuid NOT NULL,
    edited boolean NOT NULL DEFAULT false,
    protected_flags jsonb NOT NULL DEFAULT '{}'::jsonb CHECK (jsonb_typeof(protected_flags) = 'object'),
    created_at timestamptz NOT NULL,
    updated_at timestamptz NOT NULL
);

CREATE FUNCTION enforce_word_doc_workspace_scope() RETURNS trigger
LANGUAGE plpgsql AS $$
DECLARE
    doc_workspace_id uuid;
BEGIN
    SELECT workspace_id INTO doc_workspace_id FROM docs WHERE id = NEW.doc_id;
    IF doc_workspace_id IS NULL THEN
        RAISE EXCEPTION 'word documents require a workspace-scoped document';
    END IF;
    RETURN NEW;
END
$$;

CREATE TRIGGER document_word_docs_require_workspace
    BEFORE INSERT OR UPDATE OF doc_id ON document_word_docs
    FOR EACH ROW EXECUTE FUNCTION enforce_word_doc_workspace_scope();

CREATE FUNCTION prevent_word_doc_workspace_clear() RETURNS trigger
LANGUAGE plpgsql AS $$
BEGIN
    IF EXISTS (SELECT 1 FROM document_word_docs WHERE doc_id = NEW.id) THEN
        RAISE EXCEPTION 'word documents require a workspace-scoped document';
    END IF;
    RETURN NEW;
END
$$;

CREATE TRIGGER docs_word_doc_require_workspace
    BEFORE UPDATE OF workspace_id ON docs
    FOR EACH ROW
    WHEN (OLD.workspace_id IS NOT NULL AND NEW.workspace_id IS NULL)
    EXECUTE FUNCTION prevent_word_doc_workspace_clear();

CREATE TABLE document_word_doc_packages (
    doc_id uuid NOT NULL REFERENCES document_word_docs(doc_id) ON DELETE CASCADE,
    package_id uuid NOT NULL,
    object_key text NOT NULL,
    package_sha256 bytea NOT NULL CHECK (octet_length(package_sha256) = 32),
    package_bytes bigint NOT NULL CHECK (package_bytes BETWEEN 1 AND 104857600),
    source_format text NOT NULL,
    package_flavor text NOT NULL CHECK (package_flavor IN ('docx', 'docm', 'dotx', 'dotm')),
    created_at timestamptz NOT NULL,
    PRIMARY KEY (doc_id, package_id)
);

CREATE INDEX document_word_doc_packages_object_key_idx
    ON document_word_doc_packages (object_key);

ALTER TABLE document_word_docs
    ADD FOREIGN KEY (doc_id, original_package_id)
        REFERENCES document_word_doc_packages(doc_id, package_id) DEFERRABLE INITIALLY DEFERRED,
    ADD FOREIGN KEY (doc_id, head_package_id)
        REFERENCES document_word_doc_packages(doc_id, package_id) DEFERRABLE INITIALLY DEFERRED;

CREATE FUNCTION reject_word_doc_package_update() RETURNS trigger
LANGUAGE plpgsql AS $$
BEGIN
    RAISE EXCEPTION 'word document packages are immutable';
END
$$;

CREATE TRIGGER document_word_doc_packages_immutable
    BEFORE UPDATE ON document_word_doc_packages
    FOR EACH ROW EXECUTE FUNCTION reject_word_doc_package_update();

CREATE FUNCTION enforce_doc_editor_exclusivity() RETURNS trigger
LANGUAGE plpgsql AS $$
BEGIN
    IF TG_TABLE_NAME = 'document_workbooks' THEN
        IF EXISTS (SELECT 1 FROM document_word_docs WHERE doc_id = NEW.doc_id) THEN
            RAISE EXCEPTION 'document % is already bound to a word document', NEW.doc_id;
        END IF;
    ELSIF TG_TABLE_NAME = 'document_word_docs' THEN
        IF EXISTS (SELECT 1 FROM document_workbooks WHERE doc_id = NEW.doc_id) THEN
            RAISE EXCEPTION 'document % is already bound to a workbook', NEW.doc_id;
        END IF;
    END IF;
    RETURN NEW;
END
$$;

CREATE TRIGGER document_workbooks_exclude_word_docs
    BEFORE INSERT OR UPDATE ON document_workbooks
    FOR EACH ROW EXECUTE FUNCTION enforce_doc_editor_exclusivity();

CREATE TRIGGER document_word_docs_exclude_workbooks
    BEFORE INSERT OR UPDATE ON document_word_docs
    FOR EACH ROW EXECUTE FUNCTION enforce_doc_editor_exclusivity();

ALTER TABLE doc_histories
    ADD COLUMN word_doc_package_id uuid,
    ADD COLUMN word_doc_is_original boolean NOT NULL DEFAULT false;

ALTER TABLE doc_histories
    ADD FOREIGN KEY (doc_id, word_doc_package_id)
        REFERENCES document_word_doc_packages(doc_id, package_id) DEFERRABLE INITIALLY DEFERRED;

CREATE INDEX doc_histories_word_doc_package
    ON doc_histories (doc_id, word_doc_package_id)
    WHERE word_doc_package_id IS NOT NULL;

CREATE OR REPLACE FUNCTION workspace_snapshot_bytes(target_workspace uuid) RETURNS bigint
LANGUAGE sql STABLE AS $$
    SELECT COALESCE((SELECT sum(octet_length(payload)) FROM doc_snapshots WHERE workspace_id = target_workspace), 0)
         + COALESCE((SELECT sum(octet_length(r.package)) FROM workbook_revisions r
                     JOIN docs d ON d.id = r.doc_id WHERE d.workspace_id = target_workspace), 0)
         + COALESCE((SELECT sum(u.package_bytes) FROM (
                         SELECT max(p.package_bytes) AS package_bytes
                         FROM document_word_doc_packages p
                         JOIN docs d ON d.id = p.doc_id
                         WHERE d.workspace_id = target_workspace
                         GROUP BY p.object_key
                     ) u), 0)::bigint
$$;

CREATE FUNCTION release_word_doc_package(target_doc uuid, target_package uuid)
RETURNS void LANGUAGE plpgsql AS $$
DECLARE
    scope_id uuid;
    removed_object_key text;
    removed_bytes bigint;
BEGIN
    IF target_package IS NULL THEN
        RETURN;
    END IF;

    SELECT workspace_id INTO scope_id FROM docs WHERE id = target_doc;
    IF scope_id IS NULL THEN
        RETURN;
    END IF;

    -- Canonical lock order: workspace_storage_stats FOR UPDATE BEFORE document_word_docs / packages.
    INSERT INTO workspace_storage_stats (workspace_id, snapshot_size, blob_size)
    SELECT id, 0, 0 FROM workspaces WHERE id = scope_id
    ON CONFLICT (workspace_id) DO NOTHING;
    PERFORM 1 FROM workspace_storage_stats WHERE workspace_id = scope_id FOR UPDATE;

    PERFORM 1 FROM document_word_docs WHERE doc_id = target_doc FOR UPDATE;
    IF NOT FOUND THEN
        RETURN;
    END IF;

    DELETE FROM document_word_doc_packages p
    WHERE p.doc_id = target_doc
      AND p.package_id = target_package
      AND NOT EXISTS (
          SELECT 1 FROM document_word_docs w
          WHERE w.doc_id = target_doc
            AND target_package IN (w.original_package_id, w.head_package_id)
      )
      AND NOT EXISTS (
          SELECT 1 FROM doc_histories h
          WHERE h.doc_id = target_doc
            AND h.word_doc_package_id = target_package
      )
    RETURNING p.object_key, p.package_bytes INTO removed_object_key, removed_bytes;

    IF removed_object_key IS NOT NULL THEN
        IF NOT EXISTS (
            SELECT 1
            FROM document_word_doc_packages p
            JOIN docs d ON d.id = p.doc_id
            WHERE d.workspace_id = scope_id
              AND p.object_key = removed_object_key
        ) THEN
            UPDATE workspace_storage_stats
            SET snapshot_size = GREATEST(0, snapshot_size - removed_bytes),
                updated_at = now()
            WHERE workspace_id = scope_id;
        END IF;
    END IF;
END
$$;

CREATE FUNCTION release_word_doc_pin() RETURNS trigger
LANGUAGE plpgsql AS $$
BEGIN
    IF TG_TABLE_NAME = 'doc_histories' THEN
        PERFORM release_word_doc_package(OLD.doc_id, OLD.word_doc_package_id);
        RETURN OLD;
    ELSIF TG_TABLE_NAME = 'document_word_docs' THEN
        PERFORM release_word_doc_package(NEW.doc_id, OLD.head_package_id);
        RETURN NEW;
    END IF;
    RETURN NULL;
END
$$;

CREATE TRIGGER release_word_doc_history
    AFTER DELETE ON doc_histories
    FOR EACH ROW
    WHEN (OLD.word_doc_package_id IS NOT NULL)
    EXECUTE FUNCTION release_word_doc_pin();

CREATE TRIGGER release_word_doc_head_package
    AFTER UPDATE OF head_package_id ON document_word_docs
    FOR EACH ROW
    WHEN (OLD.head_package_id IS DISTINCT FROM NEW.head_package_id)
    EXECUTE FUNCTION release_word_doc_pin();

CREATE TABLE doc_history_blob_pins (
    doc_id uuid NOT NULL,
    history_id bigint NOT NULL REFERENCES doc_histories(id) ON DELETE CASCADE,
    blob_workspace_id uuid NOT NULL,
    blob_key text NOT NULL,
    PRIMARY KEY (history_id, blob_workspace_id, blob_key)
);

CREATE INDEX doc_history_blob_pins_blob_idx
    ON doc_history_blob_pins (blob_workspace_id, blob_key);

ALTER TABLE workspace_content_operation_staging
    DROP CONSTRAINT workspace_content_operation_staging_resource_kind_check,
    ADD CONSTRAINT workspace_content_operation_staging_resource_kind_check
        CHECK (resource_kind IN ('document', 'database', 'collection', 'folder', 'tag', 'blob', 'word_doc_package'));

ALTER TABLE workspace_content_operation_compensations
    DROP CONSTRAINT workspace_content_operation_compensations_target_kind_check,
    ADD CONSTRAINT workspace_content_operation_compensations_target_kind_check
        CHECK (target_kind IN ('document', 'database', 'collection', 'folder', 'tag', 'blob', 'word_doc_package'));
