-- SPDX-License-Identifier: AGPL-3.0-or-later
-- Passkeys / WebAuthn (FIDO2) public-key credentials per user account.

CREATE TABLE IF NOT EXISTS public.user_webauthn_credentials (
  id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
  user_id UUID NOT NULL REFERENCES public.users(id) ON DELETE CASCADE,
  credential_id BYTEA NOT NULL UNIQUE,
  public_key_cose BYTEA NOT NULL,
  sign_count BIGINT NOT NULL DEFAULT 0 CHECK (sign_count >= 0),
  aaguid TEXT,
  transports TEXT[] NOT NULL DEFAULT '{}',
  label TEXT NOT NULL DEFAULT '',
  created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
  last_used_at TIMESTAMPTZ
);

CREATE INDEX IF NOT EXISTS idx_user_webauthn_credentials_user_id
  ON public.user_webauthn_credentials (user_id);

CREATE TRIGGER guard_account_user_id
  BEFORE INSERT OR UPDATE OF user_id ON public.user_webauthn_credentials
  FOR EACH ROW EXECUTE FUNCTION public.guard_operational_account_reference('user_id');
