// SPDX-License-Identifier: AGPL-3.0-or-later
// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors

import { DocDisplayMetaService } from "@myoxus/core/modules/doc-display-meta";
import { useI18n } from "@myoxus/i18n";
import {
  ArrowDownSmallIcon,
  ArrowUpSmallIcon,
  CollapseIcon,
  EdgelessIcon,
  ExpandIcon,
  InvisibleIcon,
  LinkIcon,
  MoreHorizontalIcon,
  PageIcon,
  SettingsIcon,
  SortIcon,
  TextIcon,
} from "@myoxus/icons/react";
import { useLiveData, useService } from "@myoxus/infra";
import {
  Alert,
  Box,
  Button,
  Divider,
  EmptyState,
  Group,
  IconButton,
  Menu,
  MenuItem,
  MyoxusText,
  Scrollable,
  SearchInput,
  Stack,
  StructureTreeCollapseButton,
  StructureTreeContent,
  StructureTreeLabel,
  StructureTreeRoot,
  StructureTreeRow,
} from "@myoxus/ui-facade";
import { NoteDisplayMode } from "@virgultum/editor/model";
import type {
  EditorOutlineControls,
  EditorOutlineEntryControls,
  EditorOutlineState,
} from "@virgultum/editor/shared/services";
import {
  Fragment,
  useCallback,
  useEffect,
  useMemo,
  useRef,
  useState,
  useSyncExternalStore,
} from "react";
import { editorGlyph } from "./glyphs";

function ReferenceIcon({ docId }: { docId: string }) {
  const display = useService(DocDisplayMetaService);
  const Icon = useLiveData(display.icon$(docId));
  return <Icon />;
}

type OutlineTreeEntry = EditorOutlineState["entries"][number];

const FILTER_MIN_HEADINGS = 6;

function computeCollapsibleEntryIds(entries: readonly OutlineTreeEntry[]) {
  const parents = new Set<string>();
  for (let index = 0; index < entries.length - 1; index += 1) {
    if (entries[index + 1]!.level > entries[index]!.level) {
      parents.add(entries[index]!.id);
    }
  }
  return parents;
}

function visibleOutlineEntries(
  entries: readonly OutlineTreeEntry[],
  collapsedIds: ReadonlySet<string>,
  filterQuery: string,
): OutlineTreeEntry[] {
  const normalized = filterQuery.trim().toLocaleLowerCase();
  if (normalized) {
    return entries.filter((entry) =>
      entry.label.toLocaleLowerCase().includes(normalized),
    );
  }
  const result: OutlineTreeEntry[] = [];
  let hiddenBelowLevel: number | null = null;
  for (const entry of entries) {
    if (hiddenBelowLevel !== null) {
      if (entry.level > hiddenBelowLevel) continue;
      hiddenBelowLevel = null;
    }
    result.push(entry);
    if (collapsedIds.has(entry.id)) {
      hiddenBelowLevel = entry.level;
    }
  }
  return result;
}

export function EditorOutlineEntry({
  entry,
  active,
  showIcon,
  disabled,
  activate,
  collapsible = false,
  collapsed = false,
  onToggleCollapse,
}: EditorOutlineEntryControls & {
  collapsible?: boolean;
  collapsed?: boolean;
  onToggleCollapse?: () => void;
}) {
  const t = useI18n();
  return (
    <StructureTreeContent level={entry.level}>
      <Group wrap="nowrap" align="center">
        {collapsible && onToggleCollapse ? (
          <StructureTreeCollapseButton
            collapsed={collapsed}
            aria-label={
              collapsed
                ? t["com.myoxus.common.expand-all"]()
                : t["com.myoxus.common.collapse-all"]()
            }
            onClick={(event) => {
              event.preventDefault();
              event.stopPropagation();
              onToggleCollapse();
            }}
            data-testid={`outline-collapse-${entry.id}`}
          />
        ) : null}
        <Box miw={0} flex={1}>
          <StructureTreeRow
            component="button"
            active={active}
            disabled={disabled}
            title={entry.label}
            data-outline-id={entry.id}
            onClick={(event) => activate(event.shiftKey)}
            leftSection={showIcon ? editorGlyph(entry.icon) : undefined}
            label={
              <StructureTreeLabel>
                {entry.segments?.map((segment, index) => (
                  <Fragment key={index}>
                    {segment.docId ? (
                      <ReferenceIcon docId={segment.docId} />
                    ) : segment.unavailable ? (
                      <LinkIcon />
                    ) : null}
                    {segment.text}
                  </Fragment>
                )) ?? entry.label}
              </StructureTreeLabel>
            }
          />
        </Box>
      </Group>
    </StructureTreeContent>
  );
}

