-- Seed the built-in `email` business document type for imported or archived
-- e-mail correspondence. Idempotent (`ON CONFLICT (key) DO NOTHING`);
-- `trg_document_type_definition_metadata_epoch` automatically bumps the
-- `reference_values` metadata epoch when inserted.
INSERT INTO public.document_type_definition (
  id,
  key,
  label,
  description,
  icon,
  color,
  is_active,
  is_suggested
)
VALUES (
  '9d7e3a12-4c8b-4e6f-a1b2-7f4e9c2d8105',
  'email',
  'E-Mail',
  'Importierte oder archivierte E-Mail-Korrespondenz.',
  'mail',
  NULL,
  true,
  true
)
ON CONFLICT (key) DO NOTHING;
