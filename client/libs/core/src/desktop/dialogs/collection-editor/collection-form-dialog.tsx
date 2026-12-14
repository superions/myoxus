// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

import {
  createDocExplorerContext,
  DocExplorerContext,
  DocListItemComponent,
} from "@myoxus/core/components/explorer/pages-view";
import { Filters } from "@myoxus/core/components/filter";
import {
  type CollectionInfo,
  CollectionService,
} from "@myoxus/core/modules/collection";
import {
  CollectionRulesService,
  type FilterParams,
} from "@myoxus/core/modules/collection-rules";
import type {
  DialogComponentProps,
  WORKSPACE_DIALOG_SCHEMA,
} from "@myoxus/core/modules/dialogs";
import { DocsService } from "@myoxus/core/modules/doc";
import { DocDisplayMetaService } from "@myoxus/core/modules/doc-display-meta";
import { Trans, useI18n } from "@myoxus/i18n";
import { EdgelessIcon, PageIcon, PresentationIcon } from "@myoxus/icons/react";
import { useLiveData, useService } from "@myoxus/infra";
import * as UI from "@myoxus/ui-facade";
import { type RefObject, useEffect, useMemo, useRef, useState } from "react";

import { WorkspaceDocPicker } from "../selectors/workspace-doc-picker";

const ACTIVE_DOC_FILTER: FilterParams = {
  type: "system",
  key: "trash",
  method: "is",
  value: "false",
};

const NON_EMPTY_JOURNAL_FILTER: FilterParams = {
  type: "system",
  key: "empty-journal",
  method: "is",
  value: "false",
};

function collectionValuesSignature(
  allowList: readonly string[],
  filters: readonly FilterParams[],
) {
  return JSON.stringify({ allowList, filters });
}

function IncludedDocChip({
  id,
  onRemove,
}: {
  id: string;
  onRemove: () => void;
}) {
  const t = useI18n();
  const doc = useLiveData(useService(DocsService).list.doc$(id));
  const trash = useLiveData(doc?.trash$);
  const mode = useLiveData(doc?.primaryMode$);
  const label =
    useLiveData(useService(DocDisplayMetaService).title$(id)) ||
    t["Untitled"]();
  const icon = (
    <UI.SurfaceListItemIcon>
      {mode === "presentation" ? (
        <PresentationIcon />
      ) : mode === "edgeless" ? (
        <EdgelessIcon />
      ) : (
        <PageIcon />
      )}
    </UI.SurfaceListItemIcon>
  );

  return (
    <UI.BadgeListItem>
      <UI.RemovableBadge
        prefix={icon}
        removeLabel={t["com.myoxus.common.remove-item"]({ item: label })}
        onRemove={onRemove}
      >
        <UI.SurfaceListText
          data-myoxus-ui-role="collection-rules-include-title"
          kind="title"
          component="span"
          strikethrough={Boolean(trash)}
        >
          {label}
        </UI.SurfaceListText>
      </UI.RemovableBadge>
    </UI.BadgeListItem>
  );
}

