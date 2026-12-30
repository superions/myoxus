// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

import {
  type Member,
  MemberSearchService,
} from "@myoxus/core/modules/permissions";
import { PublicUserService } from "@myoxus/core/modules/server";
import { useI18n } from "@myoxus/i18n";
import { useLiveData, useService } from "@myoxus/infra";
import {
  Alert,
  Avatar,
  BadgeList,
  BadgeListItem,
  Box,
  CloseButton,
  CommandCombobox,
  Group,
  Loading,
  MenuItem,
  MenuOptionButton,
  type MenuRef,
  MenuScrollableSection,
  MyoxusText,
  Pill,
  PillsInput,
  RemovableBadge,
  Skeleton,
  Stack,
  useCommandCombobox,
  useModalPortalTarget,
} from "@myoxus/ui-facade";
import { debounce } from "lodash-es";
import {
  type CSSProperties,
  type HTMLAttributes,
  type PropsWithChildren,
  type ReactNode,
  type Ref,
  useEffect,
  useMemo,
  useState,
} from "react";

import { InlinePickerShell, PickerMenuPanel } from "../tags/pill-picker-core";

export interface MemberItemProps {
  userId: string;
  idx?: number;
  maxWidth?: number | string;
  focused?: boolean;
  onRemove?: () => void;
  style?: CSSProperties;
}

export function MemberItem({
  focused,
  idx,
  maxWidth,
  onRemove,
  style,
  userId,
}: MemberItemProps) {
  const t = useI18n();
  const publicUsers = useService(PublicUserService);
  const member = useLiveData(publicUsers.publicUser$(userId));
  const loading = useLiveData(publicUsers.isLoading$(userId));

  useEffect(() => {
    if (userId) publicUsers.revalidate(userId);
  }, [publicUsers, userId]);

  const missing = !member || ("removed" in member && member.removed);
  const name = !missing ? (member.name ?? undefined) : undefined;

  return (
    <BadgeListItem data-idx={idx} style={style} title={name}>
      <RemovableBadge
        data-testid="member-selector-chip"
        onRemove={onRemove}
        selected={focused}
        style={maxWidth ? { maxWidth } : undefined}
        prefix={
          missing ? undefined : (
            <Avatar name={member.name ?? ""} size="xs" url={member.avatarUrl} />
          )
        }
        removeLabel={t["com.myoxus.common.remove-item"]({
          item: name ?? t["Unknown User"](),
        })}
      >
        {missing ? (
          loading ? (
            <Skeleton width="3em" />
          ) : (
            t["Unknown User"]()
          )
        ) : (
          member.name
        )}
      </RemovableBadge>
    </BadgeListItem>
  );
}

export interface InlineMemberListProps extends Omit<
  HTMLAttributes<HTMLUListElement>,
  "onChange"
> {
  members: string[];
  focusedIndex?: number;
  onRemove?: (id: string) => void;
}

export function InlineMemberList({
  children,
  focusedIndex,
  members,
  onRemove,
  ...listProps
}: PropsWithChildren<InlineMemberListProps>) {
  return (
    <BadgeList {...listProps} grow>
      {members.map((userId, index) => (
        <MemberItem
          key={userId}
          focused={focusedIndex === index}
          idx={index}
          onRemove={onRemove ? () => onRemove(userId) : undefined}
          userId={userId}
        />
      ))}
      {children}
    </BadgeList>
  );
}

export interface MemberSelectorProps {
  selected: string[];
  selectionMode?: "single" | "multiple";
  /** Render inline inside a Popover without autoFocus or menuitem ARIA roles. */
  embedded?: boolean;
  style?: CSSProperties;
  className?: string;
  onChange: (selected: string[]) => void;
}

export interface MemberSelectorInlineProps extends MemberSelectorProps {
  modalMenu?: boolean;
  menuClassName?: string;
  readonly?: boolean;
  title?: ReactNode;
  placeholder?: ReactNode;
  ref?: Ref<MenuRef>;
  onEditorClose?: () => void;
}

