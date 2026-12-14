-- SPDX-License-Identifier: AGPL-3.0-or-later
-- Allow `presentation` as a canonical `document_presentation_state.primary_mode`
-- alongside `page` and `edgeless` so presentation decks (created in Myoxus or
-- imported from PowerPoint) carry native presentation identity across the
-- workspace metadata index, navigation chrome, filters, and export pipelines
-- without introducing a separate flag column.

ALTER TABLE public.document_presentation_state
  DROP CONSTRAINT IF EXISTS document_presentation_state_primary_mode_check;

ALTER TABLE public.document_presentation_state
  ADD CONSTRAINT document_presentation_state_primary_mode_check
    CHECK (
      primary_mode IS NULL
      OR primary_mode = ANY (ARRAY['page'::text, 'edgeless'::text, 'presentation'::text])
    );