function RulesWorkbench(p: {
  filters: FilterParams[];
  allowList: string[];
  onFilters: (next: FilterParams[]) => void;
  onAllowList: (next: string[]) => void;
  onReset: () => void;
  onManual: () => void;
  onCancel: () => void;
  onSave: () => void;
}) {
  const t = useI18n();
  const rulesSvc = useService(CollectionRulesService);
  const [matched, setMatched] = useState<string[]>([]);
  const [showPreview, setShowPreview] = useState(true);
  const ctx = useMemo(
    () =>
      createDocExplorerContext({
        view: "list",
        displayProperties: [
          "system:createdAt",
          "system:updatedAt",
          "system:tags",
        ],
        showDragHandle: false,
        showMoreOperation: false,
        quickFavorite: true,
        groupBy: undefined,
        orderBy: undefined,
      }),
    [],
  );

  useEffect(() => {
    if (!p.filters.length) {
      setMatched([]);
      return;
    }
    const sub = rulesSvc
      .watch({
        filters: p.filters,
        extraFilters: [ACTIVE_DOC_FILTER, NON_EMPTY_JOURNAL_FILTER],
        orderBy: { type: "system", key: "updatedAt", desc: true },
      })
      .subscribe({
        next: (res) =>
          setMatched(Array.from(new Set(res.groups.flatMap((g) => g.items)))),
        error: () => setMatched([]),
      });
    return () => sub.unsubscribe();
  }, [p.filters, rulesSvc]);

  const previewIds = useMemo(
    () => Array.from(new Set([...matched, ...p.allowList])),
    [p.allowList, matched],
  );
  const emptyRules = p.filters.length === 0;

  return (
    <UI.Stack
      data-myoxus-ui-role="collection-rules-mode"
      flex="1 1 0"
      gap="sm"
      mih={0}
    >
      <UI.Flex direction="column" gap="xs">
        <UI.Group justify="space-between" wrap="wrap">
          <UI.MyoxusText typographySlot="body-small" tone="secondary">
            {t["com.myoxus.editCollection.rules"]()}
          </UI.MyoxusText>
          <UI.Group gap="xs">
            <UI.Button
              aria-pressed={showPreview}
              variant={showPreview ? "primary" : "secondary"}
              onClick={() => setShowPreview((v) => !v)}
            >
              {t["com.myoxus.editCollection.rules.preview"]()}
            </UI.Button>
            <UI.Button variant="plain" onClick={p.onReset}>
              {t["com.myoxus.editCollection.rules.reset"]()}
            </UI.Button>
          </UI.Group>
        </UI.Group>
        <Filters filters={p.filters} onChange={p.onFilters} />
      </UI.Flex>

      {p.allowList.length > 0 && (
        <UI.Accordion>
          <UI.AccordionItem value="included-docs">
            <UI.AccordionControl>
              <UI.MyoxusText typographySlot="body-small">
                {`${t["com.myoxus.editCollection.rules.include.title"]()} (${p.allowList.length})`}
              </UI.MyoxusText>
            </UI.AccordionControl>
            <UI.AccordionPanel>
              <UI.BadgeList>
                {p.allowList.map((id) => (
                  <IncludedDocChip
                    key={id}
                    id={id}
                    onRemove={() =>
                      p.onAllowList(p.allowList.filter((x) => x !== id))
                    }
                  />
                ))}
              </UI.BadgeList>
            </UI.AccordionPanel>
          </UI.AccordionItem>
        </UI.Accordion>
      )}

      <UI.Divider space="none" />

      {showPreview ? (
        <UI.Stack flex="1 1 0" gap="xs" mih={0}>
          <UI.SurfaceListHeader>
            <UI.SurfaceListHeaderTitle>
              <Trans
                i18nKey="com.myoxus.editCollection.rules.countTips"
                values={{
                  selectedCount: p.allowList.length,
                  filteredCount: matched.length,
                }}
                components={{ 1: <strong />, 3: <strong /> }}
              />
            </UI.SurfaceListHeaderTitle>
          </UI.SurfaceListHeader>
          {previewIds.length === 0 ? (
            <UI.EmptyState
              data-myoxus-ui-role="collection-rules-empty"
              title={t[
                emptyRules
                  ? "com.myoxus.editCollection.rules.empty.noRules"
                  : "com.myoxus.editCollection.rules.empty.noResults"
              ]()}
              description={
                emptyRules ? (
                  <Trans i18nKey="com.myoxus.editCollection.rules.empty.noRules.tips">
                    Please <strong>add rules</strong> to save this collection or
                    switch to <strong>Pages</strong>, use manual selection mode
                  </Trans>
                ) : (
                  t["com.myoxus.editCollection.rules.empty.noResults.tips"]()
                )
              }
              cta={
                emptyRules && (
                  <UI.Button variant="secondary" onClick={p.onManual}>
                    {t["com.myoxus.editCollection.pages"]()}
                  </UI.Button>
                )
              }
            />
          ) : (
            <DocExplorerContext.Provider value={ctx}>
              <UI.Scrollable.Viewport fill scrollbars="y">
                <UI.Stack gap={0}>
                  {previewIds.map((id) => (
                    <DocListItemComponent
                      key={id}
                      groupId="preview"
                      itemId={id}
                    />
                  ))}
                </UI.Stack>
              </UI.Scrollable.Viewport>
            </DocExplorerContext.Provider>
          )}
        </UI.Stack>
      ) : null}

      <UI.DialogFooter>
        <UI.DialogFooterActions data-myoxus-ui-role="collection-editor-actions">
          <UI.Button onClick={p.onCancel}>{t["Cancel"]()}</UI.Button>
          <UI.Button
            data-testid="save-collection"
            variant="primary"
            onClick={p.onSave}
          >
            {t["com.myoxus.editCollection.save"]()}
          </UI.Button>
        </UI.DialogFooterActions>
      </UI.DialogFooter>
    </UI.Stack>
  );
}

