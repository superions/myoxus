-- SPDX-License-Identifier: AGPL-3.0-or-later
-- Local TOTP MFA (RFC 6238) credentials and hashed single-use recovery codes.
-- Secrets are sealed at rest by `myoxus_infrastructure::crypto` using `crypto.private_key`.

CREATE TABLE IF NOT EXISTS public.user_mfa_totp (
  user_id UUID PRIMARY KEY REFERENCES public.users(id) ON DELETE CASCADE,
  encrypted_secret BYTEA NOT NULL,
  enabled BOOLEAN NOT NULL DEFAULT FALSE,
  enrolled_at TIMESTAMPTZ NOT NULL DEFAULT now(),
  confirmed_at TIMESTAMPTZ,
  last_used_at TIMESTAMPTZ,
  updated_at TIMESTAMPTZ NOT NULL DEFAULT now()
);

CREATE TABLE IF NOT EXISTS public.user_mfa_recovery_codes (
  id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
  user_id UUID NOT NULL REFERENCES public.users(id) ON DELETE CASCADE,
  code_hash TEXT NOT NULL,
  used_at TIMESTAMPTZ,
  created_at TIMESTAMPTZ NOT NULL DEFAULT now()
);

CREATE INDEX IF NOT EXISTS idx_user_mfa_recovery_codes_user_unused
  ON public.user_mfa_recovery_codes (user_id)
  WHERE used_at IS NULL;

CREATE TRIGGER guard_account_user_id
  BEFORE INSERT OR UPDATE OF user_id ON public.user_mfa_totp
  FOR EACH ROW EXECUTE FUNCTION public.guard_operational_account_reference('user_id');

CREATE TRIGGER guard_account_user_id
  BEFORE INSERT OR UPDATE OF user_id ON public.user_mfa_recovery_codes
  FOR EACH ROW EXECUTE FUNCTION public.guard_operational_account_reference('user_id');
