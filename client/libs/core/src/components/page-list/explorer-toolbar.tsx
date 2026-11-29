// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

import { useI18n } from "@myoxus/i18n";
import {
  ArchiveRestoreIcon,
  CloseIcon,
  DeleteIcon,
  DeletePermanentlyIcon,
  FavoritedIcon,
  FavoriteIcon,
} from "@myoxus/icons/react";
import * as UI from "@myoxus/ui-facade";
import { forwardRef, type MouseEvent, type ReactNode } from "react";

type ActionCallback = () => void;

type ToolbarInput = {
  actions?: ReactNode;
  content: ReactNode;
  onClose: ActionCallback;
  onDelete?: ActionCallback;
  onRestore?: ActionCallback;
  open: boolean;
};

/** Bottom-overlay multi-selection toolbar for Explorer and Trash lists. */
export function ListFloatingToolbar(input: ToolbarInput) {
  const t = useI18n();
  if (!input.open) return null;
  const inTrash = Boolean(input.onRestore);
  const buttons: Array<
    [string, ReactNode, () => void, string, boolean?, string?]
  > = [
    [
      "dismiss",
      <CloseIcon key="c" />,
      input.onClose,
      t["admin.common.close"](),
    ],
    ...(input.onRestore
      ? ([
          [
            "restore",
            <ArchiveRestoreIcon key="r" />,
            input.onRestore,
            t["com.myoxus.all-docs.quick-action.restore"](),
            false,
            "list-toolbar-restore",
          ],
        ] as Array<[string, ReactNode, () => void, string, boolean?, string?]>)
      : []),
    ...(input.onDelete
      ? ([
          [
            "remove",
            inTrash ? (
              <DeletePermanentlyIcon key="dp" />
            ) : (
              <DeleteIcon key="d" />
            ),
            input.onDelete,
            inTrash
              ? t["com.myoxus.all-docs.quick-action.delete-permanently"]()
              : t["admin.common.delete"](),
            true,
            "list-toolbar-delete",
          ],
        ] as Array<[string, ReactNode, () => void, string, boolean?, string?]>)
      : []),
  ];
  return (
    <UI.ToolbarSurface
      data-myoxus-ui-role="page-list-selection-toolbar"
      data-testid="floating-toolbar"
      placement="bottom-overlay"
      role="toolbar"
    >
      {[input.content, input.actions].filter(Boolean).map((node, idx) => (
        <UI.MyoxusText
          key={idx}
          component="span"
          tone="secondary"
          typographySlot="body-small"
        >
          {node}
        </UI.MyoxusText>
      ))}
      {buttons.map(([k, glyph, handler, tip, danger, testId]) => (
        <UI.IconButton
          key={k}
          data-testid={testId}
          icon={glyph}
          onClick={handler}
          tooltip={tip}
          type="button"
          variant={danger ? "danger" : "plain"}
        />
      ))}
    </UI.ToolbarSurface>
  );
}

type FavoriteProps = Omit<
  UI.IconButtonProps,
  "children" | "iconClassName" | "iconStyle" | "size"
> & { active: boolean };

/** Header and row toggle button for marking a document as favourite. */
export const FavoriteTag = forwardRef<HTMLButtonElement, FavoriteProps>(
  function FavoriteTag({ active, onClick, ...btnProps }, ref) {
    const t = useI18n();
    const handleToggle = (ev: MouseEvent<HTMLButtonElement>) => {
      ev.preventDefault();
      ev.stopPropagation();
      onClick?.(ev);
    };
    return (
      <UI.IconButton
        {...btnProps}
        data-myoxus-ui-role="favorite-tag-button"
        onClick={handleToggle}
        ref={ref}
        tooltip={t[active ? "Favorited" : "Favorite"]()}
        tooltipOptions={{ side: "top" }}
      >
        {active ? (
          <FavoritedIcon
            data-active="true"
            data-myoxus-ui-role="favorite-tag-icon"
            data-testid="favorited-icon"
          />
        ) : (
          <FavoriteIcon data-myoxus-ui-role="favorite-tag-icon" />
        )}
      </UI.IconButton>
    );
  },
);
