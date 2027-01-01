// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

import {
  TagService,
  type WorkspaceTagAssignmentCommit,
  WorkspaceTagAssignmentController,
} from "@myoxus/core/modules/tag";
import type { TagAssignmentState } from "@myoxus/core/modules/tag/stores/tag";
import { useI18n } from "@myoxus/i18n";
import { MoreHorizontalIcon, PlusIcon } from "@myoxus/icons/react";
import { useLiveData, useService } from "@myoxus/infra";
import {
  Alert,
  Box,
  Button,
  Group,
  IconButton,
  InlineContentTrigger,
  Loading,
  type MenuContentOptions,
  MenuDetailRow,
  MenuItem,
  type MenuRef,
  MenuSection,
  MenuSectionLabel,
  MenuSeparator,
  MyoxusText,
  Stack,
  type TagColorRole,
} from "@myoxus/ui-facade";
import {
  type CSSProperties,
  type ReactElement,
  type ReactNode,
  type Ref,
  useCallback,
  useEffect,
  useMemo,
  useReducer,
  useRef,
  useState,
} from "react";

import { useWorkspaceTagColorOptions } from "./color-options";
import { InlinePickerShell, PickerMenuPanel } from "./pill-picker-core";
import {
  InlineTagList,
  type TagColor,
  TagEditMenu,
  TagItem,
  type TagLike,
  type TagMetadataUpdate,
} from "./tag-item-and-menu";
import { useWorkspaceTagCommands } from "./use-workspace-tag-commands";

export type TagSelectionCallbacks = {
  selectedTags: string[];
  onSelectTag: (tagId: string) => void | Promise<void>;
  onDeselectTag: (tagId: string) => void | Promise<void>;
};

export type TagLifecycleCallbacks = {
  onCreateTag: (name: string, color: TagColorRole) => Promise<TagLike>;
  onTagUpdate: (id: string, metadata: TagMetadataUpdate) => Promise<boolean>;
  onTagArchive: (id: string) => void | Promise<void>;
  onRestoreTag?: (id: string) => void | Promise<void>;
  jumpToTag?: (id: string) => void;
  lifecycleDisabled?: boolean;
};

export type TagsEditorProps = TagSelectionCallbacks &
  TagLifecycleCallbacks & {
    tags: TagLike[];
    tagColors: TagColor[];
    tagMode: "inline-tag" | "db-label";
    feedback?: ReactNode;
    style?: CSSProperties;
  };

type InlineOverlayProps = {
  placeholder?: ReactNode;
  /** Custom menu trigger element (avoids wrapping interactive buttons in a secondary role="button" box). */
  trigger?: ReactElement;
  className?: string;
  block?: boolean;
  readonly?: boolean;
  title?: ReactNode;
  modalMenu?: boolean;
  menuClassName?: string;
  menuPanelWidth?: MenuContentOptions["panelWidth"];
  ref?: Ref<MenuRef>;
  onEditorClose?: () => void;
};

export type TagsInlineEditorProps = TagsEditorProps & InlineOverlayProps;

function pickTagsByIds(
  ids: readonly string[],
  catalog: readonly TagLike[],
): TagLike[] {
  const index = new Map(catalog.map((item) => [item.id, item]));
  const result: TagLike[] = [];
  for (const id of ids) {
    const found = index.get(id);
    if (found) result.push(found);
  }
  return result;
}

function useTagPickerState(props: TagsEditorProps) {
  const {
    lifecycleDisabled = false,
    onCreateTag,
    onDeselectTag,
    onSelectTag,
    selectedTags,
    tagColors,
    tags,
  } = props;
  const [filterInput, setFilterInput] = useState("");
  const [colorCursor, cycleColor] = useReducer(
    (pos: number) => (tagColors.length > 0 ? (pos + 1) % tagColors.length : 0),
    tagColors.length > 0 ? tags.length % tagColors.length : 0,
  );

  const trimmedQuery = filterInput.trim();
  const creationColor: TagColorRole =
    tagColors[colorCursor]?.value ?? "tag.blue";

  const selectedEntries = useMemo(
    () => pickTagsByIds(selectedTags, tags),
    [selectedTags, tags],
  );

  const availableMatches = useMemo(() => {
    const lowered = trimmedQuery.toLowerCase();
    return tags.filter(
      (entry) => !entry.archived && entry.name.toLowerCase().includes(lowered),
    );
  }, [tags, trimmedQuery]);

  const creationEnabled = !lifecycleDisabled && trimmedQuery.length > 0;
  const totalOptionCount = availableMatches.length + (creationEnabled ? 1 : 0);

  const pickAt = useCallback(
    async (optionIdx: number) => {
      try {
        if (creationEnabled && optionIdx === availableMatches.length) {
          const createdTag = await onCreateTag(trimmedQuery, creationColor);
          cycleColor();
          await onSelectTag(createdTag.id);
        } else {
          const chosen = availableMatches[optionIdx];
          if (!chosen) return;
          if (selectedTags.includes(chosen.id)) {
            await onDeselectTag(chosen.id);
          } else {
            await onSelectTag(chosen.id);
          }
        }
        setFilterInput("");
      } catch {
        // Caller command layer owns user-visible error notifications.
      }
    },
    [
      availableMatches,
      creationColor,
      creationEnabled,
      onCreateTag,
      onDeselectTag,
      onSelectTag,
      selectedTags,
      trimmedQuery,
    ],
  );

  return {
    availableMatches,
    creationColor,
    creationEnabled,
    filterInput,
    pickAt,
    selectedEntries,
    setFilterInput,
    totalOptionCount,
  };
}

