-- SPDX-License-Identifier: AGPL-3.0-or-later
-- Partial index backing DatabaseTaskSummary follow-up review role lookup on
-- workspace_automation_runs without scanning workspace review history per row.
CREATE INDEX IF NOT EXISTS workspace_automation_review_follow_up
  ON workspace_automation_runs (workspace_id, review_follow_up_id)
  WHERE origin_kind = 'document_review' AND review_follow_up_id IS NOT NULL;
