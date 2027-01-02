// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

import { TextDocStyleInspector } from "@myoxus/core/editor/virgultum/text-doc/style-inspector";
import { ViewContextSurface } from "@myoxus/core/modules/workbench";
import { useI18n } from "@myoxus/i18n";
import { PaletteIcon } from "@myoxus/icons/react";
import { DetailPageContextScrollRoot, Scrollable } from "@myoxus/ui-facade";
import type { ReactNode } from "react";

import { useTextDocSessionContext } from "../text-doc-session-context";

const TEXT_DOC_VIEW_FAMILIES = ["document-page"] as const;

export interface TextDocSidecardStubProps {
  readonly docId: string;
  readonly workspaceId: string;
  readonly readonly: boolean;
}

/**
 * Right-Sidebar Styles Inspector surface (`surfaceId="styles"`, `WD-07b`)
 * backed by `TextDocSessionContext` and `TextDocStyleInspector`.
 */
export function TextDocStylesSidecard({
  readonly,
}: TextDocSidecardStubProps): ReactNode {
  const t = useI18n();
  const ctx = useTextDocSessionContext();
  const session = ctx?.session ?? null;
  const isPrintMode = ctx?.viewMode === "print";
  const effectiveReadonly =
    readonly ||
    Boolean(ctx?.readonly) ||
    isPrintMode ||
    ctx?.markupMode === "original";

  return (
    <ViewContextSurface
      surfaceId="styles"
      order={25}
      label={t["com.myoxus.text-doc.styles.title"]()}
      tooltip={t["com.myoxus.text-doc.styles.title"]()}
      icon={<PaletteIcon />}
      viewFamilies={TEXT_DOC_VIEW_FAMILIES}
    >
      <DetailPageContextScrollRoot>
        <Scrollable.Viewport>
          <TextDocStyleInspector
            session={session}
            readonly={effectiveReadonly}
            isPrintMode={isPrintMode}
          />
        </Scrollable.Viewport>
        <Scrollable.Scrollbar />
      </DetailPageContextScrollRoot>
    </ViewContextSurface>
  );
}
