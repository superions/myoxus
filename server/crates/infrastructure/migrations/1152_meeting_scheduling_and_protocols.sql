-- SPDX-License-Identifier: AGPL-3.0-or-later
-- Meeting scheduling assistant & automated meeting protocols (MSA10-01):
-- 1. Opt-in anonymized external calendar free/busy sharing per calendar account.
-- 2. Per-occurrence protocol links on calendar_event_source_links.
-- 3. Recurring advance protocol definitions paired 1:1 with scheduling_schedules
--    and background Glirulus calendar_protocol automation runs.

ALTER TABLE calendar_accounts
  ADD COLUMN share_free_busy boolean NOT NULL DEFAULT false;

CREATE INDEX calendar_accounts_share_free_busy_user_idx
  ON calendar_accounts (user_id)
  WHERE share_free_busy;

ALTER TABLE calendar_event_source_links
  ADD COLUMN occurrence_start timestamptz;

CREATE UNIQUE INDEX calendar_event_source_links_minutes_occurrence_uidx
  ON calendar_event_source_links (event_id, occurrence_start)
  WHERE relation = 'minutes_for' AND occurrence_start IS NOT NULL;

CREATE UNIQUE INDEX calendar_event_source_links_minutes_single_uidx
  ON calendar_event_source_links (event_id)
  WHERE relation = 'minutes_for' AND occurrence_start IS NULL;

CREATE INDEX calendar_event_source_links_event_relation_occurrence_idx
  ON calendar_event_source_links (event_id, relation, occurrence_start);

CREATE TABLE calendar_protocol_definitions (
  id uuid PRIMARY KEY,
  event_id uuid NOT NULL UNIQUE REFERENCES calendar_events(id) ON DELETE CASCADE,
  workspace_id uuid NOT NULL REFERENCES workspaces(id) ON DELETE CASCADE,
  confirmed_by uuid REFERENCES users(id) ON DELETE SET NULL,
  lead_minutes integer NOT NULL DEFAULT 10080 CHECK (lead_minutes >= 0 AND lead_minutes <= 86400),
  template_source_kind text NOT NULL CHECK (template_source_kind IN ('registry_revision', 'workspace_doc')),
  template_revision_id uuid REFERENCES template_revisions(id) ON DELETE SET NULL,
  template_doc_id uuid REFERENCES docs(id) ON DELETE SET NULL,
  folder_id text CHECK (folder_id IS NULL OR (btrim(folder_id) = folder_id AND octet_length(folder_id) BETWEEN 1 AND 512)),
  locale text NOT NULL CHECK (length(locale) BETWEEN 2 AND 32),
  title_pattern text CHECK (title_pattern IS NULL OR length(title_pattern) <= 512),
  created_at timestamptz NOT NULL DEFAULT now(),
  updated_at timestamptz NOT NULL DEFAULT now(),
  CONSTRAINT calendar_protocol_definitions_template_source_check CHECK (
    (template_source_kind = 'registry_revision' AND template_doc_id IS NULL)
    OR (template_source_kind = 'workspace_doc' AND template_revision_id IS NULL)
  )
);

CREATE INDEX calendar_protocol_definitions_workspace_idx
  ON calendar_protocol_definitions (workspace_id, event_id);

-- Deleting a native protocol definition (directly or via event/workspace cascade)
-- atomically removes its paired scheduling_schedules cursor.
CREATE FUNCTION remove_calendar_protocol_schedule() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
  DELETE FROM scheduling_schedules
   WHERE id = OLD.id AND target_json->>'kind' = 'calendar_protocol';
  RETURN NULL;
END $$;

CREATE TRIGGER calendar_protocol_definition_deleted
  AFTER DELETE ON calendar_protocol_definitions
  FOR EACH ROW EXECUTE FUNCTION remove_calendar_protocol_schedule();