function TagCreateOption({
  color,
  focused,
  index,
  mode,
  onHover,
  onSelect,
  query,
}: {
  color: TagColorRole;
  focused: boolean;
  index: number;
  mode: TagsEditorProps["tagMode"];
  onHover: () => void;
  onSelect: () => void;
  query: string;
}) {
  const i18n = useI18n();
  return (
    <>
      <MenuSeparator />
      <MenuSection data-myoxus-ui-role="tag-create-section">
        <MenuSectionLabel>
          {i18n["com.myoxus.tags.empty.new-tag-button"]()}
        </MenuSectionLabel>
        <MenuItem
          active={focused}
          closeMenuOnClick={false}
          data-focused={focused || undefined}
          data-myoxus-ui-role="tag-selector-item"
          data-option-index={index}
          data-tag-option-index={index}
          data-testid="tag-selector-item"
          onClick={onSelect}
          onMouseEnter={onHover}
          prefixIcon={<PlusIcon />}
        >
          <Group
            data-myoxus-ui-role="tag-create-option"
            gap={0}
            miw={0}
            wrap="nowrap"
          >
            <MyoxusText component="span" typographySlot="nav">
              {i18n["Create"]()}
            </MyoxusText>
            <TagItem
              mode={mode}
              tag={{ color, id: "create-new-tag", name: query }}
            />
          </Group>
        </MenuItem>
      </MenuSection>
    </>
  );
}

/** Interactive tag picker panel with inline chips, search, creation, and tag actions. */
export function TagsEditor(props: TagsEditorProps) {
  const i18n = useI18n();
  const picker = useTagPickerState(props);
  const doneCaption = i18n["com.myoxus.m.explorer.tag.rename-confirm"]();

  return (
    <PickerMenuPanel
      doneLabel={doneCaption}
      doneText={doneCaption}
      footer={props.feedback}
      headerRole="tags-editor-selected-tags"
      onQueryChange={picker.setFilterInput}
      onRemoveId={(id) => void props.onDeselectTag(id)}
      onSelectIndex={(index) => void picker.pickAt(index)}
      optionCount={picker.totalOptionCount}
      panelRole="tags-editor-panel"
      placeholder={i18n["com.myoxus.search-tags.placeholder"]()}
      query={picker.filterInput}
      renderHeaderChips={(focusedPill, inputNode) => (
        <InlineTagList
          focusedIndex={focusedPill}
          onRemoved={(id) => void props.onDeselectTag(id)}
          tagMode={props.tagMode}
          tags={picker.selectedEntries}
        >
          {inputNode}
        </InlineTagList>
      )}
      renderOptions={(focusedOption, onPicked, onHoverOption) => (
        <>
          {picker.availableMatches.length === 0 ? (
            <MenuSectionLabel data-myoxus-ui-role="tag-selector-empty">
              {i18n["com.myoxus.rootAppSidebar.tags.empty"]()}
            </MenuSectionLabel>
          ) : (
            picker.availableMatches.map((entry, idx) => {
              const highlighted = focusedOption === idx;
              return (
                <MenuDetailRow
                  key={entry.id}
                  data-myoxus-ui-role="tag-selector-row"
                  right={
                    props.lifecycleDisabled ? undefined : (
                      <TagEditMenu
                        colors={props.tagColors}
                        jumpToTag={props.jumpToTag}
                        onTagArchive={(id) => void props.onTagArchive(id)}
                        onTagRestore={
                          props.onRestoreTag
                            ? (id) => void props.onRestoreTag?.(id)
                            : undefined
                        }
                        onTagUpdate={props.onTagUpdate}
                        tag={entry}
                      >
                        <IconButton
                          aria-label={i18n["Edit"]()}
                          icon={<MoreHorizontalIcon />}
                        />
                      </TagEditMenu>
                    )
                  }
                >
                  <MenuItem
                    active={highlighted}
                    block
                    closeMenuOnClick={false}
                    data-focused={highlighted || undefined}
                    data-myoxus-ui-role="tag-selector-item"
                    data-option-index={idx}
                    data-tag-id={entry.id}
                    data-tag-option-index={idx}
                    data-tag-value={entry.name}
                    data-testid="tag-selector-item"
                    onClick={() => {
                      void picker.pickAt(idx);
                      onPicked();
                    }}
                    onMouseEnter={() => onHoverOption(idx)}
                    selected={props.selectedTags.includes(entry.id)}
                  >
                    <TagItem mode={props.tagMode} tag={entry} />
                  </MenuItem>
                </MenuDetailRow>
              );
            })
          )}
          {picker.creationEnabled ? (
            <TagCreateOption
              color={picker.creationColor}
              focused={focusedOption === picker.availableMatches.length}
              index={picker.availableMatches.length}
              mode={props.tagMode}
              onHover={() => onHoverOption(picker.availableMatches.length)}
              onSelect={() => {
                void picker.pickAt(picker.availableMatches.length);
                onPicked();
              }}
              query={picker.filterInput}
            />
          ) : null}
        </>
      )}
      sectionLabel={i18n["Tags"]()}
      sectionRole="tags-editor-selector"
      selectedIds={props.selectedTags}
      style={props.style}
    />
  );
}