function OutlineNote({
  note,
  state,
  controls,
}: {
  note: EditorOutlineState["notes"][number];
  state: EditorOutlineState;
  controls: EditorOutlineControls;
}) {
  const t = useI18n();
  // Keep the native drag source registered while selection and drop state rerender.
  const root = useRef<HTMLDivElement>(null);
  useEffect(
    () => (root.current ? controls.bindNote(root.current, note.id) : undefined),
    [controls, note.id],
  );
  const modeLabel =
    note.mode === NoteDisplayMode.DocOnly
      ? state.labels.modePage
      : note.mode === NoteDisplayMode.EdgelessOnly
        ? state.labels.modeEdgeless
        : state.labels.modeBoth;
  return (
    <Box
      ref={root}
      data-note-id={note.id}
      onClick={(event) => {
        if (!(event.target as HTMLElement).closest("[data-outline-id]"))
          controls.select(note.id, event.shiftKey);
      }}
      onDoubleClick={() => controls.fit(note.id)}
    >
      {state.drop?.id === note.id && state.drop.edge === "top" && <Divider />}
      {state.sorting && (
        <Group
          justify="space-between"
          wrap="nowrap"
          onClick={(event) => event.stopPropagation()}
          onDoubleClick={(event) => event.stopPropagation()}
        >
          <Button
            variant={note.selected ? "secondary" : "plain"}
            onClick={(event) => controls.select(note.id, event.shiftKey)}
            onDoubleClick={() => controls.fit(note.id)}
          >
            {note.mode === NoteDisplayMode.EdgelessOnly ? (
              <InvisibleIcon />
            ) : (
              new Intl.NumberFormat(t.language).format(note.index + 1)
            )}
          </Button>
          <Menu
            items={
              <>
                {[
                  NoteDisplayMode.DocAndEdgeless,
                  NoteDisplayMode.DocOnly,
                  NoteDisplayMode.EdgelessOnly,
                ].map((mode) => (
                  <MenuItem
                    key={mode}
                    disabled={state.readonly}
                    checked={note.mode === mode}
                    prefixIcon={
                      mode === NoteDisplayMode.DocOnly ? (
                        <PageIcon />
                      ) : mode === NoteDisplayMode.EdgelessOnly ? (
                        <EdgelessIcon />
                      ) : (
                        <LinkIcon />
                      )
                    }
                    onSelect={() => controls.changeMode(note.id, mode)}
                  >
                    {mode === NoteDisplayMode.DocOnly
                      ? state.labels.modePage
                      : mode === NoteDisplayMode.EdgelessOnly
                        ? state.labels.modeEdgeless
                        : state.labels.modeBoth}
                  </MenuItem>
                ))}
              </>
            }
          >
            <IconButton
              aria-label={`${t["com.myoxus.editor.note.display-mode"]()} · ${modeLabel}`}
              tooltip={modeLabel}
            >
              <MoreHorizontalIcon />
            </IconButton>
          </Menu>
        </Group>
      )}
      {note.entries.map((entry) => (
        <EditorOutlineEntry
          key={entry.id}
          entry={entry}
          active={state.activeId === entry.id}
          showIcon={state.showIcons}
          disabled={note.mode === NoteDisplayMode.EdgelessOnly}
          activate={(multiple) => {
            controls.select(note.id, !!multiple);
            if (!state.edgeless) controls.navigate(entry.id);
          }}
        />
      ))}
      {state.drop?.id === note.id && state.drop.edge === "bottom" && (
        <Divider />
      )}
    </Box>
  );
}

