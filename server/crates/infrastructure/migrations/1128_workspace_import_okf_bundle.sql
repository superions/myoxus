-- SPDX-License-Identifier: AGPL-3.0-or-later

-- Extend workspace_imports for OKF v0.3 bundle imports targeting either a new
-- workspace (Mode c) or an existing workspace / folder subtree (Mode a).
ALTER TABLE public.workspace_imports
  DROP CONSTRAINT IF EXISTS workspace_imports_selected_format_check,
  ADD CONSTRAINT workspace_imports_selected_format_check
    CHECK (selected_format IN ('auto', 'obsidian_zip', 'okf_bundle')),
  ADD COLUMN IF NOT EXISTS target_mode text NOT NULL DEFAULT 'new_workspace',
  ADD COLUMN IF NOT EXISTS target_folder_id text,
  ADD COLUMN IF NOT EXISTS placement_mode text NOT NULL DEFAULT 'new_subfolder';

ALTER TABLE public.workspace_imports
  DROP CONSTRAINT IF EXISTS workspace_imports_target_mode_check,
  ADD CONSTRAINT workspace_imports_target_mode_check
    CHECK (target_mode IN ('new_workspace', 'existing_workspace')),
  DROP CONSTRAINT IF EXISTS workspace_imports_placement_mode_check,
  ADD CONSTRAINT workspace_imports_placement_mode_check
    CHECK (placement_mode IN ('new_subfolder', 'direct')),
  DROP CONSTRAINT IF EXISTS workspace_imports_existing_target_guard,
  ADD CONSTRAINT workspace_imports_existing_target_guard
    CHECK (
      target_mode <> 'existing_workspace'
      OR target_workspace_id IS NOT NULL
      OR status IN ('succeeded', 'failed', 'cancelled', 'expired')
    ),
  DROP CONSTRAINT IF EXISTS workspace_imports_existing_format_guard,
  ADD CONSTRAINT workspace_imports_existing_format_guard
    CHECK (target_mode <> 'existing_workspace' OR selected_format = 'okf_bundle'),
  DROP CONSTRAINT IF EXISTS workspace_imports_new_workspace_folder_guard,
  ADD CONSTRAINT workspace_imports_new_workspace_folder_guard
    CHECK (target_mode <> 'new_workspace' OR target_folder_id IS NULL);

CREATE OR REPLACE FUNCTION public.cancel_existing_workspace_imports_on_workspace_delete()
RETURNS trigger
LANGUAGE plpgsql
AS $$
BEGIN
  UPDATE public.workspace_imports
     SET status = 'cancelled',
         queued_operation = NULL,
         error_code = COALESCE(error_code, 'MIX_WORKSPACE_IMPORT_CANCELLED'),
         error_message = COALESCE(error_message, 'target workspace was deleted'),
         updated_at = now()
   WHERE target_workspace_id = OLD.id
     AND target_mode = 'existing_workspace'
     AND status NOT IN ('succeeded', 'failed', 'cancelled', 'expired');
  RETURN OLD;
END;
$$;

DROP TRIGGER IF EXISTS trg_workspaces_cancel_existing_imports_on_delete ON public.workspaces;
CREATE TRIGGER trg_workspaces_cancel_existing_imports_on_delete
  BEFORE DELETE ON public.workspaces
  FOR EACH ROW
  EXECUTE FUNCTION public.cancel_existing_workspace_imports_on_workspace_delete();