function CollectionEditorForm({
  data,
  mode,
  svc,
  returnFocusRef,
  close,
}: {
  data: CollectionInfo;
  mode?: "page" | "rule";
  svc: CollectionService;
  returnFocusRef?: RefObject<HTMLElement | null>;
  close: () => void;
}) {
  const i18n = useI18n();
  const [visible, setVisible] = useState(true);
  const [tab, setTab] = useState<"page" | "rule">(
    () => mode ?? (data.rules.filters.length > 0 ? "rule" : "page"),
  );
  const userChangedTabRef = useRef(false);
  const form = UI.useForm<{ allowList: string[]; filters: FilterParams[] }>({
    initialValues: {
      allowList: [...data.allowList],
      filters: [...data.rules.filters],
    },
  });
  const formRef = useRef(form);
  formRef.current = form;
  const syncedSigRef = useRef(
    collectionValuesSignature(data.allowList, data.rules.filters),
  );

  useEffect(() => {
    const nextSig = collectionValuesSignature(
      data.allowList,
      data.rules.filters,
    );
    if (nextSig !== syncedSigRef.current && !formRef.current.isDirty()) {
      const next = {
        allowList: [...data.allowList],
        filters: [...data.rules.filters],
      };
      formRef.current.setInitialValues(next);
      formRef.current.setValues(next);
      formRef.current.resetDirty(next);
      syncedSigRef.current = nextSig;
      if (!mode && !userChangedTabRef.current) {
        setTab(next.filters.length > 0 ? "rule" : "page");
      }
    }
  }, [data.allowList, data.rules.filters, mode]);

  const persist = (allowList: string[], filters: FilterParams[]) => {
    const next: CollectionInfo = {
      ...data,
      allowList,
      rules: { ...data.rules, filters },
    };
    svc.updateCollection(next.id, next);
    setVisible(false);
  };

  const resetForm = () => {
    const base = {
      allowList: [...data.allowList],
      filters: [...data.rules.filters],
    };
    form.setInitialValues(base);
    form.setValues(base);
    form.resetDirty(base);
  };

  return (
    <UI.Modal
      open={visible}
      returnFocusRef={returnFocusRef}
      onExitTransitionEnd={() => close()}
      onOpenChange={(next) => !next && setVisible(false)}
      title={data.name?.trim() || i18n["Untitled"]()}
      width="xl"
      height="80%"
      contentOptions={{ bodyOverflow: "hidden" }}
    >
      <UI.Stack
        data-myoxus-ui-role="collection-editor"
        gap="sm"
        h="100%"
        mih={0}
      >
        <UI.Tabs
          fill
          value={tab}
          onChange={(val) => {
            if (val === "page" || val === "rule") {
              userChangedTabRef.current = true;
              setTab(val);
            }
          }}
        >
          <UI.TabsList data-myoxus-ui-role="collection-editor-tabs">
            <UI.TabsTrigger value="page">
              {i18n["com.myoxus.editCollection.pages"]()}
            </UI.TabsTrigger>
            <UI.TabsTrigger value="rule">
              {i18n["com.myoxus.editCollection.rules"]()}
            </UI.TabsTrigger>
          </UI.TabsList>
          <UI.TabsContent value="page" fill layout="stack">
            <WorkspaceDocPicker
              initialIds={form.values.allowList}
              multiSelect
              confirmLabel={i18n["com.myoxus.editCollection.save"]()}
              onChange={(ids) => form.setFieldValue("allowList", ids)}
              onCancel={() => setVisible(false)}
              onConfirm={(ids) => {
                form.setFieldValue("allowList", ids);
                persist(ids, form.values.filters);
              }}
            />
          </UI.TabsContent>
          <UI.TabsContent value="rule" fill layout="stack">
            <RulesWorkbench
              filters={form.values.filters}
              allowList={form.values.allowList}
              onFilters={(next) => form.setFieldValue("filters", next)}
              onAllowList={(next) => form.setFieldValue("allowList", next)}
              onReset={resetForm}
              onManual={() => {
                userChangedTabRef.current = true;
                setTab("page");
              }}
              onCancel={() => setVisible(false)}
              onSave={() => persist(form.values.allowList, form.values.filters)}
            />
          </UI.TabsContent>
        </UI.Tabs>
      </UI.Stack>
    </UI.Modal>
  );
}

/** Collection editor modal powered by Mantine `useForm`, `Tabs`, and `WorkspaceDocPicker`. */
export function CollectionEditorDialog({
  close,
  collectionId,
  mode,
  returnFocusRef,
}: DialogComponentProps<WORKSPACE_DIALOG_SCHEMA["collection-editor"]>) {
  const svc = useService(CollectionService);
  const entry = useLiveData(svc.collection$(collectionId));
  const data = useLiveData(entry?.info$);

  const ready = Boolean(
    entry && data?.id && data.rules && Array.isArray(data.allowList),
  );
  if (!ready || !data) return null;

  return (
    <CollectionEditorForm
      key={data.id}
      data={data}
      mode={mode}
      svc={svc}
      returnFocusRef={returnFocusRef}
      close={close}
    />
  );
}