/** Interactive workspace member search and single/multi-select menu panel. */
export function MemberSelector({
  className,
  embedded,
  onChange,
  onSelectionComplete,
  selected,
  selectionMode = "multiple",
  style,
}: MemberSelectorProps & { onSelectionComplete?: () => void }) {
  const t = useI18n();
  const memberSearch = useService(MemberSearchService);
  const results = useLiveData(memberSearch.result$) ?? [];
  const [query, setQuery] = useState("");

  useEffect(() => {
    memberSearch.reset();
    memberSearch.loadMore();
  }, [memberSearch]);

  const runSearch = useMemo(
    () => debounce((term: string) => memberSearch.search(term), 300),
    [memberSearch],
  );
  useEffect(() => () => runSearch.cancel(), [runSearch]);

  const toggle = (member: Member) => {
    if (selected.includes(member.id)) {
      onChange(selected.filter((item) => item !== member.id));
    } else if (selectionMode === "single") {
      onChange([member.id]);
    } else {
      onChange([...selected, member.id]);
    }
    if (selectionMode === "single") {
      onSelectionComplete?.();
    }
    setQuery("");
    runSearch("");
  };

  return (
    <PickerMenuPanel
      className={className}
      doneLabel={t["com.myoxus.member.invite.done"]()}
      embedded={embedded}
      headerRole="member-selector-selected-members"
      optionCount={results.length}
      panelRole="member-selector-panel"
      panelWidth="display"
      placeholder={t[
        "com.myoxus.settings.workspace.organization.members.user-search-placeholder"
      ]()}
      preventEnterDefault
      query={query}
      sectionRole="member-selector-results"
      selectedIds={selected}
      separator="menu"
      style={style}
      onQueryChange={(next) => {
        setQuery(next);
        runSearch(next.trim());
      }}
      onRemoveId={(id) => onChange(selected.filter((item) => item !== id))}
      onSelectIndex={(index) => {
        const member = results[index];
        if (member) toggle(member);
      }}
      renderHeaderChips={(focusedPill, input) => {
        if (embedded) {
          const visibleIds = new Set(results.map((member) => member.id));
          const hiddenSelected = selected.filter((id) => !visibleIds.has(id));
          return (
            <Stack gap="xs" w="100%">
              <Box data-myoxus-ui-role="member-selector-input-slot" w="100%">
                {input}
              </Box>
              {hiddenSelected.length > 0 ? (
                <InlineMemberList
                  focusedIndex={focusedPill}
                  members={hiddenSelected}
                  onRemove={(id) =>
                    onChange(selected.filter((item) => item !== id))
                  }
                />
              ) : null}
            </Stack>
          );
        }
        return (
          <InlineMemberList
            focusedIndex={focusedPill}
            members={selected}
            onRemove={(id) => onChange(selected.filter((item) => item !== id))}
          >
            <BadgeListItem
              data-myoxus-ui-role="member-selector-input-slot"
              grow
            >
              {input}
            </BadgeListItem>
          </InlineMemberList>
        );
      }}
      renderOptions={(focusedOption, onPicked, onHoverOption) =>
        results.length === 0 ? (
          <MyoxusText
            component="div"
            tone="secondary"
            typographySlot="body-small"
          >
            {t[
              "com.myoxus.settings.workspace.organization.members.user-search-empty"
            ]()}
          </MyoxusText>
        ) : embedded ? (
          <Group gap="xs" wrap="wrap">
            {results.map((member, idx) => (
              <MenuOptionButton
                key={member.id}
                active={selected.includes(member.id)}
                data-focused={focusedOption === idx}
                data-member-id={member.id}
                data-member-name={member.name}
                data-option-index={idx}
                data-testid="tag-selector-item"
                onClick={() => {
                  toggle(member);
                  onPicked();
                }}
                onMouseEnter={() => onHoverOption(idx)}
              >
                <Group component="span" gap="xs" wrap="nowrap">
                  <Avatar
                    name={member.name ?? ""}
                    size="xs"
                    url={member.avatarUrl}
                  />
                  <span>{member.name}</span>
                </Group>
              </MenuOptionButton>
            ))}
          </Group>
        ) : (
          results.map((member, idx) => (
            <MenuItem
              key={member.id}
              active={focusedOption === idx}
              block
              checked={selected.includes(member.id)}
              data-focused={focusedOption === idx}
              data-member-id={member.id}
              data-member-name={member.name}
              data-option-index={idx}
              data-testid="tag-selector-item"
              closeMenuOnClick={
                selectionMode === "single" && onSelectionComplete
                  ? false
                  : undefined
              }
              prefix={
                <Avatar
                  name={member.name ?? ""}
                  size="sm"
                  url={member.avatarUrl}
                />
              }
              onClick={() => {
                toggle(member);
                onPicked();
              }}
              onMouseEnter={() => onHoverOption(idx)}
            >
              {member.name}
            </MenuItem>
          ))
        )
      }
    />
  );
}

