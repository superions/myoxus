// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

/**
 * Saved-filter toolbar — unified `ListViewToolbar` for `/all` combining
 * in-memory search, the All/Tags scope switch, ad-hoc filters, and personal
 * saved-filter shortcuts backed by `WorkspaceLocalState`.
 */
import { AddFilterMenu } from "@myoxus/core/components/filter";
import { useWorkspaceTagCommands } from "@myoxus/core/components/tags";
import type { AllDocsSavedFilter } from "@myoxus/core/modules/all-docs";
import type { FilterParams } from "@myoxus/core/modules/collection-rules";
import { TagService } from "@myoxus/core/modules/tag";
import { useI18n } from "@myoxus/i18n";
import {
  AddTagIcon,
  CloseIcon,
  EditIcon,
  FilterIcon,
} from "@myoxus/icons/react";
import { useLiveData, useService } from "@myoxus/infra";
import {
  Button,
  FilterBar,
  FilterChip,
  FilterChipTrigger,
  IconButton,
  ListViewToolbar,
  Menu,
  MyoxusSegmentedControl,
  SearchInput,
  Tooltip,
  usePromptModal,
} from "@myoxus/ui-facade";
import { useCallback, useState } from "react";

export const SavedFilterItem = ({
  savedFilter,
  isActive,
  onClick,
  onClickRemove,
}: {
  savedFilter: AllDocsSavedFilter;
  onClickRemove: () => void;
  isActive: boolean;
  onClick: () => void;
}) => {
  const t = useI18n();
  return (
    <FilterChip active={isActive} data-myoxus-ui-role="saved-filter-chip">
      <FilterChipTrigger
        tone={isActive ? "primary" : "secondary"}
        onClick={onClick}
      >
        {savedFilter.name || t["Untitled"]()}
      </FilterChipTrigger>
      {isActive && (
        <IconButton
          aria-label={t["com.myoxus.common.remove"]()}
          onClick={(e) => {
            e.stopPropagation();
            onClickRemove();
          }}
        >
          <CloseIcon />
        </IconButton>
      )}
    </FilterChip>
  );
};

/**
 * Isolated tag-creation button so `/all` does not subscribe to
 * `tagService.tagList.catalogState$` (or start its 5-second tag catalog poll)
 * unless the Tags scope is actually active.
 */
const CreateTagToolbarAction = () => {
  const t = useI18n();
  const tagService = useService(TagService);
  const tagCommands = useWorkspaceTagCommands();
  const catalogState = useLiveData(tagService.tagList.catalogState$);
  const { openPromptModal } = usePromptModal();

  const handleCreateTag = useCallback(() => {
    openPromptModal({
      title: t["com.myoxus.rootAppSidebar.tags.new-tag"](),
      inputOptions: {
        "aria-label": t["com.myoxus.rootAppSidebar.tags.new-tag"](),
        placeholder: t["com.myoxus.tags.create-tag.placeholder"](),
      },
      confirmText: t["Create"](),
      cancelText: t["Cancel"](),
      onConfirm: async (name) => {
        await tagCommands.createTag(name, tagService.randomTagColor());
      },
    });
  }, [openPromptModal, t, tagCommands, tagService]);

  return (
    <Button
      disabled={catalogState.status !== "ready"}
      onClick={handleCreateTag}
      prefix={<AddTagIcon />}
      variant="secondary"
    >
      {t["com.myoxus.rootAppSidebar.tags.new-tag"]()}
    </Button>
  );
};

export const AllDocsSavedFilters = ({
  activeSavedFilterId,
  allActive,
  tagsActive,
  savedFilters,
  searchQuery,
  onSearchChange,
  onActiveAll,
  onActiveTags,
  onActiveSavedFilter,
  onEditSavedFilter,
  onRemoveSavedFilter,
  onAddFilter,
  hiddenAdd,
}: {
  activeSavedFilterId: string | null;
  allActive: boolean;
  tagsActive: boolean;
  savedFilters: AllDocsSavedFilter[];
  searchQuery: string;
  onSearchChange: (next: string) => void;
  onActiveAll: () => void;
  onActiveTags: () => void;
  onActiveSavedFilter: (savedFilterId: string) => void;
  onEditSavedFilter: () => void;
  onRemoveSavedFilter: (savedFilterId: string) => void;
  onAddFilter: (params: FilterParams) => void;
  hiddenAdd?: boolean;
}) => {
  const t = useI18n();

  const savedFiltersRow =
    savedFilters.length > 0 ? (
      <FilterBar data-myoxus-ui-role="saved-filter-bar">
        {savedFilters.map((savedFilter) => (
          <SavedFilterItem
            key={savedFilter.id}
            savedFilter={savedFilter}
            isActive={activeSavedFilterId === savedFilter.id}
            onClick={() => {
              if (activeSavedFilterId !== savedFilter.id) {
                onActiveSavedFilter(savedFilter.id);
              }
            }}
            onClickRemove={() => {
              onRemoveSavedFilter(savedFilter.id);
            }}
          />
        ))}
        {activeSavedFilterId ? (
          <Tooltip content={t["com.myoxus.all-docs.saved-filters.edit"]()}>
            <IconButton
              aria-label={t["com.myoxus.all-docs.saved-filters.edit"]()}
              onClick={onEditSavedFilter}
            >
              <EditIcon />
            </IconButton>
          </Tooltip>
        ) : null}
      </FilterBar>
    ) : undefined;

  return (
    <ListViewToolbar
      actions={tagsActive ? <CreateTagToolbarAction /> : undefined}
      activeFilters={savedFiltersRow}
      filters={
        !hiddenAdd ? <AddAdHocFilter onAddFilter={onAddFilter} /> : undefined
      }
      scope={
        <MyoxusSegmentedControl
          aria-label={t["All content"]()}
          data={[
            {
              label: t["com.myoxus.all-docs.pinned-collection.all"](),
              value: "all",
            },
            {
              label: t["Tags"](),
              value: "tags",
            },
          ]}
          data-myoxus-ui-role="all-docs-scope"
          layout="inline"
          onChange={(next) => {
            if (next === "tags") {
              if (!tagsActive) onActiveTags();
            } else if (!allActive) {
              onActiveAll();
            }
          }}
          value={tagsActive ? "tags" : allActive ? "all" : ""}
        />
      }
      search={
        <SearchInput
          aria-label={t["com.myoxus.common.search"]()}
          onChange={onSearchChange}
          placeholder={t["com.myoxus.common.search"]()}
          value={searchQuery}
        />
      }
    />
  );
};

export const AddAdHocFilter = ({
  onAddFilter,
}: {
  onAddFilter: (params: FilterParams) => void;
}) => {
  const t = useI18n();
  const [open, setOpen] = useState(false);
  return (
    <Menu
      contentOptions={{
        align: "start",
        panelWidth: "default",
        style: { minWidth: "min(16.5rem, calc(100vw - 2rem))" },
      }}
      rootOptions={{
        closeOnItemClick: false,
        open,
        onOpenChange: setOpen,
      }}
      items={
        <AddFilterMenu
          includeAllPagesOnly
          onAdd={(params) => {
            onAddFilter(params);
            setOpen(false);
          }}
        />
      }
    >
      <FilterChipTrigger
        prefix={<FilterIcon />}
        aria-label={t["com.myoxus.filter"]()}
        data-myoxus-ui-role="all-docs-filter-trigger"
      >
        {t["com.myoxus.filter"]()}
      </FilterChipTrigger>
    </Menu>
  );
};
