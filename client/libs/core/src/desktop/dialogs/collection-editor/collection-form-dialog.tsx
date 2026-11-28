// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

import {
  createDocExplorerContext,
  DocExplorerContext,
} from "@myoxus/core/components/explorer/context";
import { DocListItemComponent } from "@myoxus/core/components/explorer/docs-view/docs-list";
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
import { EdgelessIcon, PageIcon } from "@myoxus/icons/react";
import { useLiveData, useService } from "@myoxus/infra";
import {
  Accordion,
  AccordionControl,
  AccordionItem,
  AccordionPanel,
  BadgeList,
  BadgeListItem,
  Button,
  DialogFooter,
  DialogFooterActions,
  Divider,
  EmptyState,
  Flex,
  Group,
  Modal,
  MyoxusText,
  RemovableBadge,
  Scrollable,
  Stack,
  SurfaceListHeader,
  SurfaceListHeaderTitle,
  SurfaceListItemIcon,
  SurfaceListText,
  Tabs,
  TabsContent,
  TabsList,
  TabsTrigger,
  useForm,
} from "@myoxus/ui-facade";
import { useEffect, useMemo, useState } from "react";

import { DocPicker } from "../selectors/doc-picker";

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

  return (
    <BadgeListItem>
      <RemovableBadge
        prefix={
          <SurfaceListItemIcon>
            {mode === "edgeless" ? <EdgelessIcon /> : <PageIcon />}
          </SurfaceListItemIcon>
        }
        removeLabel={t["com.myoxus.common.remove-item"]({ item: label })}
        onRemove={onRemove}
      >
        <SurfaceListText
          data-myoxus-ui-role="collection-rules-include-title"
          kind="title"
          component="span"
          strikethrough={Boolean(trash)}
        >
          {label}
        </SurfaceListText>
      </RemovableBadge>
    </BadgeListItem>
  );
}

function RulesWorkbench({
  filters,
  allowList,
  onFilters,
  onAllowList,
  onManual,
  onCancel,
  onSave,
}: {
  filters: FilterParams[];
  allowList: string[];
  onFilters: (next: FilterParams[]) => void;
  onAllowList: (next: string[]) => void;
  onManual: () => void;
  onCancel: () => void;
  onSave: () => void;
}) {
  const t = useI18n();
  const rulesSvc = useService(CollectionRulesService);
  const [matched, setMatched] = useState<string[]>([]);
  const [showPreview, setShowPreview] = useState(true);
  const ctx = useMemo(() => createDocExplorerContext({ view: "list" }), []);

  useEffect(() => {
    if (!filters.length) return setMatched([]);
    const sub = rulesSvc.watch({ filters }).subscribe({
      next: (res) => setMatched(res.groups.flatMap((g) => g.items)),
      error: () => setMatched([]),
    });
    return () => sub.unsubscribe();
  }, [filters, rulesSvc]);

  const previewIds = useMemo(
    () => Array.from(new Set([...matched, ...allowList])),
    [allowList, matched],
  );
  const emptyRules = filters.length === 0;

  return (
    <Stack
      data-myoxus-ui-role="collection-rules-mode"
      flex="1 1 0"
      gap="sm"
      mih={0}
    >
      <Flex direction="column" gap="xs">
        <Group justify="space-between" wrap="wrap">
          <MyoxusText typographySlot="body-small" tone="secondary">
            {t["com.myoxus.editCollection.rules"]()}
          </MyoxusText>
          <Button
            variant={showPreview ? "primary" : "secondary"}
            onClick={() => setShowPreview((v) => !v)}
          >
            {t["com.myoxus.editCollection.rules.preview"]()}
          </Button>
        </Group>
        <Filters filters={filters} onChange={onFilters} />
      </Flex>

      {allowList.length > 0 ? (
        <Accordion>
          <AccordionItem value="included-docs">
            <AccordionControl>
              <MyoxusText typographySlot="body-small">
                {t["com.myoxus.editCollection.rules.include.title"]()} (
                {allowList.length})
              </MyoxusText>
            </AccordionControl>
            <AccordionPanel>
              <BadgeList>
                {allowList.map((id) => (
                  <IncludedDocChip
                    key={id}
                    id={id}
                    onRemove={() =>
                      onAllowList(allowList.filter((x) => x !== id))
                    }
                  />
                ))}
              </BadgeList>
            </AccordionPanel>
          </AccordionItem>
        </Accordion>
      ) : null}

      <Divider space="none" />

      {showPreview ? (
        <Stack flex="1 1 0" gap="xs" mih={0}>
          <SurfaceListHeader>
            <SurfaceListHeaderTitle>
              <Trans
                i18nKey="com.myoxus.editCollection.rules.countTips"
                values={{
                  selectedCount: allowList.length,
                  filteredCount: matched.length,
                }}
                components={{ 1: <strong />, 3: <strong /> }}
              />
            </SurfaceListHeaderTitle>
          </SurfaceListHeader>
          {previewIds.length === 0 ? (
            <EmptyState
              data-myoxus-ui-role="collection-rules-empty"
              title={
                emptyRules
                  ? t["com.myoxus.editCollection.rules.empty.noRules"]()
                  : t["com.myoxus.editCollection.rules.empty.noResults"]()
              }
              description={
                emptyRules ? (
                  <Trans i18nKey="com.myoxus.editCollection.rules.empty.noRules.tips">
                    Please <strong>add rules</strong> to save this collection or
                    switch to <strong>Pages</strong>, use manual selection mode
                  </Trans>
                ) : undefined
              }
              cta={
                emptyRules ? (
                  <Button variant="secondary" onClick={onManual}>
                    {t["com.myoxus.editCollection.pages"]()}
                  </Button>
                ) : undefined
              }
            />
          ) : (
            <DocExplorerContext.Provider value={ctx}>
              <Scrollable.Viewport fill scrollbars="y">
                <Stack gap={0}>
                  {previewIds.map((id) => (
                    <DocListItemComponent
                      key={id}
                      groupId="preview"
                      itemId={id}
                    />
                  ))}
                </Stack>
              </Scrollable.Viewport>
            </DocExplorerContext.Provider>
          )}
        </Stack>
      ) : null}

      <DialogFooter>
        <DialogFooterActions data-myoxus-ui-role="collection-editor-actions">
          <Button onClick={onCancel}>{t["Cancel"]()}</Button>
          <Button variant="primary" onClick={onSave}>
            {t["com.myoxus.editCollection.save"]()}
          </Button>
        </DialogFooterActions>
      </DialogFooter>
    </Stack>
  );
}