ALTER TABLE scheduling_schedules DROP CONSTRAINT scheduling_target_shape;
ALTER TABLE scheduling_schedules ADD CONSTRAINT scheduling_target_shape CHECK (
  jsonb_typeof(target_json)='object' AND octet_length(target_json::text)<=8192
  AND COALESCE(target_json->>'kind' IN ('recurring_task','calendar_master','document_review','document_review_reminder','calendar_reminder','calendar_protocol','database_reminder','git_cron','git_polling','git_rotation','registered_job'),false)
  AND (target_json->>'kind' IN ('calendar_master','calendar_reminder','registered_job') OR workspace_id IS NOT NULL)
  AND (target_json->>'kind'<>'calendar_master' OR
    (next_nominal IS NULL AND next_due_at IS NULL AND next_admission_at IS NULL))
  AND (target_json->>'kind'<>'document_review' OR
    (rule_json IS NULL AND COALESCE(jsonb_typeof(target_json->'enabled')='boolean',false)
      AND target_json->>'document_id' IS NOT NULL AND target_json->>'confirmed_by' IS NOT NULL))
  AND (target_json->>'kind'<>'document_review_reminder' OR
    (rule_json IS NULL AND target_json->>'run_id' IS NOT NULL AND target_json->>'slot' IS NOT NULL))
  AND (target_json->>'kind'<>'calendar_reminder' OR
    (rule_json IS NULL AND target_json->>'definition_id' IS NOT NULL AND target_json->>'event_id' IS NOT NULL))
  AND (target_json->>'kind'<>'calendar_protocol' OR
    (rule_json IS NULL AND target_json->>'definition_id' IS NOT NULL AND target_json->>'event_id' IS NOT NULL))
  AND (target_json->>'kind'<>'database_reminder' OR
    (rule_json IS NULL AND target_json->>'reminder_id' IS NOT NULL))
  AND (target_json->>'kind' NOT IN('git_cron','git_polling') OR
    (rule_json IS NULL AND target_json->>'profile_id' IS NOT NULL
      AND (lifecycle<>'active' OR next_due_at IS NOT NULL)))
  AND (target_json->>'kind'<>'git_rotation' OR
    (rule_json IS NULL AND COALESCE(target_json->>'credential_id'=id::text,false)
      AND target_json->>'source_fingerprint' IS NOT NULL
      AND (lifecycle<>'active' OR next_due_at IS NOT NULL)))
  AND (target_json->>'kind'<>'registered_job' OR
    (workspace_id IS NULL AND actor_id IS NULL AND admission_zone='UTC'
      AND target_json->>'job' IS NOT NULL
      AND ((rule_json IS NULL AND lifecycle='ended') OR
        (COALESCE(rule_json->>'kind'='registered_worker',false)
          AND COALESCE(jsonb_typeof(rule_json#>'{definition,enabled}')='boolean',false)
          AND (lifecycle<>'active' OR (COALESCE((rule_json#>>'{definition,enabled}')::boolean,false) AND next_due_at IS NOT NULL)))))));

ALTER TABLE workspace_automation_runs DROP CONSTRAINT workspace_automation_runs_origin_shape;
ALTER TABLE workspace_automation_runs ADD CONSTRAINT workspace_automation_runs_origin_shape CHECK (
  (origin_kind='rule' AND automation_id IS NOT NULL AND trigger_type IS NOT NULL
    AND trigger_event_json IS NOT NULL AND confirmed_actor_id IS NULL
    AND confirmed_operation IS NULL AND confirmed_request_id IS NULL AND review_actor_id IS NULL AND task_handover_state IS NULL)
  OR (origin_kind='confirmed_context_documents' AND automation_id IS NULL AND trigger_type IS NULL
    AND trigger_event_json IS NULL AND confirmed_actor_id IS NOT NULL
    AND confirmed_operation IS NOT NULL AND confirmed_operation='prepare_documents'
    AND confirmed_request_id IS NOT NULL AND accepted_json IS NOT NULL AND review_actor_id IS NULL AND task_handover_state IS NULL)
  OR (origin_kind='document_review' AND automation_id IS NULL AND trigger_type IS NULL
    AND trigger_event_json IS NULL AND confirmed_actor_id IS NULL
    AND confirmed_operation IS NULL AND confirmed_request_id IS NULL
    AND review_actor_id IS NOT NULL AND review_request_id IS NOT NULL
    AND review_task_id IS NOT NULL AND review_follow_up_id IS NOT NULL
    AND review_wait_id IS NOT NULL AND length(review_wait_id)>0
    AND review_deadline_at IS NOT NULL AND accepted_json IS NOT NULL AND task_handover_state IS NULL)
  OR (origin_kind='task_handover' AND automation_id IS NULL AND trigger_type IS NULL
    AND trigger_event_json IS NULL AND confirmed_actor_id IS NOT NULL
    AND confirmed_operation IS NOT NULL AND confirmed_operation='task_handover'
    AND confirmed_request_id IS NOT NULL AND accepted_json IS NOT NULL
    AND review_actor_id IS NULL AND task_handover_state IS NOT NULL)
  OR (origin_kind='task_maintenance' AND automation_id IS NULL AND trigger_type IS NULL
    AND trigger_event_json IS NULL AND confirmed_actor_id IS NOT NULL
    AND confirmed_operation IS NOT NULL AND confirmed_operation='task_maintenance'
    AND confirmed_request_id IS NOT NULL AND accepted_json IS NOT NULL
    AND review_actor_id IS NULL AND task_handover_state IS NULL)
  OR (origin_kind='workspace_setup' AND automation_id IS NULL AND trigger_type IS NULL
    AND trigger_event_json IS NULL AND confirmed_actor_id IS NOT NULL
    AND confirmed_operation IS NOT NULL AND confirmed_operation='create_workspace'
    AND confirmed_request_id IS NOT NULL AND accepted_json IS NOT NULL
    AND review_actor_id IS NULL AND task_handover_state IS NULL)
  OR (origin_kind='recurring_task' AND automation_id IS NULL AND trigger_type IS NULL
    AND trigger_event_json IS NULL AND confirmed_actor_id IS NOT NULL
    AND confirmed_operation IS NULL AND confirmed_request_id IS NULL
    AND review_actor_id IS NULL AND task_handover_state IS NULL AND accepted_json IS NOT NULL)
  OR (origin_kind='calendar_protocol' AND automation_id IS NULL AND trigger_type IS NULL
    AND trigger_event_json IS NULL AND confirmed_actor_id IS NOT NULL
    AND confirmed_operation IS NULL AND confirmed_request_id IS NULL
    AND review_actor_id IS NULL AND task_handover_state IS NULL AND accepted_json IS NOT NULL)
);

ALTER TABLE workspace_automation_runs DROP CONSTRAINT workspace_automation_scheduling_origin;
ALTER TABLE workspace_automation_runs ADD CONSTRAINT workspace_automation_scheduling_origin CHECK (
  (origin_kind='recurring_task' AND scheduling_occurrence_id IS NOT NULL
    AND accepted_json->'recurringTask' IS NOT NULL)
  OR (origin_kind='calendar_protocol' AND scheduling_occurrence_id IS NOT NULL
    AND accepted_json->'calendarProtocol' IS NOT NULL)
  OR (origin_kind='document_review' AND
    ((scheduling_occurrence_id IS NULL AND accepted_json#>>'{documentReview,plan,sourceMetadataDeadline}' IS NULL)
      OR (scheduling_occurrence_id IS NOT NULL AND accepted_json#>>'{documentReview,plan,sourceMetadataDeadline}' IS NOT NULL)))
  OR (origin_kind NOT IN ('recurring_task','calendar_protocol','document_review') AND scheduling_occurrence_id IS NULL));

DROP INDEX workspace_automation_scheduling_generation;
ALTER TABLE workspace_automation_runs DROP CONSTRAINT scheduling_run_generation;
ALTER TABLE workspace_automation_runs DROP COLUMN scheduling_generation;
ALTER TABLE workspace_automation_runs ADD COLUMN scheduling_generation bigint
  GENERATED ALWAYS AS (CASE
    WHEN origin_kind='recurring_task' THEN (accepted_json#>>'{recurringTask,generation}')::bigint
    WHEN origin_kind='document_review' THEN (accepted_json#>>'{documentReview,schedulingGeneration}')::bigint
    WHEN origin_kind='calendar_protocol' THEN (accepted_json#>>'{calendarProtocol,schedulingGeneration}')::bigint
  END) STORED;
ALTER TABLE workspace_automation_runs ADD CONSTRAINT scheduling_run_generation CHECK (
  (scheduling_occurrence_id IS NULL AND scheduling_generation IS NULL)
  OR (scheduling_occurrence_id IS NOT NULL AND scheduling_generation IS NOT NULL AND scheduling_generation>0));
CREATE UNIQUE INDEX workspace_automation_scheduling_generation
  ON workspace_automation_runs(scheduling_occurrence_id,scheduling_generation)
  WHERE scheduling_occurrence_id IS NOT NULL;