export function MemberSelectorInline({
  className,
  menuClassName,
  modalMenu,
  onChange,
  onEditorClose,
  placeholder,
  readonly,
  ref,
  selected,
  selectionMode,
  style,
  title,
}: MemberSelectorInlineProps) {
  const isEmpty = selected.length === 0;
  const triggerProps = {
    "aria-disabled": readonly ? true : undefined,
    className,
    "data-empty": isEmpty ? "true" : undefined,
    "data-readonly": readonly ? "true" : undefined,
    style,
  };
  const trigger = isEmpty ? (
    <BadgeList {...triggerProps} grow>
      <BadgeListItem grow>
        <MyoxusText
          component="span"
          tone="secondary"
          typographySlot="body-small"
        >
          {placeholder}
        </MyoxusText>
      </BadgeListItem>
    </BadgeList>
  ) : (
    <InlineMemberList {...triggerProps} members={selected} />
  );

  return (
    <InlinePickerShell
      menuClassName={menuClassName}
      menuPanelWidth="display"
      modalMenu={modalMenu}
      onClose={onEditorClose}
      readonly={readonly}
      ref={ref}
      title={title}
      trigger={trigger}
      panel={(close) => (
        <MemberSelector
          onChange={onChange}
          onSelectionComplete={close}
          selected={selected}
          selectionMode={selectionMode}
        />
      )}
    />
  );
}

export interface WorkspaceMemberPickerProps {
  selectedMembers: readonly Member[];
  onChange: (members: Member[]) => void;
  disabled?: boolean;
  placeholder?: string;
  emptyText?: string;
  excludeIds?: readonly string[];
  filterMember?: (member: Member) => boolean;
  /** Control Combobox portal placement when rendered inside a Modal. */
  withinPortal?: boolean;
  "data-myoxus-ui-role"?: string;
}

