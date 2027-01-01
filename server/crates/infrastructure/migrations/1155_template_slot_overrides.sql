-- SPDX-License-Identifier: AGPL-3.0-or-later
-- Sparse operator overrides for Mail and Standard HTML template slots (UT10-03).
-- Zero stock rows are inserted; the table remains empty until an administrator
-- overrides an individual editable slot.
CREATE TABLE IF NOT EXISTS template_slot_overrides (
  scope TEXT NOT NULL CHECK (scope IN ('mail', 'html')),
  slot_path TEXT NOT NULL,
  content_bytes BYTEA NOT NULL,
  sha256 TEXT NOT NULL,
  updated_by UUID REFERENCES users(id) ON DELETE SET NULL,
  updated_at TIMESTAMPTZ NOT NULL DEFAULT now(),
  PRIMARY KEY (scope, slot_path)
);
