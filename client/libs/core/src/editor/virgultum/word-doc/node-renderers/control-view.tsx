// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

import type { WordDocInlineObjectViewProps } from "./index";

/**
 * Pre-wired content control (SDT) marker stub for `WD-06b`.
 * Replaced in `WD-09c` with interactive checkbox, dropdown, date, and rich controls.
 */
export function WordDocControlView({
  objId,
  objectData,
}: WordDocInlineObjectViewProps) {
  return (
    <span
      className="word-doc-inline-marker"
      contentEditable={false}
      data-word-obj-id={objId}
      data-word-obj-type={objectData.type}
    />
  );
}