export function EditorDocumentOutline({
  controls,
}: {
  controls: EditorOutlineControls;
}) {
  const t = useI18n();
  const state = useSyncExternalStore(controls.subscribe, controls.getSnapshot);
  const [filterQuery, setFilterQuery] = useState("");
  const [collapsedIds, setCollapsedIds] = useState<ReadonlySet<string>>(
    () => new Set(),
  );

  const collapsibleIds = useMemo(
    () => computeCollapsibleEntryIds(state.entries),
    [state.entries],
  );
  const filteredEntries = useMemo(
    () => visibleOutlineEntries(state.entries, collapsedIds, filterQuery),
    [collapsedIds, filterQuery, state.entries],
  );
  const toggleHeadingCollapse = useCallback((id: string) => {
    setCollapsedIds((prev) => {
      const next = new Set(prev);
      if (next.has(id)) next.delete(id);
      else next.add(id);
      return next;
    });
  }, []);
  const allCollapsed =
    collapsibleIds.size > 0 &&
    [...collapsibleIds].every((id) => collapsedIds.has(id));
  const toggleCollapseAll = useCallback(() => {
    setCollapsedIds((prev) => {
      const currentlyAllCollapsed =
        collapsibleIds.size > 0 &&
        [...collapsibleIds].every((id) => prev.has(id));
      return currentlyAllCollapsed ? new Set() : new Set(collapsibleIds);
    });
  }, [collapsibleIds]);
  const showFilter =
    !state.notes.length && state.entries.length >= FILTER_MIN_HEADINGS;
  const showCollapseAll = !state.notes.length && collapsibleIds.size > 0;
  const showToolbar = showFilter || showCollapseAll;

  return (
    <Stack
      data-myoxus-ui-role="document-outline"
      onKeyDown={(event) => {
        const key = event.key.toLowerCase();
        if (
          state.sorting &&
          (event.ctrlKey || event.metaKey) &&
          (key === "z" || (event.ctrlKey && key === "y"))
        ) {
          event.preventDefault();
          event.stopPropagation();
          controls.history(key === "y" || event.shiftKey);
        } else if (
          (event.key === "Enter" || event.key === " ") &&
          !(event.target instanceof HTMLInputElement)
        )
          event.stopPropagation();
      }}
    >
      {!state.hideHeader && (
        <Group justify="space-between" wrap="nowrap">
          <MyoxusText>{state.labels.title}</MyoxusText>
          <Group justify="end">
            <Menu
              items={
                <MenuItem
                  checked={state.showIcons}
                  prefixIcon={<TextIcon />}
                  onSelect={controls.toggleIcons}
                >
                  {t["com.myoxus.sidebar.outline.show-type-icon"]()}
                </MenuItem>
              }
            >
              <IconButton
                aria-label={state.labels.previewSettings}
                tooltip={state.labels.previewSettings}
              >
                <SettingsIcon />
              </IconButton>
            </Menu>
            <IconButton
              aria-label={state.labels.visibilityAndSort}
              tooltip={state.labels.visibilityAndSort}
              aria-pressed={state.sorting}
              variant={state.sorting ? "secondary" : "plain"}
              onClick={controls.toggleSorting}
            >
              <SortIcon />
            </IconButton>
          </Group>
        </Group>
      )}
      {showToolbar ? (
        <Group
          justify={showFilter ? "space-between" : "flex-end"}
          wrap="nowrap"
        >
          {showFilter ? (
            <Box miw={0} flex={1}>
              <SearchInput
                block
                clearable
                value={filterQuery}
                onChange={setFilterQuery}
                placeholder={t[
                  "com.myoxus.sidebar.outline.filter-placeholder"
                ]()}
                aria-label={t[
                  "com.myoxus.sidebar.outline.filter-placeholder"
                ]()}
                data-testid="outline-filter-input"
              />
            </Box>
          ) : null}
          {showCollapseAll ? (
            <IconButton
              size="sm"
              icon={allCollapsed ? <ExpandIcon /> : <CollapseIcon />}
              aria-label={
                allCollapsed
                  ? t["com.myoxus.common.expand-all"]()
                  : t["com.myoxus.common.collapse-all"]()
              }
              tooltip={
                allCollapsed
                  ? t["com.myoxus.common.expand-all"]()
                  : t["com.myoxus.common.collapse-all"]()
              }
              onClick={toggleCollapseAll}
              data-testid="outline-collapse-toggle"
            />
          ) : null}
        </Group>
      ) : null}
      <Scrollable.Viewport
        autosize
        maxHeight="popover"
        ref={controls.bindScroll}
      >
        <StructureTreeRoot>
          {state.title && (
            <EditorOutlineEntry
              entry={state.title}
              active={state.activeId === state.title.id}
              showIcon={false}
              activate={() => controls.navigate(state.title!.id)}
            />
          )}
          {state.notes.length ? (
            state.notes.map((note) => (
              <Fragment key={note.id}>
                {note.mode === NoteDisplayMode.EdgelessOnly &&
                  state.notes.find(
                    (n) => n.mode === NoteDisplayMode.EdgelessOnly,
                  )?.id === note.id && (
                    <MyoxusText tone="secondary">
                      {state.labels.hiddenContents}
                    </MyoxusText>
                  )}
                <OutlineNote note={note} state={state} controls={controls} />
              </Fragment>
            ))
          ) : (
            <>
              {state.previous !== undefined && (
                <Group justify="center">
                  <IconButton
                    aria-label={state.labels.previous}
                    tooltip={state.labels.previous}
                    data-testid="outline-window-previous"
                    onClick={() => controls.window(state.previous!)}
                  >
                    <ArrowUpSmallIcon />
                  </IconButton>
                </Group>
              )}
              {filteredEntries.map((entry) => (
                <EditorOutlineEntry
                  key={entry.id}
                  entry={entry}
                  active={state.activeId === entry.id}
                  showIcon={state.showIcons}
                  collapsible={
                    !filterQuery.trim() && collapsibleIds.has(entry.id)
                  }
                  collapsed={collapsedIds.has(entry.id)}
                  onToggleCollapse={() => toggleHeadingCollapse(entry.id)}
                  activate={() => controls.navigate(entry.id)}
                />
              ))}
              {state.next !== undefined && (
                <Group justify="center">
                  <IconButton
                    aria-label={state.labels.next}
                    tooltip={state.labels.next}
                    data-testid="outline-window-next"
                    onClick={() => controls.window(state.next!)}
                  >
                    <ArrowDownSmallIcon />
                  </IconButton>
                </Group>
              )}
            </>
          )}
          {!state.entries.length && !state.notes.length && (
            <EmptyState
              title={state.labels.emptyPlaceholder}
              data-testid="empty-panel-placeholder"
            />
          )}
          {state.entries.length > 0 &&
            !state.notes.length &&
            filteredEntries.length === 0 && (
              <EmptyState
                title={t["com.myoxus.editCollection.rules.empty.noResults"]()}
                data-testid="outline-filter-empty"
              />
            )}
        </StructureTreeRoot>
      </Scrollable.Viewport>
      {state.notice && (
        <Alert
          title={state.labels.hiddenNoticeTitle}
          withCloseButton
          closeButtonLabel={t[
            "com.myoxus.workspace-content-operation.action.close"
          ]()}
          onClose={controls.dismissNotice}
        >
          <MyoxusText>{state.labels.hiddenNoticeBody}</MyoxusText>
          <Button variant="secondary" onClick={controls.toggleSorting}>
            {state.labels.visibilityAndSort}
          </Button>
        </Alert>
      )}
    </Stack>
  );
}
