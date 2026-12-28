// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

import { DoneIcon } from "@myoxus/icons/react";
import {
  Divider,
  Group,
  Menu,
  type MenuContentOptions,
  MenuItem,
  MenuPanel,
  type MenuRef,
  MenuScrollableSection,
  MenuSection,
  MenuSectionLabel,
  MenuSeparator,
  RowInput,
  Stack,
} from "@myoxus/ui-facade";
import {
  type CSSProperties,
  type KeyboardEvent,
  type ReactElement,
  type ReactNode,
  type Ref,
  useCallback,
  useEffect,
  useImperativeHandle,
  useRef,
  useState,
} from "react";

import { ConfigModal } from "../mobile";

export interface PickerPanelProps {
  panelRole: string;
  headerRole: string;
  sectionRole: string;
  panelWidth?: MenuContentOptions["panelWidth"];
  /** Render inline inside a Popover without autoFocus, MenuPanel chrome, or menu-only Done item. */
  embedded?: boolean;
  doneLabel: string;
  doneText?: ReactNode;
  sectionLabel?: ReactNode;
  separator?: "divider" | "menu";
  placeholder: string;
  selectedIds: readonly string[];
  optionCount: number;
  query: string;
  onQueryChange: (next: string) => void;
  onRemoveId: (id: string) => void;
  onSelectIndex: (index: number) => void;
  preventEnterDefault?: boolean;
  renderHeaderChips: (focusedPillIndex: number, input: ReactNode) => ReactNode;
  renderOptions: (
    focusedOptionIndex: number,
    onPicked: () => void,
    onHoverOption: (index: number) => void,
  ) => ReactNode;
  footer?: ReactNode;
  className?: string;
  style?: CSSProperties;
}

/**
 * Shared MenuPanel + keyboard/focus state machine for tag and member pickers.
 * Owns option arrow navigation, hover focus sync, scrollIntoView, empty-query
 * pill deletion, and input refocus.
 */
