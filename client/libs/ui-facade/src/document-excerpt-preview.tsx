// SPDX-License-Identifier: AGPL-3.0-or-later

import "./document-excerpt-preview.css";

import { Box } from "@mantine/core";
import { useI18n } from "@myoxus/i18n";
import { DatabaseTableViewIcon, TableIcon } from "@myoxus/icons/react";
import { memo } from "react";

import { useResolvedDomTheme } from "./themed-img";

export type DocumentExcerptSpan = {
  text: string;
  bold?: boolean;
  italic?: boolean;
  strike?: boolean;
  code?: boolean;
  link?: boolean;
};

export type DocumentExcerptListItem = {
  text: DocumentExcerptSpan[];
  checked?: boolean;
  children?: DocumentExcerptBlock[];
};

export type DocumentExcerptBlock =
  | { kind: "paragraph"; text: DocumentExcerptSpan[] }
  | { kind: "heading"; level: number; text: DocumentExcerptSpan[] }
  | { kind: "quote"; text: DocumentExcerptSpan[] }
  | {
      kind: "callout";
      title?: string;
      text?: DocumentExcerptSpan[];
      appearance: "soft" | "accent" | "outline";
      children?: DocumentExcerptBlock[];
    }
  | { kind: "footnote"; label: string; children?: DocumentExcerptBlock[] }
  | {
      kind: "list";
      listKind: "bulleted" | "numbered" | "todo";
      items: DocumentExcerptListItem[];
    }
  | { kind: "code"; language?: string; lines: string[] }
  | {
      kind: "table";
      rows: DocumentExcerptSpan[][][];
      headerRows?: number;
      appearance?: "grid" | "ruled" | "plain";
      density?: "normal" | "compact";
    }
  | { kind: "divider" }
  | { kind: "toc"; title: string }
  | { kind: "bookmark"; label: string }
  | {
      kind: "image";
      dataUri?: string;
      width?: number;
      height?: number;
      alt?: string;
    }
  | {
      kind: "mermaid";
      title?: string;
      caption?: string;
      dataUri?: string;
      darkDataUri?: string;
      width?: number;
      height?: number;
      simplified?: boolean;
    }
  | { kind: "embed"; embedKind: "calc-table" | "database" }
  | { kind: "placeholder" };

export type DocumentExcerptDocument = {
  title: string;
  blocks: DocumentExcerptBlock[];
  partial: boolean;
  truncated: boolean;
};

export type DocumentExcerptPreviewProps = {
  excerpt: DocumentExcerptDocument;
  mode: "grid" | "masonry" | "fill";
};

function renderSpans(spans: DocumentExcerptSpan[]) {
  return spans.map((span, index) => {
    const style =
      span.bold || span.italic || span.strike
        ? {
            fontWeight: span.bold ? 600 : undefined,
            fontStyle: span.italic ? ("italic" as const) : undefined,
            textDecoration: span.strike ? "line-through" : undefined,
          }
        : undefined;
    if (span.code) {
      return (
        <span
          key={index}
          className="myoxus-doc-excerpt-inline-code"
          style={style}
        >
          {span.text}
        </span>
      );
    }
    if (span.link) {
      return (
        <span
          key={index}
          className="myoxus-doc-excerpt-inline-link"
          style={style}
        >
          {span.text}
        </span>
      );
    }
    if (style) {
      return (
        <span key={index} style={style}>
          {span.text}
        </span>
      );
    }
    return span.text;
  });
}

