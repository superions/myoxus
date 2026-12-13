-- SPDX-License-Identifier: AGPL-3.0-or-later

-- Allow Mode (a) cleanup retries (`queued_operation = 'cleanup'`) to run and
-- transition through `queued`/`running` after `target_workspace_id` has been
-- cleared by target workspace deletion, and ensure the workspace-delete
-- trigger never overwrites or cancels active/queued cleanup jobs.

ALTER TABLE public.workspace_imports
  DROP CONSTRAINT IF EXISTS workspace_imports_existing_target_guard,
  ADD CONSTRAINT workspace_imports_existing_target_guard
    CHECK (
      target_mode <> 'existing_workspace'
      OR target_workspace_id IS NOT NULL
      OR status IN ('succeeded', 'failed', 'cancelled', 'expired', 'cleanup_required')
      OR (status = 'running' AND cancel_requested)
      OR (status IN ('queued', 'running') AND queued_operation = 'cleanup')
    );

CREATE OR REPLACE FUNCTION public.cancel_existing_workspace_imports_on_workspace_delete()
RETURNS trigger
LANGUAGE plpgsql
AS $$
BEGIN
  -- Running non-cleanup workers may have staged uncommitted blobs; flag
  -- `cancel_requested` without clobbering `status = 'running'` so the worker
  -- compensates cleanly and can still record `cleanup_required` on failure.
  -- Active cleanup jobs (`queued_operation = 'cleanup'`) must not be cancelled.
  UPDATE public.workspace_imports
     SET cancel_requested = true,
         error_code = COALESCE(error_code, 'MIX_WORKSPACE_IMPORT_CANCELLED'),
         error_message = COALESCE(error_message, 'target workspace was deleted'),
         updated_at = now()
   WHERE target_workspace_id = OLD.id
     AND target_mode = 'existing_workspace'
     AND status = 'running'
     AND queued_operation IS DISTINCT FROM 'cleanup';

  -- Non-running pre-commit imports have no active Phase 1 blob staging; cancel
  -- immediately while preserving `cleanup_required` rows and queued cleanups.
  UPDATE public.workspace_imports
     SET status = 'cancelled',
         cancel_requested = true,
         queued_operation = NULL,
         error_code = COALESCE(error_code, 'MIX_WORKSPACE_IMPORT_CANCELLED'),
         error_message = COALESCE(error_message, 'target workspace was deleted'),
         updated_at = now()
   WHERE target_workspace_id = OLD.id
     AND target_mode = 'existing_workspace'
     AND status NOT IN ('succeeded', 'failed', 'cancelled', 'expired', 'cleanup_required', 'running')
     AND queued_operation IS DISTINCT FROM 'cleanup';

  RETURN OLD;
END;
$$;
