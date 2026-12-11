-- SPDX-License-Identifier: AGPL-3.0-or-later
-- Introduce canonical technical document classification (`docs.doc_kind`),
-- enforce single-truth system/template/guide invariants, exempt non-business
-- kinds from business-metadata defaults, and cut over `document_template_state`
-- to hold active templates only.

-- (a) Normalize legacy workspace-root rows whose surrogate key matches workspace_id.
UPDATE public.docs
SET is_workspace_root = true
WHERE id = workspace_id
  AND NOT is_workspace_root;

-- (b) Add `docs.doc_kind` and backfill existing system rows before attaching constraints.
ALTER TABLE public.docs
  ADD COLUMN doc_kind TEXT NOT NULL DEFAULT 'content';

UPDATE public.docs
SET doc_kind = 'system'
WHERE is_workspace_root
   OR COALESCE(id = workspace_id, false)
   OR userspace_owner_id IS NOT NULL
   OR external_id LIKE 'db$%'
   OR external_id LIKE 'userdata$%';

-- (e.1) Clean legacy `document_template_state` markers and backfill `guide`/`template`
-- on `docs.doc_kind` before tightening table constraints and installing update guards.
DO $$
DECLARE
  retired_count BIGINT;
BEGIN
  SELECT COUNT(*) INTO retired_count
  FROM public.document_template_state
  WHERE state = 'retired';

  IF retired_count > 0 THEN
    RAISE NOTICE 'DKO-01 migration cleaning % legacy retired rows from document_template_state', retired_count;
    DELETE FROM public.document_template_state
    WHERE state = 'retired';
  END IF;
END;
$$;

UPDATE public.docs d
SET doc_kind = 'guide'
FROM public.document_template_state dts
WHERE dts.doc_id = d.id
  AND dts.state = 'guide'
  AND d.doc_kind <> 'system';

UPDATE public.docs d
SET doc_kind = 'template'
FROM public.document_template_state dts
WHERE dts.doc_id = d.id
  AND dts.state IN ('seeded', 'managed', 'detached')
  AND d.doc_kind <> 'system';

DELETE FROM public.document_template_state
WHERE state IN ('guide', 'none')
   OR EXISTS (
     SELECT 1
     FROM public.docs d
     WHERE d.id = document_template_state.doc_id
       AND d.doc_kind = 'system'
   );

-- (b) Constraints, composite keys for downstream typed foreign keys, and live-kind index.
ALTER TABLE public.docs
  ADD CONSTRAINT docs_doc_kind_check CHECK (
    doc_kind IN ('content', 'overview', 'database_row', 'template', 'guide', 'system', 'internal')
  ),
  ADD CONSTRAINT docs_system_kind_invariant CHECK (
    (doc_kind = 'system') = (
      is_workspace_root
      OR COALESCE(id = workspace_id, false)
      OR userspace_owner_id IS NOT NULL
      OR external_id LIKE 'db$%'
      OR external_id LIKE 'userdata$%'
    )
  ),
  ADD CONSTRAINT docs_id_doc_kind_key UNIQUE (id, doc_kind),
  ADD CONSTRAINT docs_id_workspace_id_doc_kind_key UNIQUE (id, workspace_id, doc_kind);

CREATE INDEX idx_docs_workspace_live_kind
  ON public.docs (workspace_id, doc_kind, updated_at DESC, id DESC)
  WHERE workspace_id IS NOT NULL AND deleted_at IS NULL AND NOT blocked;

-- (e.2) Tighten `document_template_state` to active templates only and bind it 1:1
-- to `docs(id, doc_kind = 'template')` via a deferrable composite FK plus deferred
-- reverse constraint triggers locking `docs` -> `document_template_state` FOR SHARE.
ALTER TABLE public.document_template_state
  ALTER COLUMN state SET DEFAULT 'managed',
  DROP CONSTRAINT document_template_state_state_check,
  ADD CONSTRAINT document_template_state_state_check
    CHECK (state IN ('seeded', 'managed', 'detached')),
  ADD COLUMN doc_kind TEXT NOT NULL DEFAULT 'template',
  ADD CONSTRAINT document_template_state_doc_kind_check
    CHECK (doc_kind = 'template'),
  DROP CONSTRAINT document_template_state_doc_id_fkey,
  ADD CONSTRAINT document_template_state_doc_id_doc_kind_fkey
    FOREIGN KEY (doc_id, doc_kind)
    REFERENCES public.docs (id, doc_kind)
    ON DELETE CASCADE
    ON UPDATE NO ACTION
    DEFERRABLE INITIALLY DEFERRED;

