-- SPDX-License-Identifier: AGPL-3.0-or-later
-- Durable cursor watermark and composite index for cursor-paginated audit export
-- and non-blocking SIEM webhook delivery.

CREATE TABLE IF NOT EXISTS public.audit_siem_watermark (
  id SMALLINT PRIMARY KEY CHECK (id = 1),
  last_created_at TIMESTAMPTZ,
  last_event_id UUID,
  updated_at TIMESTAMPTZ NOT NULL DEFAULT NOW()
);

INSERT INTO public.audit_siem_watermark (id)
VALUES (1)
ON CONFLICT (id) DO NOTHING;

CREATE INDEX IF NOT EXISTS idx_admin_audit_log_created_id
  ON public.admin_audit_log (created_at ASC, id ASC);
