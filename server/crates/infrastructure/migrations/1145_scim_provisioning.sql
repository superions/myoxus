-- SPDX-License-Identifier: AGPL-3.0-or-later
-- SCIM 2.0 (RFC 7643/7644) bearer tokens and external-ID mappings for users
-- and organization units (groups).

CREATE TABLE IF NOT EXISTS public.scim_tokens (
  id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
  label TEXT NOT NULL,
  token_prefix TEXT NOT NULL,
  token_hash TEXT NOT NULL UNIQUE,
  created_by UUID REFERENCES public.users(id) ON DELETE SET NULL,
  created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
  last_used_at TIMESTAMPTZ,
  revoked_at TIMESTAMPTZ
);

CREATE INDEX IF NOT EXISTS idx_scim_tokens_active
  ON public.scim_tokens (created_at DESC)
  WHERE revoked_at IS NULL;

-- Note: `scim_tokens.created_by` intentionally carries NO operational-account
-- trigger so historical creator attribution remains intact across account
-- deletion per `1024_terminal_account_identity.sql`.

CREATE TABLE IF NOT EXISTS public.scim_user_mappings (
  id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
  external_id TEXT NOT NULL UNIQUE,
  user_id UUID NOT NULL UNIQUE REFERENCES public.users(id) ON DELETE CASCADE,
  created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
  updated_at TIMESTAMPTZ NOT NULL DEFAULT now()
);

CREATE TRIGGER guard_account_user_id
  BEFORE INSERT OR UPDATE OF user_id ON public.scim_user_mappings
  FOR EACH ROW EXECUTE FUNCTION public.guard_operational_account_reference('user_id');

CREATE TABLE IF NOT EXISTS public.scim_group_mappings (
  id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
  external_id TEXT UNIQUE,
  organization_unit_id UUID NOT NULL UNIQUE REFERENCES public.organization_unit(id) ON DELETE CASCADE,
  created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
  updated_at TIMESTAMPTZ NOT NULL DEFAULT now()
);
