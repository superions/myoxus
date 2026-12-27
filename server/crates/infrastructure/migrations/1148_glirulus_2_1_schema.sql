-- SPDX-License-Identifier: AGPL-3.0-or-later
-- Glirulus 2.1.0 additive schema alignment (mirrors glirulus-postgres migration 011):
-- monotonic fencing generation on sayiir_workflow_claims, BIGINT history_version/version,
-- and partial indexes for AtSignal waits, unconsumed events, and oldest-first dispatch.

ALTER TABLE sayiir_workflow_claims
  ADD COLUMN IF NOT EXISTS generation BIGINT NOT NULL DEFAULT 1;

ALTER TABLE sayiir_workflow_snapshots
  ALTER COLUMN history_version TYPE BIGINT;

ALTER TABLE sayiir_workflow_snapshot_history
  ALTER COLUMN version TYPE BIGINT;

CREATE INDEX IF NOT EXISTS idx_snapshots_atsignal_ready
  ON sayiir_workflow_snapshots (updated_at ASC, instance_id ASC)
  WHERE status = 'InProgress' AND position_kind = 'AtSignal';

CREATE INDEX IF NOT EXISTS idx_events_unconsumed
  ON sayiir_workflow_events (instance_id, signal_name, id)
  WHERE consumed_at IS NULL;

CREATE INDEX IF NOT EXISTS idx_snapshots_dispatch_oldest
  ON sayiir_workflow_snapshots (updated_at ASC, instance_id ASC)
  WHERE status = 'InProgress';

-- Keep the native claim takeover trigger synchronized with explicit Glirulus
-- fencing generations while preserving atomic native execution fences.
CREATE OR REPLACE FUNCTION workspace_automation_runtime_claim_changed() RETURNS trigger
LANGUAGE plpgsql AS $$
BEGIN
  IF TG_OP = 'INSERT' OR NEW.worker_id IS DISTINCT FROM OLD.worker_id
     OR NEW.claimed_at IS DISTINCT FROM OLD.claimed_at
     OR NEW.generation IS DISTINCT FROM OLD.generation THEN
    UPDATE workspace_automation_runs
    SET execution_generation=execution_generation+1, claim_owner=NEW.worker_id::uuid
    WHERE id::text=NEW.instance_id AND accepted_json IS NOT NULL;
  END IF;
  RETURN NEW;
END;
$$;

COMMENT ON TABLE sayiir_workflow_snapshots IS 'myoxus-runtime-schema:2;glirulus:2.1.0';
