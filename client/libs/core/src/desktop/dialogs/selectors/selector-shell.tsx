// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

import { useI18n } from "@myoxus/i18n";
import * as UI from "@myoxus/ui-facade";
import type { ReactNode } from "react";

export interface SelectorShellProps {
  placeholder?: string;
  count: number;
  empty: boolean;
  emptyTitle: ReactNode;
  emptyDesc?: ReactNode;
  toolbar?: ReactNode;
  subHeader?: ReactNode;
  confirmLabel?: ReactNode;
  listLabel?: string;
  onQuery: (q: string) => void;
  onReset: () => void;
  onCancel?: () => void;
  onConfirm?: () => void;
  children: ReactNode;
}

/** Shared search, scrollable list, and confirm footer shell for selector modals. */
export function SelectorShell(p: SelectorShellProps) {
  const t = useI18n();
  const emit = UI.useDebouncedCallback(p.onQuery, 180);
  return (
    <UI.Stack
      data-testid="doc-selector-layout"
      data-myoxus-ui-role="selector-shell"
      gap="xs"
      h="100%"
      mih={0}
    >
      <UI.Group gap="xs" wrap="nowrap">
        <UI.SearchInput
          block
          data-testid="doc-selector-search-input"
          placeholder={p.placeholder}
          onChange={emit}
        />
        {p.toolbar}
      </UI.Group>
      <UI.Divider space="none" />
      <UI.Stack flex="1 1 0" gap="xs" mih={0}>
        {p.subHeader}
        {p.empty ? (
          <UI.EmptyState title={p.emptyTitle} description={p.emptyDesc} />
        ) : (
          <UI.Scrollable.Viewport fill scrollbars="y">
            <UI.SurfaceList label={p.listLabel}>{p.children}</UI.SurfaceList>
          </UI.Scrollable.Viewport>
        )}
      </UI.Stack>
      <UI.DialogFooter>
        <UI.Group gap="xs" wrap="wrap">
          <UI.MyoxusText component="span" typographySlot="body-small">
            {t["com.myoxus.selectPage.selected"]()}
          </UI.MyoxusText>
          <UI.Badge>{p.count}</UI.Badge>
          <UI.Button variant="plain" onClick={p.onReset}>
            {t["com.myoxus.editCollection.pages.clear"]()}
          </UI.Button>
        </UI.Group>
        <UI.DialogFooterActions>
          <UI.Button
            data-testid="doc-selector-cancel-button"
            onClick={p.onCancel}
          >
            {t["Cancel"]()}
          </UI.Button>
          <UI.Button
            data-testid="doc-selector-confirm-button"
            variant="primary"
            onClick={p.onConfirm}
          >
            {p.confirmLabel ?? t["Confirm"]()}
          </UI.Button>
        </UI.DialogFooterActions>
      </UI.DialogFooter>
    </UI.Stack>
  );
}