/** Collection editor modal powered by Mantine `useForm`, `Tabs`, and `DocPicker`. */
export function CollectionEditorDialog({
  close,
  collectionId,
  mode,
  returnFocusRef,
}: DialogComponentProps<WORKSPACE_DIALOG_SCHEMA["collection-editor"]>) {
  const t = useI18n();
  const svc = useService(CollectionService);
  const entry = useLiveData(svc.collection$(collectionId));
  const data = useLiveData(entry?.info$);

  const [visible, setVisible] = useState(true);
  const [tab, setTab] = useState<"page" | "rule">(
    () => mode ?? (data && data.rules.filters.length > 0 ? "rule" : "page"),
  );
  const form = useForm<{ allowList: string[]; filters: FilterParams[] }>({
    initialValues: {
      allowList: data?.allowList ?? [],
      filters: data?.rules.filters ?? [],
    },
  });

  if (!entry || !data) return null;

  const persist = (allowList: string[], filters: FilterParams[]) => {
    const next: CollectionInfo = { ...data, allowList, rules: { filters } };
    svc.updateCollection(next.id, next);
    setVisible(false);
  };

  return (
    <Modal
      open={visible}
      returnFocusRef={returnFocusRef}
      onExitTransitionEnd={() => close()}
      onOpenChange={(next) => !next && setVisible(false)}
      title={data.name?.trim() || t["Untitled"]()}
      width="xl"
      height="80%"
      contentOptions={{ bodyOverflow: "hidden" }}
    >
      <Stack data-myoxus-ui-role="collection-editor" gap="sm" h="100%" mih={0}>
        <Tabs
          fill
          value={tab}
          onChange={(val) => (val === "page" || val === "rule") && setTab(val)}
        >
          <TabsList data-myoxus-ui-role="collection-editor-tabs">
            <TabsTrigger value="page">
              {t["com.myoxus.editCollection.pages"]()}
            </TabsTrigger>
            <TabsTrigger value="rule">
              {t["com.myoxus.editCollection.rules"]()}
            </TabsTrigger>
          </TabsList>
          <TabsContent value="page" fill layout="stack">
            <DocPicker
              init={form.values.allowList}
              multiple
              onCancel={() => setVisible(false)}
              onConfirm={(ids) => {
                form.setFieldValue("allowList", ids);
                persist(ids, form.values.filters);
              }}
            />
          </TabsContent>
          <TabsContent value="rule" fill layout="stack">
            <RulesWorkbench
              filters={form.values.filters}
              allowList={form.values.allowList}
              onFilters={(next) => form.setFieldValue("filters", next)}
              onAllowList={(next) => form.setFieldValue("allowList", next)}
              onManual={() => setTab("page")}
              onCancel={() => setVisible(false)}
              onSave={() => persist(form.values.allowList, form.values.filters)}
            />
          </TabsContent>
        </Tabs>
      </Stack>
    </Modal>
  );
}
