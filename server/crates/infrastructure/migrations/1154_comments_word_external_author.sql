-- SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
-- SPDX-License-Identifier: AGPL-3.0-or-later

-- Allow imported Word (.docx) comments authored by external users without a
-- Myoxus account, and store stable Word durable comment identifiers per doc.
-- Enforces the exact invariant: either author_id (registered user) OR
-- external_author (JSON object) is present, never both and never neither.

ALTER TABLE public.comments
  ALTER COLUMN author_id DROP NOT NULL;

ALTER TABLE public.comments
  ADD COLUMN external_author jsonb,
  ADD COLUMN word_durable_id text;

ALTER TABLE public.comments
  ADD CONSTRAINT comments_author_or_external_check
  CHECK (
    (author_id IS NOT NULL) <> (external_author IS NOT NULL)
    AND (external_author IS NULL OR jsonb_typeof(external_author) = 'object')
  );

CREATE UNIQUE INDEX comments_doc_word_durable_id_uidx
  ON public.comments (doc_id, word_durable_id)
  WHERE word_durable_id IS NOT NULL;
