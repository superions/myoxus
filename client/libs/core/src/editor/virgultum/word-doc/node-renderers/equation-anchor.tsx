// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

import type { WordDocInlineObjectViewProps } from "./index";

/**
 * Pre-wired OMML / KaTeX equation anchor stub for `WD-06b`.
 * Replaced in `WD-09c` with KaTeX rendering and linear equation editing.
 */
export function WordDocEquationAnchor({
  objId,
  objectData,
  selected,
  onSelectObject,
}: WordDocInlineObjectViewProps) {
  const linear =
    typeof objectData.linear === "string" && objectData.linear.trim().length > 0
      ? objectData.linear.trim()
      : "f(x)";

  return (
    <span
      className="word-doc-inline-chip"
      contentEditable={false}
      data-word-obj-id={objId}
      data-word-obj-type="equation"
      data-selected={selected ? "true" : undefined}
      onClick={(event) => {
        event.stopPropagation();
        onSelectObject?.(objId);
      }}
    >
      {linear}
    </span>
  );
}
