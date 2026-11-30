-- SPDX-License-Identifier: AGPL-3.0-or-later
-- Persist instance-local MCP OAuth 2.0 authorization requests/codes,
-- grant bindings to `api_keys`, and single-use refresh-token generations.

CREATE TABLE public.mcp_oauth_authorization_requests (
  id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
  csrf_token_hash TEXT NOT NULL,
  client_id TEXT NOT NULL,
  client_name TEXT NOT NULL,
  client_origin TEXT NOT NULL,
  redirect_uri TEXT NOT NULL,
  resource TEXT NOT NULL,
  state TEXT,
  code_challenge TEXT NOT NULL,
  code_challenge_method TEXT NOT NULL,
  scope_omitted BOOLEAN NOT NULL DEFAULT FALSE,
  requested_scopes TEXT[] NOT NULL DEFAULT '{}'::text[],
  granted_scopes TEXT[] NOT NULL DEFAULT '{}'::text[],
  refresh_allowed BOOLEAN NOT NULL DEFAULT FALSE,
  user_id UUID REFERENCES public.users(id) ON DELETE CASCADE,
  session_id UUID REFERENCES public.sessions(id) ON DELETE CASCADE,
  code_hash TEXT UNIQUE,
  code_issued_at TIMESTAMPTZ,
  consumed_at TIMESTAMPTZ,
  expires_at TIMESTAMPTZ NOT NULL,
  created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
  CONSTRAINT chk_mcp_oauth_auth_req_pkce_s256
    CHECK (code_challenge_method = 'S256'),
  CONSTRAINT chk_mcp_oauth_auth_req_code_requires_user
    CHECK (code_hash IS NULL OR user_id IS NOT NULL)
);

CREATE INDEX idx_mcp_oauth_auth_req_expires_at
  ON public.mcp_oauth_authorization_requests (expires_at);

CREATE INDEX idx_mcp_oauth_auth_req_user_id
  ON public.mcp_oauth_authorization_requests (user_id)
  WHERE user_id IS NOT NULL;

CREATE TABLE public.mcp_oauth_grants (
  id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
  api_key_id UUID NOT NULL UNIQUE REFERENCES public.api_keys(id) ON DELETE CASCADE,
  user_id UUID NOT NULL REFERENCES public.users(id) ON DELETE CASCADE,
  client_id TEXT NOT NULL,
  client_name TEXT NOT NULL,
  client_origin TEXT NOT NULL,
  redirect_uri TEXT NOT NULL,
  resource TEXT NOT NULL,
  requested_scopes TEXT[] NOT NULL DEFAULT '{}'::text[],
  granted_scopes TEXT[] NOT NULL DEFAULT '{}'::text[],
  refresh_allowed BOOLEAN NOT NULL DEFAULT FALSE,
  family_expires_at TIMESTAMPTZ NOT NULL,
  last_refreshed_at TIMESTAMPTZ,
  revoked_at TIMESTAMPTZ,
  revoked_reason TEXT,
  created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
  updated_at TIMESTAMPTZ NOT NULL DEFAULT now()
);

CREATE INDEX idx_mcp_oauth_grants_user_active
  ON public.mcp_oauth_grants (user_id, family_expires_at)
  WHERE revoked_at IS NULL;

CREATE INDEX idx_mcp_oauth_grants_family_expires_at
  ON public.mcp_oauth_grants (family_expires_at);

CREATE TABLE public.mcp_oauth_refresh_tokens (
  id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
  grant_id UUID NOT NULL REFERENCES public.mcp_oauth_grants(id) ON DELETE CASCADE,
  token_hash TEXT NOT NULL UNIQUE,
  generation INTEGER NOT NULL,
  consumed_at TIMESTAMPTZ,
  replaced_by_id UUID REFERENCES public.mcp_oauth_refresh_tokens(id) ON DELETE SET NULL,
  expires_at TIMESTAMPTZ NOT NULL,
  created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
  CONSTRAINT chk_mcp_oauth_refresh_generation_positive
    CHECK (generation >= 1),
  CONSTRAINT uq_mcp_oauth_refresh_grant_generation
    UNIQUE (grant_id, generation)
);

CREATE INDEX idx_mcp_oauth_refresh_tokens_grant_id
  ON public.mcp_oauth_refresh_tokens (grant_id);
