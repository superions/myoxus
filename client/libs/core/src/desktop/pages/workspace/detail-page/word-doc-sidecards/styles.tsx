// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

import type { ReactNode } from "react";

export interface WordDocSidecardStubProps {
  readonly docId: string;
  readonly workspaceId: string;
  readonly readonly: boolean;
}

/**
 * Pre-wired no-op slot replaced in `WD-07b` with the Styles & Formatting sidecard.
 */
export function WordDocStylesSidecard(
  _props: WordDocSidecardStubProps,
): ReactNode {
  return null;
}