CREATE FUNCTION public.docs_assert_template_state_exists() RETURNS trigger
LANGUAGE plpgsql AS $$
DECLARE
  current_kind TEXT;
BEGIN
  -- Parent-then-child FOR SHARE lock order prevents READ COMMITTED write skew
  -- and deadlocks with concurrent `document_template_state` mutations.
  SELECT doc_kind INTO current_kind
  FROM public.docs
  WHERE id = NEW.id
  FOR SHARE;

  IF current_kind = 'template' THEN
    PERFORM 1
    FROM public.document_template_state
    WHERE doc_id = NEW.id
    FOR SHARE;

    IF NOT FOUND THEN
      RAISE EXCEPTION 'template document % requires a document_template_state row', NEW.id
        USING ERRCODE = '23514';
    END IF;
  END IF;

  RETURN NULL;
END;
$$;

CREATE CONSTRAINT TRIGGER trg_docs_assert_template_state_exists
  AFTER INSERT OR UPDATE OF doc_kind ON public.docs
  DEFERRABLE INITIALLY DEFERRED
  FOR EACH ROW
  WHEN (NEW.doc_kind = 'template')
  EXECUTE FUNCTION public.docs_assert_template_state_exists();

CREATE FUNCTION public.document_template_state_assert_not_orphaned_template() RETURNS trigger
LANGUAGE plpgsql AS $$
DECLARE
  current_kind TEXT;
BEGIN
  IF TG_OP = 'UPDATE' AND OLD.doc_id IS NOT DISTINCT FROM NEW.doc_id THEN
    RETURN NULL;
  END IF;

  -- Lock `docs` before `document_template_state` to match `docs_assert_template_state_exists`.
  SELECT doc_kind INTO current_kind
  FROM public.docs
  WHERE id = OLD.doc_id
  FOR SHARE;

  IF current_kind = 'template' THEN
    PERFORM 1
    FROM public.document_template_state
    WHERE doc_id = OLD.doc_id
    FOR SHARE;

    IF NOT FOUND THEN
      RAISE EXCEPTION 'cannot delete document_template_state while docs.doc_kind is template for document %', OLD.doc_id
        USING ERRCODE = '23514';
    END IF;
  END IF;

  RETURN NULL;
END;
$$;

CREATE CONSTRAINT TRIGGER trg_document_template_state_assert_not_orphaned_template
  AFTER DELETE OR UPDATE OF doc_id ON public.document_template_state
  DEFERRABLE INITIALLY DEFERRED
  FOR EACH ROW
  EXECUTE FUNCTION public.document_template_state_assert_not_orphaned_template();

-- (c) Trigger execution order on `public.docs` INSERT is alphabetical:
--   1. `docs_01_materialize_external_id` (ensures non-empty `external_id`)
--   2. `docs_02_classify_system_doc_kind` (normalizes root flag & sets `doc_kind = 'system'`)
--   3. `trg_docs_materialize_metadata_defaults_on_insert` (skips non-business kinds)
--   4. `trg_docs_reject_template_document_type`
ALTER TRIGGER docs_materialize_external_id_before_insert ON public.docs
  RENAME TO docs_01_materialize_external_id;

CREATE FUNCTION public.docs_classify_system_doc_kind() RETURNS trigger
LANGUAGE plpgsql AS $$
BEGIN
  IF NEW.workspace_id IS NOT NULL AND NEW.id = NEW.workspace_id THEN
    NEW.is_workspace_root := true;
  END IF;

  IF NEW.is_workspace_root
    OR COALESCE(NEW.id = NEW.workspace_id, false)
    OR NEW.userspace_owner_id IS NOT NULL
    OR NEW.external_id LIKE 'db$%'
    OR NEW.external_id LIKE 'userdata$%'
  THEN
    IF NEW.doc_kind NOT IN ('content', 'system') THEN
      RAISE EXCEPTION 'system document % cannot use doc_kind=%', NEW.id, NEW.doc_kind
        USING ERRCODE = '23514';
    END IF;
    NEW.doc_kind := 'system';
  END IF;

  RETURN NEW;
