// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

import { extractTableText } from "@virgultum/content/word-doc";

import type { WordDocTableViewProps } from "./index";

/**
 * Pre-wired table block view stub for `WD-06b`.
 * Replaced in `WD-08a-2` with the full interactive WordCraft Table editor.
 */
export function WordDocTableView({ session, block }: WordDocTableViewProps) {
  const rawText = extractTableText(session.ydoc, block.map, "final");
  const rows = rawText
    .split("\n")
    .map((line) => line.split("\t"))
    .filter((cells) => cells.some((cell) => cell.length > 0));

  return (
    <div
      className="word-doc-table-stub"
      contentEditable={false}
      data-word-block-id={block.blockId}
      data-word-block-kind="table"
      data-testid={`word-doc-table-${block.blockId}`}
    >
      {rows.length > 0 ? (
        <table className="word-doc-table-stub-grid">
          <tbody>
            {rows.map((cells, rowIdx) => (
              <tr key={rowIdx}>
                {cells.map((cell, cellIdx) => (
                  <td key={cellIdx} className="word-doc-table-stub-cell">
                    {cell}
                  </td>
                ))}
              </tr>
            ))}
          </tbody>
        </table>
      ) : null}
    </div>
  );
}
