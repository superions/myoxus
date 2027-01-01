// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

import { WordDocStyleInspector } from "@myoxus/core/editor/virgultum/word-doc/style-inspector";
import { ViewContextSurface } from "@myoxus/core/modules/workbench";
import { useI18n } from "@myoxus/i18n";
import { PaletteIcon } from "@myoxus/icons/react";
import { DetailPageContextScrollRoot, Scrollable } from "@myoxus/ui-facade";
import type { ReactNode } from "react";

import { useWordDocSessionContext } from "../word-doc-session-context";

const WORD_DOC_VIEW_FAMILIES = ["document-page"] as const;

export interface WordDocSidecardStubProps {
  readonly docId: string;
  readonly workspaceId: string;
  readonly readonly: boolean;
}

/**
 * Right-Sidebar Styles Inspector surface (`surfaceId="styles"`, `WD-07b`)
 * backed by `WordDocSessionContext` and `WordDocStyleInspector`.
 */
export function WordDocStylesSidecard({
  readonly,
}: WordDocSidecardStubProps): ReactNode {
  const t = useI18n();
  const ctx = useWordDocSessionContext();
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
      label={t["com.myoxus.word-doc.styles.title"]()}
      tooltip={t["com.myoxus.word-doc.styles.title"]()}
      icon={<PaletteIcon />}
      viewFamilies={WORD_DOC_VIEW_FAMILIES}
    >
      <DetailPageContextScrollRoot>
        <Scrollable.Viewport>
          <WordDocStyleInspector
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