END;
$$;

CREATE TRIGGER docs_02_classify_system_doc_kind
  BEFORE INSERT ON public.docs
  FOR EACH ROW
  EXECUTE FUNCTION public.docs_classify_system_doc_kind();

CREATE FUNCTION public.docs_guard_doc_kind_transition() RETURNS trigger
LANGUAGE plpgsql AS $$
BEGIN
  IF OLD.is_workspace_root
    AND NEW.workspace_id IS NOT NULL
    AND NEW.id = NEW.workspace_id
    AND NOT NEW.is_workspace_root
  THEN
    RAISE EXCEPTION 'workspace root flag cannot be cleared for document %', NEW.id
      USING ERRCODE = '23514';
  END IF;

  IF NEW.doc_kind IS DISTINCT FROM OLD.doc_kind THEN
    IF OLD.doc_kind = 'system' OR NEW.doc_kind = 'system' THEN
      RAISE EXCEPTION 'transitions to or from doc_kind=system are forbidden for document %', NEW.id
        USING ERRCODE = '23514';
    END IF;

    IF OLD.doc_kind = 'guide' OR NEW.doc_kind = 'guide' THEN
      IF COALESCE(current_setting('myoxus.guide_classification_write', true), '') <> 'on' THEN
        RAISE EXCEPTION 'transitions to or from doc_kind=guide require explicit guide classification context for document %', NEW.id
          USING ERRCODE = '23514';
      END IF;
    END IF;
  END IF;

  RETURN NEW;
END;
$$;

CREATE TRIGGER docs_03_guard_doc_kind_transition
  BEFORE UPDATE ON public.docs
  FOR EACH ROW
  EXECUTE FUNCTION public.docs_guard_doc_kind_transition();

-- (d.1) Skip business-metadata defaults for non-business document kinds.
CREATE OR REPLACE FUNCTION public.document_metadata_initial_defaults(p_document public.docs)
RETURNS public.docs LANGUAGE plpgsql AS $$
DECLARE
  NEW public.docs := p_document;
  ws_defaults document_workspace_settings%ROWTYPE;
  org_defaults organization_document_settings%ROWTYPE;
  effective_org_id UUID;
  effective_type_id UUID;
  effective_schema_id UUID;
  type_status_id UUID;
  fallback_status_id UUID;
  fallback_language_id UUID;
  fallback_responsible_id UUID;
  valid_ws_responsible_id UUID;
  valid_org_responsible_id UUID;
