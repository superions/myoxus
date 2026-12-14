-- SPDX-License-Identifier: AGPL-3.0-or-later
-- A Page editor can register links to a read-only source. Keep a head-local
-- extension of its sheet metadata until the next immutable XLSX revision.
-- The same capture/undo locks freeze that extension with the old revision.
ALTER TABLE document_workbooks
  ADD COLUMN linked_sheets jsonb,
  ADD COLUMN anchor_epoch bigint NOT NULL DEFAULT 0;
ALTER TABLE doc_histories ADD COLUMN workbook_linked_sheets jsonb;
ALTER TABLE workbook_undo_revisions
  ADD COLUMN linked_sheets jsonb,
  ADD COLUMN edit_target jsonb;

CREATE FUNCTION workbook_content_hash(target_doc uuid, target_revision uuid, linked_sheets jsonb)
RETURNS bytea LANGUAGE sql STABLE AS $$
    SELECT sha256(package_sha256 || convert_to(jsonb_build_array(
      COALESCE(linked_sheets, sheets), calculation, signed)::text,'UTF8'))
    FROM workbook_revisions WHERE doc_id=target_doc AND revision_id=target_revision
$$;
