// SPDX-License-Identifier: AGPL-3.0-or-later
import { expect, test } from "vitest";
import { parseMarkdownTableHtml } from "../../../adapters/markdown/table-html";

test("table admission rejects oversized, excessively nested and unsafe source before sanitizer removal", () => {
  const table = (cell: string) =>
    `<table><tbody><tr><td>${cell}</td></tr></tbody></table>`;
  expect(
    parseMarkdownTableHtml(
      table("<em>".repeat(100) + "Body" + "</em>".repeat(100)),
    ),
  ).not.toBeNull();
  expect(
    parseMarkdownTableHtml(
      table("<em>".repeat(101) + "Body" + "</em>".repeat(101)),
    ),
  ).toBeNull();
  expect(parseMarkdownTableHtml(table("ä".repeat(4 * 1024 * 1024)))).toBeNull();
  for (const cell of [
    '<a href="java&#x73;cript:alert(1)">Body</a>',
    '<a href="https:\\evil.test">Body</a>',
    '<strong onclick="alert(1)">Body</strong>',
  ])
    expect(parseMarkdownTableHtml(table(cell))).toBeNull();

  // Bounded rectangular colspan/rowspan are admitted; invalid/overlapping/overflowing spans fail closed.
  expect(
    parseMarkdownTableHtml(
      '<table><thead><tr><th>A</th><th colspan="2">BC</th></tr></thead><tbody><tr><td rowspan="2">X</td><td>1</td><td>2</td></tr><tr><td>3</td><td>4</td></tr></tbody></table>',
    ),
  ).not.toBeNull();
  for (const bad of [
    '<table><tbody><tr><td colspan="0">A</td></tr></tbody></table>',
    '<table><tbody><tr><td rowspan="99">A</td></tr></tbody></table>',
    '<table><thead><tr><th rowspan="2">Cross</th><th>B</th></tr></thead><tbody><tr><td>C</td></tr></tbody></table>',
    '<table><tbody><tr><td rowspan="2">A</td><td>B</td></tr><tr><td colspan="2">Overlap</td></tr></tbody></table>',
  ])
    expect(parseMarkdownTableHtml(bad)).toBeNull();
});