BEGIN
  IF NEW.workspace_id IS NULL THEN
    RETURN NEW;
  END IF;

  IF COALESCE(NEW.doc_kind, 'content') IN ('system', 'overview', 'database_row', 'guide', 'internal') THEN
    RETURN NEW;
  END IF;

  SELECT * INTO ws_defaults
  FROM document_workspace_settings
  WHERE workspace_id = NEW.workspace_id;

  SELECT document_metadata_effective_organization_id(NEW.workspace_id)
  INTO effective_org_id;

  SELECT * INTO org_defaults
  FROM organization_document_settings
  WHERE organization_id = effective_org_id
  LIMIT 1;

  effective_type_id := COALESCE(NEW.document_type_id, ws_defaults.default_document_type_id, org_defaults.default_document_type_id);
  effective_schema_id := COALESCE(ws_defaults.status_schema_id, org_defaults.status_schema_id);

  IF effective_type_id IS NOT NULL AND effective_schema_id IS NOT NULL THEN
    SELECT status_id INTO type_status_id
    FROM document_type_status_default
    WHERE document_type_id = effective_type_id
      AND status_schema_id = effective_schema_id
    LIMIT 1;
  END IF;

  SELECT v.id INTO fallback_status_id
  FROM document_status_value v
  JOIN document_status_schema s ON s.id = v.schema_id
  WHERE v.is_active
    AND (s.key = 'simple' OR NOT EXISTS (SELECT 1 FROM document_status_schema WHERE key = 'simple' AND is_active))
  ORDER BY CASE WHEN s.key = 'simple' THEN 0 ELSE 1 END, v.sort_order, v.key
  LIMIT 1;

  SELECT id INTO fallback_language_id
  FROM language_definition
  WHERE key = 'de' AND is_active
  LIMIT 1;

  valid_ws_responsible_id := CASE
    WHEN document_metadata_is_valid_responsible_user(NEW.workspace_id, ws_defaults.default_responsible_user_id)
    THEN ws_defaults.default_responsible_user_id
    ELSE NULL
  END;
  valid_org_responsible_id := CASE
    WHEN document_metadata_is_valid_responsible_user(NEW.workspace_id, org_defaults.default_responsible_user_id)
    THEN org_defaults.default_responsible_user_id
    ELSE NULL
  END;

  SELECT document_metadata_resolve_responsible_fallback(NEW.workspace_id, NEW.created_by)
  INTO fallback_responsible_id;

  IF NEW.status_id IS NULL THEN
    NEW.status_id := COALESCE(ws_defaults.default_status_id, type_status_id, org_defaults.default_status_id, fallback_status_id);
    NEW.status_source := CASE
      WHEN ws_defaults.default_status_id IS NOT NULL OR type_status_id IS NOT NULL THEN 'workspace'
      WHEN org_defaults.default_status_id IS NOT NULL THEN 'organization'
      ELSE 'fallback'
    END;
  ELSE
    NEW.status_source := 'document';
  END IF;

  IF NEW.document_type_id IS NULL THEN
    NEW.document_type_id := effective_type_id;
    NEW.document_type_source := CASE
      WHEN ws_defaults.default_document_type_id IS NOT NULL THEN 'workspace'
      WHEN org_defaults.default_document_type_id IS NOT NULL THEN 'organization'
      ELSE 'fallback'
    END;
  ELSE
    NEW.document_type_source := 'document';
  END IF;

  IF NEW.classification_id IS NULL THEN
    NEW.classification_id := COALESCE(ws_defaults.default_classification_id, org_defaults.default_classification_id);
    NEW.classification_source := CASE
      WHEN ws_defaults.default_classification_id IS NOT NULL THEN 'workspace'
      WHEN org_defaults.default_classification_id IS NOT NULL THEN 'organization'
      ELSE 'fallback'
    END;
  ELSE
    NEW.classification_source := 'document';
  END IF;

  IF NEW.retention_policy_id IS NULL THEN
    NEW.retention_policy_id := COALESCE(ws_defaults.default_retention_policy_id, org_defaults.default_retention_policy_id);
    NEW.retention_policy_source := CASE
      WHEN ws_defaults.default_retention_policy_id IS NOT NULL THEN 'workspace'
      WHEN org_defaults.default_retention_policy_id IS NOT NULL THEN 'organization'
      ELSE 'fallback'
    END;
  ELSE
    NEW.retention_policy_source := 'document';
  END IF;

  IF NEW.language_id IS NULL THEN
    NEW.language_id := COALESCE(ws_defaults.default_language_id, org_defaults.default_language_id, fallback_language_id);
    NEW.language_source := CASE
      WHEN ws_defaults.default_language_id IS NOT NULL THEN 'workspace'
      WHEN org_defaults.default_language_id IS NOT NULL THEN 'organization'
      ELSE 'fallback'
    END;
  ELSE
    NEW.language_source := 'document';
  END IF;

  IF NEW.responsible_user_id IS NULL THEN
    NEW.responsible_user_id := COALESCE(valid_ws_responsible_id, valid_org_responsible_id, fallback_responsible_id);
    NEW.responsible_source := CASE
      WHEN valid_ws_responsible_id IS NOT NULL THEN 'workspace'
      WHEN valid_org_responsible_id IS NOT NULL THEN 'organization'
      ELSE 'fallback'
    END;
  ELSIF document_metadata_is_valid_responsible_user(NEW.workspace_id, NEW.responsible_user_id) THEN
    NEW.responsible_source := 'document';
  ELSE
    NEW.responsible_user_id := COALESCE(valid_ws_responsible_id, valid_org_responsible_id, fallback_responsible_id);
    NEW.responsible_source := CASE
      WHEN valid_ws_responsible_id IS NOT NULL THEN 'workspace'
      WHEN valid_org_responsible_id IS NOT NULL THEN 'organization'
      ELSE 'fallback'
    END;
  END IF;

  NEW.metadata_materialized_at := COALESCE(NEW.metadata_materialized_at, now());
  NEW.metadata_updated_at := COALESCE(NEW.metadata_updated_at, now());
  NEW.metadata_updated_by := COALESCE(NEW.metadata_updated_by, NEW.updated_by, NEW.created_by);

  RETURN NEW;