/** Reusable Mantine 9 CommandCombobox + PillsInput workspace member picker. */
export function WorkspaceMemberPicker({
  "data-myoxus-ui-role": uiRole,
  disabled,
  emptyText,
  excludeIds,
  filterMember,
  onChange,
  placeholder,
  selectedMembers,
  withinPortal,
}: WorkspaceMemberPickerProps) {
  const t = useI18n();
  const memberSearch = useService(MemberSearchService);
  const searched = useLiveData(memberSearch.result$) ?? [];
  const isLoading = useLiveData(memberSearch.isLoading$);
  const searchError = useLiveData(memberSearch.error$);
  const [query, setQuery] = useState("");
  const runSearch = useMemo(
    () => debounce((term: string) => memberSearch.search(term), 250),
    [memberSearch],
  );
  useEffect(() => () => runSearch.cancel(), [runSearch]);

  const combobox = useCommandCombobox({
    onDropdownClose: () => combobox.resetSelectedOption(),
    onDropdownOpen: () => {
      combobox.updateSelectedOptionIndex("active");
      memberSearch.reset();
      memberSearch.loadMore();
    },
  });

  const excluded = useMemo(() => new Set(excludeIds ?? []), [excludeIds]);
  const selectedIds = useMemo(
    () => new Set(selectedMembers.map((member) => member.id)),
    [selectedMembers],
  );
  const options = searched.filter(
    (member) =>
      !excluded.has(member.id) && (!filterMember || filterMember(member)),
  );
  const modalPortalTarget = useModalPortalTarget();
  const fieldPlaceholder =
    placeholder ??
    t[
      "com.myoxus.settings.workspace.organization.members.user-search-placeholder"
    ]();

  return (
    <CommandCombobox
      disabled={disabled}
      store={combobox}
      withinPortal={withinPortal}
      portalProps={
        withinPortal !== false && modalPortalTarget
          ? { target: modalPortalTarget }
          : undefined
      }
      zIndex={
        withinPortal !== false && modalPortalTarget
          ? "var(--mb-z-index)"
          : undefined
      }
      onOptionSubmit={(id) => {
        const match = options.find((member) => member.id === id);
        if (!match) return;
        onChange(
          selectedIds.has(id)
            ? selectedMembers.filter((m) => m.id !== id)
            : [...selectedMembers, match],
        );
        setQuery("");
        runSearch("");
      }}
    >
      <CommandCombobox.DropdownTarget>
        <PillsInput
          data-myoxus-ui-role={uiRole}
          disabled={disabled}
          rightSectionPointerEvents="auto"
          onClick={() => !disabled && combobox.openDropdown()}
          rightSection={
            query && !disabled ? (
              <CloseButton
                aria-label={t["com.myoxus.database.view.clear-search"]()}
                size="sm"
                onClick={(event) => {
                  event.stopPropagation();
                  setQuery("");
                  runSearch("");
                }}
              />
            ) : undefined
          }
        >
          <Pill.Group>
            {selectedMembers.map((member) => {
              const label = member.name || member.email || t["Unknown User"]();
              return (
                <Pill
                  key={member.id}
                  removeButtonProps={{
                    "aria-label": t["com.myoxus.common.remove-item"]({
                      item: label,
                    }),
                  }}
                  withRemoveButton={!disabled}
                  onRemove={() =>
                    onChange(selectedMembers.filter((m) => m.id !== member.id))
                  }
                >
                  {label}
                </Pill>
              );
            })}
            <CommandCombobox.EventsTarget>
              <PillsInput.Field
                aria-label={fieldPlaceholder}
                disabled={disabled}
                placeholder={
                  selectedMembers.length === 0 ? fieldPlaceholder : undefined
                }
                value={query}
                onBlur={() => combobox.closeDropdown()}
                onFocus={() => combobox.openDropdown()}
                onChange={(event) => {
                  const next = event.currentTarget.value;
                  combobox.openDropdown();
                  combobox.updateSelectedOptionIndex();
                  setQuery(next);
                  runSearch(next.trim());
                }}
                onKeyDown={(event) => {
                  if (
                    event.key === "Backspace" &&
                    !query &&
                    selectedMembers.length > 0
                  ) {
                    event.preventDefault();
                    onChange(selectedMembers.slice(0, -1));
                  }
                }}
              />
            </CommandCombobox.EventsTarget>
          </Pill.Group>
        </PillsInput>
      </CommandCombobox.DropdownTarget>
      <CommandCombobox.Dropdown onMouseDown={(event) => event.preventDefault()}>
        <MenuScrollableSection maxHeight="compact">
          <CommandCombobox.Options>
            {searchError ? (
              <Alert color="myoxusError">
                {t["com.myoxus.common.operation-failed"]()}
              </Alert>
            ) : isLoading && options.length === 0 ? (
              <Group justify="center" py="xs">
                <Loading />
              </Group>
            ) : options.length === 0 ? (
              <CommandCombobox.Empty>
                {emptyText ??
                  t[
                    "com.myoxus.settings.workspace.organization.members.user-search-empty"
                  ]()}
              </CommandCombobox.Empty>
            ) : (
              options.map((member) => (
                <CommandCombobox.Option
                  key={member.id}
                  active={selectedIds.has(member.id)}
                  data-myoxus-ui-role="share-menu-member-search-result"
                  value={member.id}
                >
                  <Group gap="xs" wrap="nowrap">
                    <Avatar
                      name={member.name ?? ""}
                      size="xs"
                      url={member.avatarUrl}
                    />
                    <div>
                      <MyoxusText typographySlot="body-small">
                        {member.name || member.email || t["Unknown User"]()}
                      </MyoxusText>
                      {member.email && (
                        <MyoxusText tone="secondary" typographySlot="caption">
                          {member.email}
                        </MyoxusText>
                      )}
                    </div>
                  </Group>
                </CommandCombobox.Option>
              ))
            )}
          </CommandCombobox.Options>
        </MenuScrollableSection>
      </CommandCombobox.Dropdown>
    </CommandCombobox>
  );
}