export function TagsInlineEditor(props: TagsInlineEditorProps) {
  const {
    block,
    className,
    menuClassName,
    menuPanelWidth = "large",
    modalMenu,
    onEditorClose,
    placeholder,
    readonly,
    ref,
    title,
    trigger,
    ...editorProps
  } = props;

  const selectedEntries = useMemo(
    () => pickTagsByIds(editorProps.selectedTags, editorProps.tags),
    [editorProps.selectedTags, editorProps.tags],
  );
  const hasNoTags = selectedEntries.length === 0;
  const triggerBody = hasNoTags ? (
    placeholder
  ) : (
    <InlineTagList tagMode={editorProps.tagMode} tags={selectedEntries} />
  );

  // Preserve a stable native button trigger in desktop block mode for focus restoration.
  const triggerElement =
    (!readonly ? trigger : undefined) ??
    (!readonly && block && !BUILD_CONFIG.isMobileEdition ? (
      <InlineContentTrigger
        className={className}
        data-empty={hasNoTags}
        data-myoxus-ui-role="tags-inline-editor"
        data-readonly="false"
        style={editorProps.style}
      >
        {triggerBody}
      </InlineContentTrigger>
    ) : (
      <Box
        className={className}
        data-empty={hasNoTags}
        data-myoxus-ui-role="tags-inline-editor"
        data-readonly={Boolean(readonly)}
        display="flex"
        style={editorProps.style}
        w={block ? "100%" : undefined}
      >
        {triggerBody}
      </Box>
    ));

  if (readonly) {
    return triggerElement;
  }

  return (
    <InlinePickerShell
      menuClassName={menuClassName}
      menuPanelWidth={menuPanelWidth}
      modalMenu={modalMenu}
      onClose={onEditorClose}
      panel={() => <TagsEditor {...editorProps} />}
      readonly={readonly}
      ref={ref}
      title={title}
      trigger={triggerElement}
    />
  );
}

type ManagedWorkspaceTagKeys =
  | "tags"
  | "tagColors"
  | keyof TagLifecycleCallbacks
  | "onSelectTag"
  | "onDeselectTag";

export type WorkspaceTagsInlineEditorProps = Omit<
  TagsInlineEditorProps,
  Exclude<ManagedWorkspaceTagKeys, "jumpToTag" | "lifecycleDisabled">
> & {
  commit: WorkspaceTagAssignmentCommit;
  assignmentState?: TagAssignmentState;
};

export type WorkspaceTagsMenuEditorProps = Pick<
  WorkspaceTagsInlineEditorProps,
  "commit" | "jumpToTag" | "selectedTags" | "tagMode" | "assignmentState"
>;

function TagCatalogStatusBanner({
  error,
  onRetry,
  status,
}: {
  status: string;
  error?: unknown;
  onRetry: () => void;
}) {
  const i18n = useI18n();
  if (status === "ready") return null;
  return (
    <Stack data-myoxus-ui-role="workspace-tags-state">
      {status === "loading" ? (
        <Stack data-testid="workspace-tags-loading">
          <Loading />
        </Stack>
      ) : null}
      {error ? (
        <Alert
          data-testid="workspace-tags-catalog-error"
          title={i18n["com.myoxus.tags.catalog.load-failed"]()}
        >
          <Button onClick={onRetry} variant="secondary">
            {i18n["Retry"]()}
          </Button>
        </Alert>
      ) : null}
    </Stack>
  );
}