END;
$$;

CREATE OR REPLACE FUNCTION public.docs_materialize_audience_defaults_on_insert() RETURNS trigger
LANGUAGE plpgsql AS $$
DECLARE
  has_workspace_defaults BOOLEAN;
  has_org_defaults BOOLEAN;
  effective_org_id UUID;
BEGIN
  IF NEW.workspace_id IS NULL THEN
    RETURN NEW;
  END IF;

  IF COALESCE(NEW.doc_kind, 'content') IN ('system', 'overview', 'database_row', 'guide', 'internal') THEN
    RETURN NEW;
  END IF;

  SELECT EXISTS(
    SELECT 1 FROM workspace_document_audience_default WHERE workspace_id = NEW.workspace_id
  ) INTO has_workspace_defaults;

  IF has_workspace_defaults THEN
    INSERT INTO doc_audience_assignment (doc_id, audience_id, source, assigned_by)
    SELECT NEW.id, audience_id, 'workspace', COALESCE(NEW.metadata_updated_by, NEW.updated_by, NEW.created_by)
    FROM workspace_document_audience_default
    WHERE workspace_id = NEW.workspace_id
    ON CONFLICT (doc_id, audience_id) DO NOTHING;

    UPDATE docs
    SET audience_source = 'workspace'
    WHERE id = NEW.id;
    RETURN NEW;
  END IF;

  SELECT COALESCE(linked_owner.organization_id, owner_unit.organization_id, managed_unit.organization_id, default_org.id)
  INTO effective_org_id
  FROM workspaces w
  LEFT JOIN organization_unit owner_unit
    ON owner_unit.id = w.owner_principal_id
   AND w.owner_principal_type::text = 'ou'
  LEFT JOIN organization_unit managed_unit
    ON managed_unit.id = w.management_unit_id
  LEFT JOIN LATERAL (
    SELECT ou.organization_id
    FROM organization_unit_workspace ouw
    JOIN organization_unit ou ON ou.id = ouw.unit_id
    WHERE ouw.workspace_id = w.id
    ORDER BY CASE ouw.relationship::text
      WHEN 'owner' THEN 0
      WHEN 'managed' THEN 1
      ELSE 2
    END, ouw.updated_at DESC
    LIMIT 1
  ) linked_owner ON true
  LEFT JOIN LATERAL (
    SELECT id
    FROM organization
    WHERE key = 'myoxus'
    ORDER BY created_at, id
    LIMIT 1
  ) default_org ON true
  WHERE w.id = NEW.workspace_id;

  SELECT EXISTS(
    SELECT 1 FROM organization_document_audience_default WHERE organization_id = effective_org_id
  ) INTO has_org_defaults;
  IF has_org_defaults THEN
    INSERT INTO doc_audience_assignment (doc_id, audience_id, source, assigned_by)
    SELECT NEW.id, audience_id, 'organization', COALESCE(NEW.metadata_updated_by, NEW.updated_by, NEW.created_by)
    FROM organization_document_audience_default
    WHERE organization_id = effective_org_id
    ORDER BY sort_order
    ON CONFLICT (doc_id, audience_id) DO NOTHING;

    UPDATE docs
    SET audience_source = 'organization'
    WHERE id = NEW.id;
  END IF;

  RETURN NEW;
END;
$$;

