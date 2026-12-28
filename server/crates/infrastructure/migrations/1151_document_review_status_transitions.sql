-- SPDX-License-Identifier: AGPL-3.0-or-later
-- Seed missing revision-return transition edges for the built-in `review` and
-- `controlled` document status schemas so formal document review `requestChanges`
-- decisions can transition documents directly into `in_revision` / `under_revision`.
INSERT INTO document_status_transition (
  from_status_id,
  to_status_id,
  required_roles,
  required_metadata_fields,
  creates_version,
  sets_version_kind,
  date_enforcement,
  metadata
)
SELECT f.id, t.id, '{}'::text[], '{}'::text[], 'optional', 'checkpoint', 'warn', '{}'::jsonb
FROM document_status_schema s
JOIN document_status_value f ON f.schema_id = s.id
JOIN document_status_value t ON t.schema_id = s.id
WHERE (s.key = 'review' AND f.key = 'in_review' AND t.key = 'in_revision')
   OR (s.key = 'controlled' AND f.key IN ('technical_review', 'approval_pending') AND t.key = 'under_revision')
ON CONFLICT (from_status_id, to_status_id) DO NOTHING;