function useWorkspaceTagPickerController(
  selectedTags: string[],
  commit: WorkspaceTagAssignmentCommit,
  externalAssignmentState?: TagAssignmentState,
) {
  const i18n = useI18n();
  const tagService = useService(TagService);
  const palette = useWorkspaceTagColorOptions();
  const commands = useWorkspaceTagCommands();
  const catalogState = useLiveData(tagService.tagList.catalogState$);
  const tagMetas = useLiveData(tagService.tagList.tagMetas$);
  const latestCommit = useRef(commit);
  latestCommit.current = commit;

  const controller = useMemo(
    () =>
      new WorkspaceTagAssignmentController(selectedTags, (nextIds) =>
        latestCommit.current(nextIds),
      ),
    // eslint-disable-next-line react-hooks/exhaustive-deps -- external selectedTags are synchronized below
    [],
  );

  useEffect(() => {
    controller.setConfirmedIds(selectedTags);
  }, [controller, selectedTags]);

  const assignment = useLiveData(controller.state$);

  const catalogEntries = useMemo<TagLike[]>(
    () =>
      tagMetas.map((entry) => ({
        archived: entry.archived,
        color: entry.color,
        description: entry.description ?? undefined,
        id: entry.id,
        name: entry.name,
      })),
    [tagMetas],
  );

  const catalogReady =
    catalogState.status === "ready" &&
    (!externalAssignmentState || externalAssignmentState.status === "ready");
  const retryCatalog = useCallback(() => {
    void tagService.tagList.retryCatalog().catch(() => undefined);
  }, [tagService]);

  const effectiveCatalogStatus =
    catalogState.status !== "ready"
      ? catalogState.status
      : (externalAssignmentState?.status ?? "ready");
  const effectiveCatalogError =
    effectiveCatalogStatus === "error"
      ? (catalogState.error ?? externalAssignmentState?.error)
      : null;

  const assignmentBanner =
    assignment.status === "saving" ? (
      <Stack data-testid="workspace-tags-loading">
        <Loading />
      </Stack>
    ) : assignment.status === "error" ? (
      <Alert
        data-testid="workspace-tags-assignment-error"
        title={commands.errorMessage(assignment.error)}
      >
        <Button onClick={() => controller.retry()} variant="secondary">
          {i18n["Retry"]()}
        </Button>
      </Alert>
    ) : null;

  return {
    catalogBanner: (
      <TagCatalogStatusBanner
        error={effectiveCatalogError}
        onRetry={retryCatalog}
        status={effectiveCatalogStatus}
      />
    ),
    catalogReady,
    canRenderEditor:
      catalogReady ||
      catalogEntries.length > 0 ||
      assignment.projectedIds.length > 0,
    boundProps: {
      feedback: assignmentBanner,
      lifecycleDisabled: assignment.status !== "idle" || !catalogReady,
      onCreateTag: commands.createTag,
      onDeselectTag: (id: string) => controller.deselect(id),
      onRestoreTag: (id: string) => void commands.restoreTag(id),
      onSelectTag: (id: string) => controller.select(id),
      onTagArchive: (id: string) => void commands.archiveTags([id]),
      onTagUpdate: commands.updateTag,
      selectedTags: assignment.projectedIds,
      tagColors: palette,
      tags: catalogEntries,
    },
  };
}

export function WorkspaceTagsMenuEditor({
  assignmentState,
  commit,
  jumpToTag,
  selectedTags,
  tagMode,
}: WorkspaceTagsMenuEditorProps) {
  const state = useWorkspaceTagPickerController(
    selectedTags,
    commit,
    assignmentState,
  );
  return (
    <>
      {state.canRenderEditor && state.catalogReady ? (
        <TagsEditor
          {...state.boundProps}
          jumpToTag={jumpToTag}
          tagMode={tagMode}
        />
      ) : null}
      {state.catalogBanner}
    </>
  );
}

export function WorkspaceTagsInlineEditor({
  assignmentState,
  commit,
  onEditorClose,
  ref,
  selectedTags,
  ...rest
}: WorkspaceTagsInlineEditorProps) {
  const state = useWorkspaceTagPickerController(
    selectedTags,
    commit,
    assignmentState,
  );
  return (
    <>
      {state.canRenderEditor ? (
        <TagsInlineEditor
          {...state.boundProps}
          {...rest}
          onEditorClose={onEditorClose}
          readonly={rest.readonly || !state.catalogReady}
          ref={ref}
        />
      ) : null}
      {state.catalogBanner}
    </>
  );
}