function renderBlocks(
  blocks: DocumentExcerptBlock[],
  prefix: string,
  colorScheme: "light" | "dark",
  embedLabels: { calcTable: string; database: string },
) {
  return blocks.map((block, index) => {
    const key = `${prefix}-${index}`;
    switch (block.kind) {
      case "paragraph":
        return (
          <p key={key} className="myoxus-doc-excerpt-p">
            {renderSpans(block.text)}
          </p>
        );
      case "heading":
        return (
          <div
            key={key}
            className="myoxus-doc-excerpt-h"
            data-level={Math.min(Math.max(block.level, 1), 3)}
          >
            {renderSpans(block.text)}
          </div>
        );
      case "quote":
        return (
          <div key={key} className="myoxus-doc-excerpt-quote">
            {renderSpans(block.text)}
          </div>
        );
      case "callout":
        return (
          <div
            key={key}
            className="myoxus-doc-excerpt-callout"
            data-appearance={block.appearance}
          >
            {block.title ? (
              <div className="myoxus-doc-excerpt-callout-title">
                {block.title}
              </div>
            ) : null}
            {block.text?.length ? (
              <p className="myoxus-doc-excerpt-p">{renderSpans(block.text)}</p>
            ) : null}
            {block.children?.length
              ? renderBlocks(
                  block.children,
                  `${key}-c`,
                  colorScheme,
                  embedLabels,
                )
              : null}
          </div>
        );
      case "footnote":
        return (
          <div key={key} className="myoxus-doc-excerpt-footnote">
            <span className="myoxus-doc-excerpt-footnote-label">
              {block.label}
            </span>
            {block.children?.length
              ? renderBlocks(
                  block.children,
                  `${key}-f`,
                  colorScheme,
                  embedLabels,
                )
              : null}
          </div>
        );
      case "list":
        return (
          <ul key={key} className="myoxus-doc-excerpt-list">
            {block.items.map((item, itemIndex) => (
              <li
                key={`${key}-i-${itemIndex}`}
                className="myoxus-doc-excerpt-list-item"
              >
                {block.listKind === "todo" ? (
                  <span
                    aria-hidden="true"
                    className="myoxus-doc-excerpt-todo-box"
                    data-checked={item.checked ? "true" : "false"}
                  >
                    {item.checked ? "✓" : null}
                  </span>
                ) : (
                  <span
                    aria-hidden="true"
                    className="myoxus-doc-excerpt-list-marker"
                  >
                    {block.listKind === "numbered" ? `${itemIndex + 1}.` : "•"}
                  </span>
                )}
                <div
                  className="myoxus-doc-excerpt-list-body"
                  data-checked={
                    block.listKind === "todo" && item.checked
                      ? "true"
                      : undefined
                  }
                >
                  {item.text.length ? (
                    <p className="myoxus-doc-excerpt-p">
                      {renderSpans(item.text)}
                    </p>
                  ) : null}
                  {item.children?.length
                    ? renderBlocks(
                        item.children,
                        `${key}-i-${itemIndex}-c`,
                        colorScheme,
                        embedLabels,
                      )
                    : null}
                </div>
              </li>
            ))}
          </ul>
        );
      case "code":
        return (
          <div key={key} className="myoxus-doc-excerpt-code">
            {block.language ? (
              <span className="myoxus-doc-excerpt-code-lang">
                {block.language}
              </span>
            ) : null}
            <pre className="myoxus-doc-excerpt-code-pre">
              {block.lines.join("\n")}
            </pre>
          </div>
        );
      case "table": {
        const headerCount = Math.min(block.headerRows ?? 0, block.rows.length);
        const appearance = block.appearance ?? "grid";
        const density = block.density ?? "normal";
        return (
          <table
            key={key}
            className="myoxus-doc-excerpt-table"
            data-appearance={appearance}
            data-density={density}
          >
            {headerCount > 0 ? (
              <thead>
                {block.rows.slice(0, headerCount).map((row, rowIndex) => (
                  <tr key={`${key}-hr-${rowIndex}`}>
                    {row.map((cell, cellIndex) => (
                      <th key={`${key}-hc-${rowIndex}-${cellIndex}`}>
                        {renderSpans(cell)}
                      </th>
                    ))}
                  </tr>
                ))}
              </thead>
            ) : null}
            <tbody>
              {block.rows.slice(headerCount).map((row, rowIndex) => (
                <tr key={`${key}-br-${rowIndex}`}>
                  {row.map((cell, cellIndex) => (
                    <td key={`${key}-bc-${rowIndex}-${cellIndex}`}>
                      {renderSpans(cell)}
                    </td>
                  ))}
                </tr>
              ))}
            </tbody>
          </table>
        );
      }
      case "divider":
        return <div key={key} className="myoxus-doc-excerpt-divider" />;
      case "toc":
        return (
          <div key={key} className="myoxus-doc-excerpt-chip">
            {block.title}
          </div>
        );
      case "bookmark":
        return (
          <div key={key} className="myoxus-doc-excerpt-chip">
            {block.label}
          </div>
        );
      case "image":
        if (!block.dataUri) {
          return (
            <div key={key} className="myoxus-doc-excerpt-placeholder">
              …
            </div>
          );
        }
        return (
          <div key={key} className="myoxus-doc-excerpt-visual">
            <img
              alt={block.alt ?? ""}
              className="myoxus-doc-excerpt-img"
              decoding="async"
              height={block.height}
              src={block.dataUri}
              width={block.width}
            />
          </div>
        );
      case "mermaid": {
        const mermaidSrc =
          colorScheme === "dark" && block.darkDataUri
            ? block.darkDataUri
            : block.dataUri;
        return (
          <div key={key} className="myoxus-doc-excerpt-visual">
            {block.title ? (
              <div className="myoxus-doc-excerpt-h" data-level={3}>
                {block.title}
              </div>
            ) : null}
            {mermaidSrc ? (
              <div className="myoxus-doc-excerpt-mermaid-frame">
                <img
                  alt={block.title || block.caption || ""}
                  className="myoxus-doc-excerpt-img"
                  decoding="async"
                  height={block.height}
                  src={mermaidSrc}
                  width={block.width}
                />
                {block.simplified ? (
                  <span
                    aria-hidden="true"
                    className="myoxus-doc-excerpt-mermaid-badge"
                  >
                    ≈
                  </span>
                ) : null}
              </div>
            ) : (
              <div className="myoxus-doc-excerpt-placeholder">…</div>
            )}
            {block.caption ? (
              <div className="myoxus-doc-excerpt-caption">{block.caption}</div>
            ) : null}
          </div>
        );
      }
      case "embed": {
        const isCalc = block.embedKind === "calc-table";
        return (
          <div key={key} className="myoxus-doc-excerpt-embed">
            {isCalc ? <TableIcon /> : <DatabaseTableViewIcon />}
            <span>{isCalc ? embedLabels.calcTable : embedLabels.database}</span>
          </div>
        );
      }
      case "placeholder":
        return (
          <div key={key} className="myoxus-doc-excerpt-placeholder">
            …
          </div>
        );
      default:
        return null;
    }
  });
}

/**
 * Product-neutral read-only card excerpt surface for structured document
 * previews. Consumes server-owned theme CSS variables and web fonts directly
 * without loading an editor runtime or rasterizing server-side text SVGs.
 */
export const DocumentExcerptPreview = memo(function DocumentExcerptPreview({
  excerpt,
  mode,
}: DocumentExcerptPreviewProps) {
  const colorScheme = useResolvedDomTheme();
  const t = useI18n();
  const embedLabels = {
    calcTable: t["com.myoxus.calc-table.title"](),
    database: t["com.myoxus.common.kind.database"](),
  };
  const likelyClipped =
    mode === "masonry" && (excerpt.truncated || excerpt.blocks.length >= 6);
  return (
    <Box className="myoxus-doc-excerpt-host" data-mode={mode}>
      <Box
        className="myoxus-doc-excerpt"
        data-clipped={likelyClipped ? "true" : undefined}
        data-mode={mode}
        data-myoxus-ui-role="document-excerpt-preview"
      >
        {renderBlocks(excerpt.blocks, "b", colorScheme, embedLabels)}
      </Box>
    </Box>
  );
});