-- (d.2) Include `doc_kind` in metadata revision and `doc_kind`, `blocked` in index freshness.
CREATE OR REPLACE FUNCTION public.docs_touch_metadata_revision() RETURNS trigger
LANGUAGE plpgsql AS $$
BEGIN
  IF
    NEW.workspace_id IS DISTINCT FROM OLD.workspace_id OR
    NEW.doc_kind IS DISTINCT FROM OLD.doc_kind OR
    NEW.created_at IS DISTINCT FROM OLD.created_at OR
    NEW.created_by IS DISTINCT FROM OLD.created_by OR
    NEW.updated_at IS DISTINCT FROM OLD.updated_at OR
    NEW.updated_by IS DISTINCT FROM OLD.updated_by OR
    NEW.deleted_at IS DISTINCT FROM OLD.deleted_at OR
    NEW.status_id IS DISTINCT FROM OLD.status_id OR
    NEW.status_source IS DISTINCT FROM OLD.status_source OR
    NEW.document_type_id IS DISTINCT FROM OLD.document_type_id OR
    NEW.document_type_source IS DISTINCT FROM OLD.document_type_source OR
    NEW.classification_id IS DISTINCT FROM OLD.classification_id OR
    NEW.classification_source IS DISTINCT FROM OLD.classification_source OR
    NEW.retention_policy_id IS DISTINCT FROM OLD.retention_policy_id OR
    NEW.retention_policy_source IS DISTINCT FROM OLD.retention_policy_source OR
    NEW.language_id IS DISTINCT FROM OLD.language_id OR
    NEW.language_source IS DISTINCT FROM OLD.language_source OR
    NEW.responsible_user_id IS DISTINCT FROM OLD.responsible_user_id OR
    NEW.responsible_source IS DISTINCT FROM OLD.responsible_source OR
    NEW.document_number IS DISTINCT FROM OLD.document_number OR
    NEW.review_due_at IS DISTINCT FROM OLD.review_due_at OR
    NEW.valid_from IS DISTINCT FROM OLD.valid_from OR
    NEW.valid_until IS DISTINCT FROM OLD.valid_until OR
    NEW.journal_date IS DISTINCT FROM OLD.journal_date OR
    NEW.current_version_id IS DISTINCT FROM OLD.current_version_id OR
    NEW.dirty_since_current_version IS DISTINCT FROM OLD.dirty_since_current_version OR
    NEW.version_display_mode IS DISTINCT FROM OLD.version_display_mode OR
    NEW.last_versioned_at IS DISTINCT FROM OLD.last_versioned_at
  THEN
    NEW.metadata_revision = OLD.metadata_revision + 1;
  END IF;
  RETURN NEW;
END;
$$;

DROP TRIGGER trg_docs_touch_metadata_revision ON public.docs;
CREATE TRIGGER trg_docs_touch_metadata_revision
BEFORE UPDATE OF
  workspace_id, doc_kind, created_at, created_by, updated_at, updated_by, deleted_at,
  status_id, status_source,
  document_type_id, document_type_source,
  classification_id, classification_source,
  retention_policy_id, retention_policy_source,
  language_id, language_source,
  responsible_user_id, responsible_source,
  document_number, review_due_at, valid_from, valid_until, journal_date,
  current_version_id, dirty_since_current_version, version_display_mode,
  last_versioned_at
ON public.docs FOR EACH ROW EXECUTE FUNCTION public.docs_touch_metadata_revision();

DROP TRIGGER trg_docs_document_metadata_index_facts ON public.docs;
CREATE TRIGGER trg_docs_document_metadata_index_facts
AFTER UPDATE OF
  workspace_id, external_id, doc_kind, blocked, created_by, updated_by, journal_date, deleted_at,
  status_id, document_type_id, current_version_id,
  dirty_since_current_version, review_due_at, valid_until, classification_id
ON public.docs FOR EACH ROW
WHEN (
  OLD.workspace_id IS DISTINCT FROM NEW.workspace_id OR
  OLD.external_id IS DISTINCT FROM NEW.external_id OR
  OLD.doc_kind IS DISTINCT FROM NEW.doc_kind OR
  OLD.blocked IS DISTINCT FROM NEW.blocked OR
  OLD.created_by IS DISTINCT FROM NEW.created_by OR
  OLD.updated_by IS DISTINCT FROM NEW.updated_by OR
  OLD.journal_date IS DISTINCT FROM NEW.journal_date OR
  OLD.deleted_at IS DISTINCT FROM NEW.deleted_at OR
  OLD.status_id IS DISTINCT FROM NEW.status_id OR
  OLD.document_type_id IS DISTINCT FROM NEW.document_type_id OR
  OLD.current_version_id IS DISTINCT FROM NEW.current_version_id OR
  OLD.dirty_since_current_version IS DISTINCT FROM NEW.dirty_since_current_version OR
  OLD.review_due_at IS DISTINCT FROM NEW.review_due_at OR
  OLD.valid_until IS DISTINCT FROM NEW.valid_until OR
  OLD.classification_id IS DISTINCT FROM NEW.classification_id
)
EXECUTE FUNCTION public.document_metadata_index_touch_docs();