export function PickerMenuPanel(props: PickerPanelProps) {
  const [optionIdx, setOptionIdx] = useState(-1);
  const [pillIdx, setPillIdx] = useState(-1);
  const inputRef = useRef<HTMLInputElement>(null);
  const scrollContainerRef = useRef<HTMLDivElement>(null);
  const { optionCount, selectedIds, query, onRemoveId, onSelectIndex } = props;

  const focusedOption =
    optionCount > 0 && optionIdx >= 0
      ? Math.min(optionIdx, optionCount - 1)
      : -1;
  const focusedPill =
    selectedIds.length > 0 && pillIdx >= 0
      ? Math.min(pillIdx, selectedIds.length - 1)
      : -1;

  useEffect(() => {
    if (focusedOption < 0) return;
    const container = scrollContainerRef.current;
    if (!container) return;
    const activeNode = container.querySelector<HTMLElement>(
      `[data-option-index="${focusedOption}"], [data-tag-option-index="${focusedOption}"]`,
    );
    activeNode?.scrollIntoView?.({ block: "nearest" });
  }, [focusedOption]);

  const handleHoverOption = useCallback((index: number) => {
    setOptionIdx(index);
    setPillIdx(-1);
  }, []);

  const resetAfterPick = useCallback(() => {
    setOptionIdx(-1);
    setPillIdx(-1);
    inputRef.current?.focus();
  }, []);

  const handleKeyDown = (event: KeyboardEvent<HTMLInputElement>) => {
    const { key } = event;
    if (key === "Enter") {
      if (props.preventEnterDefault) event.preventDefault();
      return;
    }
    if (key === "ArrowDown" || key === "ArrowUp") {
      event.preventDefault();
      if (optionCount <= 0) return;
      const next = focusedOption + (key === "ArrowDown" ? 1 : -1);
      setOptionIdx(Math.max(0, Math.min(optionCount - 1, next)));
      setPillIdx(-1);
      return;
    }
    if (query.length > 0 || selectedIds.length === 0) return;
    if (key === "ArrowLeft" || key === "ArrowRight") {
      event.preventDefault();
      const start = focusedPill >= 0 ? focusedPill : selectedIds.length;
      const next = Math.max(
        0,
        Math.min(selectedIds.length, start + (key === "ArrowLeft" ? -1 : 1)),
      );
      setPillIdx(next === selectedIds.length ? -1 : next);
      setOptionIdx(-1);
    } else if (key === "Backspace") {
      event.preventDefault();
      const idx =
        focusedPill >= 0 && focusedPill < selectedIds.length
          ? focusedPill
          : selectedIds.length - 1;
      const target = selectedIds[idx];
      if (target) {
        onRemoveId(target);
        setPillIdx(-1);
      }
    }
  };

  const input = (
    <RowInput
      ref={inputRef}
      autoFocus={!props.embedded}
      block
      noBorder
      placeholder={props.placeholder}
      value={query}
      onChange={(next) => {
        if (next.length > 0) setPillIdx(-1);
        props.onQueryChange(next);
      }}
      onEnter={() => {
        if (focusedOption >= 0 && focusedOption < optionCount) {
          onSelectIndex(focusedOption);
          resetAfterPick();
        }
      }}
      onKeyDown={handleKeyDown}
    />
  );

  const isMobile = BUILD_CONFIG.isMobileEdition;
  if (props.embedded) {
    return (
      <Stack
        gap="xs"
        className={props.className}
        data-myoxus-ui-role={props.panelRole}
        data-testid="tags-editor-popup"
        style={props.style}
      >
        <Group
          align="center"
          data-myoxus-ui-role={props.headerRole}
          gap="xs"
          wrap="nowrap"
        >
          {props.renderHeaderChips(focusedPill, input)}
        </Group>
        <Divider size="thinner" />
        <Stack gap="xs" data-myoxus-ui-role={props.sectionRole}>
          {props.sectionLabel ? (
            <MenuSectionLabel>{props.sectionLabel}</MenuSectionLabel>
          ) : null}
          <MenuScrollableSection ref={scrollContainerRef} maxHeight="compact">
            {props.renderOptions(
              focusedOption,
              resetAfterPick,
              handleHoverOption,
            )}
          </MenuScrollableSection>
          {props.footer}
        </Stack>
      </Stack>
    );
  }
  return (
    <MenuPanel
      className={props.className}
      data-myoxus-ui-role={props.panelRole}
      data-testid="tags-editor-popup"
      panelWidth={props.panelWidth}
      style={props.style}
    >
      <Group
        align="center"
        component="header"
        data-myoxus-ui-role={props.headerRole}
        gap="xs"
        wrap="nowrap"
      >
        {props.renderHeaderChips(focusedPill, input)}
        {!isMobile && (
          <MenuItem aria-label={props.doneLabel} prefixIcon={<DoneIcon />}>
            {props.doneText}
          </MenuItem>
        )}
      </Group>
      {!isMobile &&
        (props.separator === "menu" ? (
          <MenuSeparator />
        ) : (
          <Divider size="thinner" />
        ))}
      <MenuSection data-myoxus-ui-role={props.sectionRole}>
        {props.sectionLabel && (
          <MenuSectionLabel>{props.sectionLabel}</MenuSectionLabel>
        )}
        <MenuScrollableSection
          ref={scrollContainerRef}
          maxHeight={isMobile ? "default" : "compact"}
        >
          {props.renderOptions(
            focusedOption,
            resetAfterPick,
            handleHoverOption,
          )}
        </MenuScrollableSection>
        {props.footer}
      </MenuSection>
    </MenuPanel>
  );
}

/** Unified desktop Menu / mobile ConfigModal host shared by inline pickers. */
export function InlinePickerShell(props: {
  trigger: ReactElement;
  panel: (close: () => void) => ReactNode;
  readonly?: boolean;
  title?: ReactNode;
  modalMenu?: boolean;
  menuClassName?: string;
  menuPanelWidth?: MenuContentOptions["panelWidth"];
  onClose?: () => void;
  ref?: Ref<MenuRef>;
}) {
  const menuRef = useRef<MenuRef | null>(null);
  const [mobileOpen, setMobileOpen] = useState(false);

  useImperativeHandle(props.ref, () => ({
    changeOpen: (open: boolean) =>
      BUILD_CONFIG.isMobileEdition
        ? setMobileOpen(open)
        : menuRef.current?.changeOpen(open),
  }));

  if (BUILD_CONFIG.isMobileEdition) {
    return (
      <>
        <span onClick={() => !props.readonly && setMobileOpen(true)}>
          {props.trigger}
        </span>
        <ConfigModal
          open={mobileOpen}
          title={props.title}
          onOpenChange={(next) => {
            setMobileOpen(next);
            if (!next) props.onClose?.();
          }}
        >
          {props.panel(() => setMobileOpen(false))}
        </ConfigModal>
      </>
    );
  }

  return (
    <Menu
      ref={menuRef}
      contentOptions={{
        align: "start",
        className: props.menuClassName,
        onClick: (event) => event.stopPropagation(),
        panelWidth: props.menuPanelWidth ?? "large",
        side: "bottom",
      }}
      items={props.panel(() => menuRef.current?.changeOpen(false))}
      rootOptions={{
        modal: props.modalMenu,
        onClose: props.onClose,
        open: props.readonly ? false : undefined,
      }}
    >
      {props.trigger}
    </Menu>
  );
}