-- (d.3) Align document-field search refresh and stale-search index with `doc_kind`.
CREATE OR REPLACE FUNCTION public.enqueue_document_field_search_refresh(
  p_workspace_id UUID, p_doc_id UUID, p_user_id UUID
) RETURNS BIGINT LANGUAGE plpgsql AS $$
DECLARE enqueued BIGINT;
BEGIN
  INSERT INTO outbox_events(id,aggregate_type,aggregate_id,event_type,payload)
    SELECT gen_random_uuid(),'doc',d.id::text,'doc_updated',
      jsonb_build_object('workspaceId',d.workspace_id,'docId',d.id,'fieldContextChanged',true)
    FROM docs d LEFT JOIN search_content s ON d.workspace_id=s.workspace_id AND d.id=s.doc_id
    JOIN workspaces w ON w.id=d.workspace_id AND w.lifecycle_state='active' AND w.deleted_at IS NULL
    LEFT JOIN page_registration_evidence e ON e.workspace_id=d.workspace_id AND e.doc_id=d.id
    WHERE d.workspace_id IS NOT NULL
      AND d.deleted_at IS NULL
      AND NOT d.blocked
      AND d.doc_kind IN ('content', 'database_row')
      AND COALESCE(e.state,'legacy')<>'deleted'
      AND (p_workspace_id IS NULL OR d.workspace_id=p_workspace_id)
      AND (p_doc_id IS NULL OR d.id=p_doc_id)
      AND (p_user_id IS NULL OR p_user_id IN (d.created_by,d.updated_by,d.responsible_user_id))
      AND (s.has_document_fields OR s.field_source_revision IS NULL OR s.field_source_revision <> GREATEST(
        COALESCE((SELECT MAX(sequence) FROM doc_updates WHERE workspace_id=d.workspace_id AND doc_id=d.id),0),
        COALESCE((SELECT last_sequence FROM doc_snapshots WHERE workspace_id=d.workspace_id AND doc_id=d.id),0)));
  GET DIAGNOSTICS enqueued = ROW_COUNT;
  RETURN enqueued;
END;
$$;

DROP INDEX IF EXISTS public.idx_docs_search_ineligible_id;
CREATE INDEX idx_docs_search_ineligible_id
  ON public.docs (id)
  WHERE deleted_at IS NOT NULL
     OR blocked
     OR doc_kind NOT IN ('content', 'database_row');

-- Switch diamond-cascade role FKs from `ON DELETE RESTRICT` to deferrable
-- `ON DELETE NO ACTION DEFERRABLE INITIALLY DEFERRED`. Both `database_profiles`
-- and `workspace_database_{fields,views}` cascade from `workspace_databases`;
-- immediate checks fail whole-workspace deletes whenever PostgreSQL's
-- `RI_ConstraintTrigger_a_<oid>` names cross a power-of-10 OID boundary and
-- fire `workspace_database_{fields,views}` before `database_profiles`.
-- Deferring the check to commit still rejects direct field/view deletes while
-- referenced by a role, yet allows whole-database and workspace cascades reliably.
ALTER TABLE public.database_field_roles
  DROP CONSTRAINT database_field_roles_field_database_fk,
  ADD CONSTRAINT database_field_roles_field_database_fk
    FOREIGN KEY (database_id, field_id)
    REFERENCES public.workspace_database_fields (database_id, id)
    ON DELETE NO ACTION
    DEFERRABLE INITIALLY DEFERRED;

ALTER TABLE public.database_view_roles
  DROP CONSTRAINT database_view_roles_view_database_fk,
  ADD CONSTRAINT database_view_roles_view_database_fk
    FOREIGN KEY (database_id, view_id)
    REFERENCES public.workspace_database_views (database_id, id)
    ON DELETE NO ACTION
    DEFERRABLE INITIALLY DEFERRED;
