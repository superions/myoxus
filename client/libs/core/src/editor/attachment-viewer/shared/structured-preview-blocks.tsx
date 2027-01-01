// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

import { ExternalLinkIcon } from "@myoxus/icons/react";
import {
  Blockquote,
  Box,
  Checkbox,
  Code,
  Divider,
  Group,
  Image,
  List,
  MyoxusText,
  Notice,
  Paper,
  Stack,
  Table,
  TableBody,
  TableCell,
  TableHead,
  TableHeader,
  TableRow,
  TableScrollContainer,
  Text,
  Title,
} from "@myoxus/ui-facade";
import { type CSSProperties, Fragment, type ReactNode } from "react";

/**
 * Shared inline text run contract returned by server-side structured preview
 * endpoints (`/docs/office-preview`, `/docs/email-preview`).
 */
export interface StructuredPreviewInline {
  readonly text: string;
  readonly bold?: boolean;
  readonly italic?: boolean;
  readonly strike?: boolean;
  readonly code?: boolean;
  readonly link?: string;
  readonly footnoteLabel?: string;
}

/**
 * Shared list item node for structured Office and E-Mail previews.
 */
export interface StructuredPreviewListItem {
  readonly text: readonly StructuredPreviewInline[];
  readonly checked?: boolean;
  readonly children?: readonly StructuredPreviewBlock[];
}

/**
 * Shared footnote entry rendered below structured document previews.
 */
export interface StructuredPreviewFootnote {
  readonly label: string;
  readonly blocks: readonly StructuredPreviewBlock[];
}

/**
 * Server-sanitized structured preview block union shared across Office and
 * E-Mail attachment previews. Raw HTML is never rendered directly.
 */
export type StructuredPreviewBlock =
  | {
      readonly kind: "heading";
      readonly level: number;
      readonly text: readonly StructuredPreviewInline[];
    }
  | {
      readonly kind: "paragraph";
      readonly text: readonly StructuredPreviewInline[];
    }
  | {
      readonly kind: "list";
      readonly listKind: "bulleted" | "numbered" | "todo" | string;
      readonly items: readonly StructuredPreviewListItem[];
    }
  | {
      readonly kind: "quote";
      readonly text: readonly StructuredPreviewInline[];
    }
  | {
      readonly kind: "callout";
      readonly title?: string;
      readonly text: readonly StructuredPreviewInline[];
      readonly children?: readonly StructuredPreviewBlock[];
    }
  | {
      readonly kind: "code";
      readonly language?: string;
      readonly text: string;
    }
  | {
      readonly kind: "table";
      readonly rows: readonly (readonly (readonly StructuredPreviewInline[])[])[];
      readonly headerRows: number;
    }
  | {
      readonly kind: "image";
      readonly dataUri: string;
      readonly mime: string;
      readonly alt: string;
    }
  | {
      readonly kind: "divider";
    }
  | {
      readonly kind: "bookmark";
      readonly url: string;
      readonly title: string;
    };

export type OfficePreviewInline = StructuredPreviewInline;
export type OfficePreviewListItem = StructuredPreviewListItem;
export type OfficePreviewFootnote = StructuredPreviewFootnote;
export type OfficePreviewBlock = StructuredPreviewBlock;

// The attachment host sets `user-select: none`; preview prose must stay selectable.
export const SELECTABLE_TEXT_STYLE: CSSProperties = { userSelect: "text" };

const SAFE_PREVIEW_IMAGE_URI =
  /^data:image\/(?:svg\+xml|png|jpeg|webp|gif);base64,[A-Za-z0-9+/=\s]+$/;

const MAX_PREVIEW_RENDER_DEPTH = 16;

/**
 * Defense-in-depth URL allowlist matching the server preview contract: only
 * `http:`, `https:`, and `mailto:` destinations may become clickable links, and
 * credential-bearing `http(s)://user:pass@host` phishing URLs are rejected.
 */
export function safePreviewHref(value: string): string | undefined {
  try {
    const url = new URL(value);
    if (url.protocol === "mailto:") {
      return url.href;
    }
    if (url.protocol === "https:" || url.protocol === "http:") {
      if (url.username || url.password) {
        return undefined;
      }
      return url.href;
    }
    return undefined;
  } catch {
    return undefined;
  }
}

/**
 * Validates that an inline preview image URI is a strictly base64-encoded
 * sanitized SVG or safe raster data URI before passing it to `<img>`.
 */
export function safePreviewImageUri(value: string): string | undefined {
  const trimmed = value.trim();
  return SAFE_PREVIEW_IMAGE_URI.test(trimmed) ? trimmed : undefined;
}

function clampHeadingOrder(level: number): 1 | 2 | 3 | 4 | 5 | 6 {
  if (level <= 1) return 1;
  if (level === 2) return 2;
  if (level === 3) return 3;
  if (level === 4) return 4;
  if (level === 5) return 5;
  return 6;
}

/**
 * Renders an array of sanitized inline runs using `@myoxus/ui-facade` text
 * primitives and defense-in-depth link validation.
 */
export function renderStructuredPreviewInlines(
  runs: readonly StructuredPreviewInline[],
): ReactNode {
  return runs.map((run, index) => {
    let content: ReactNode = run.text;
    if (run.code) {
      content = <Code>{content}</Code>;
    }
    if (run.bold) {
      content = (
        <Text component="strong" span fw={600} inherit>
          {content}
        </Text>
      );
    }
    if (run.italic) {
      content = (
        <Text component="em" span fs="italic" inherit>
          {content}
        </Text>
      );
    }
    if (run.strike) {
      content = (
        <Text component="del" span td="line-through" inherit>
          {content}
        </Text>
      );
    }
    if (run.link) {
      const href = safePreviewHref(run.link);
      if (href) {
        content = (
          <a href={href} target="_blank" rel="noopener noreferrer">
            {content}
          </a>
        );
      }
    }
    if (run.footnoteLabel) {
      content = (
        <>
          {content}
          <sup>[{run.footnoteLabel}]</sup>
        </>
      );
    }
    return <Fragment key={index}>{content}</Fragment>;
  });
}

/**
 * Renders server-sanitized structured preview blocks through `@myoxus/ui-facade`
 * primitives with bounded recursion depth and zero hardcoded pixel dimensions.
 */
export function renderStructuredPreviewBlocks(
  blocks: readonly StructuredPreviewBlock[],
  keyPrefix: string,
  depth = 0,
): ReactNode {
  if (depth >= MAX_PREVIEW_RENDER_DEPTH) return null;
  return blocks.map((block, index) => {
    const key = `${keyPrefix}-${index}`;
    switch (block.kind) {
      case "heading":
        return (
          <Title key={key} order={clampHeadingOrder(block.level)}>
            {renderStructuredPreviewInlines(block.text)}
          </Title>
        );
      case "paragraph":
        return (
          <MyoxusText key={key} component="p">
            {renderStructuredPreviewInlines(block.text)}
          </MyoxusText>
        );
      case "list":
        if (block.listKind === "todo") {
          return (
            <Stack key={key}>
              {block.items.map((item, itemIdx) => (
                <Stack key={`${key}-item-${itemIdx}`}>
                  <Checkbox
                    checked={Boolean(item.checked)}
                    disabled
                    label={renderStructuredPreviewInlines(item.text)}
                  />
                  {item.children && item.children.length > 0 ? (
                    <Box pl="md">
                      {renderStructuredPreviewBlocks(
                        item.children,
                        `${key}-item-${itemIdx}`,
                        depth + 1,
                      )}
                    </Box>
                  ) : null}
                </Stack>
              ))}
            </Stack>
          );
        }
        if (block.listKind === "numbered") {
          return (
            <List key={key} type="ordered" withPadding listStyleType="decimal">
              {block.items.map((item, itemIdx) => (
                <List.Item key={`${key}-item-${itemIdx}`}>
                  {renderStructuredPreviewInlines(item.text)}
                  {item.children && item.children.length > 0
                    ? renderStructuredPreviewBlocks(
                        item.children,
                        `${key}-item-${itemIdx}`,
                        depth + 1,
                      )
                    : null}
                </List.Item>
              ))}
            </List>
          );
        }
        return (
          <List
            key={key}
            type="unordered"
            withPadding
            listStyleType={depth === 0 ? "disc" : "circle"}
          >
            {block.items.map((item, itemIdx) => (
              <List.Item key={`${key}-item-${itemIdx}`}>
                {renderStructuredPreviewInlines(item.text)}
                {item.children && item.children.length > 0
                  ? renderStructuredPreviewBlocks(
                      item.children,
                      `${key}-item-${itemIdx}`,
                      depth + 1,
                    )
                  : null}
              </List.Item>
            ))}
          </List>
        );
      case "quote":
        return (
          <Blockquote key={key}>
            {renderStructuredPreviewInlines(block.text)}
          </Blockquote>
        );
      case "callout":
        return (
          <Notice key={key} title={block.title || undefined}>
            <Stack>
              {block.text.length > 0 ? (
                <MyoxusText component="p">
                  {renderStructuredPreviewInlines(block.text)}
                </MyoxusText>
              ) : null}
              {block.children && block.children.length > 0
                ? renderStructuredPreviewBlocks(
                    block.children,
                    `${key}-callout`,
                    depth + 1,
                  )
                : null}
            </Stack>
          </Notice>
        );
      case "code":
        return (
          <Code key={key} block>
            {block.text}
          </Code>
        );
      case "table": {
        const headerCount = Math.min(block.headerRows, block.rows.length);
        const headerRows = block.rows.slice(0, headerCount);
        const bodyRows = block.rows.slice(headerCount);
        return (
          <TableScrollContainer key={key}>
            <Table withTableBorder withColumnBorders>
              {headerRows.length > 0 ? (
                <TableHeader>
                  {headerRows.map((row, rowIdx) => (
                    <TableRow key={`${key}-hr-${rowIdx}`}>
                      {row.map((cell, cellIdx) => (
                        <TableHead key={`${key}-hc-${rowIdx}-${cellIdx}`}>
                          {renderStructuredPreviewInlines(cell)}
                        </TableHead>
                      ))}
                    </TableRow>
                  ))}
                </TableHeader>
              ) : null}
              {bodyRows.length > 0 ? (
                <TableBody>
                  {bodyRows.map((row, rowIdx) => (
                    <TableRow key={`${key}-br-${rowIdx}`}>
                      {row.map((cell, cellIdx) => (
                        <TableCell key={`${key}-bc-${rowIdx}-${cellIdx}`}>
                          {renderStructuredPreviewInlines(cell)}
                        </TableCell>
                      ))}
                    </TableRow>
                  ))}
                </TableBody>
              ) : null}
            </Table>
          </TableScrollContainer>
        );
      }
      case "image": {
        const safeUri = safePreviewImageUri(block.dataUri);
        if (!safeUri) {
          return block.alt ? (
            <MyoxusText key={key} tone="secondary">
              {block.alt}
            </MyoxusText>
          ) : null;
        }
        return (
          <Box key={key}>
            <Image
              src={safeUri}
              alt={block.alt || ""}
              fit="contain"
              w="auto"
              maw="100%"
            />
          </Box>
        );
      }
      case "divider":
        return <Divider key={key} />;
      case "bookmark": {
        const href = safePreviewHref(block.url);
        return (
          <Paper key={key} withBorder p="xs">
            <Group wrap="nowrap">
              <ExternalLinkIcon />
              {href ? (
                <MyoxusText
                  component="a"
                  href={href}
                  target="_blank"
                  rel="noopener noreferrer"
                  tone="link"
                >
                  {block.title || href}
                </MyoxusText>
              ) : (
                <MyoxusText tone="secondary">{block.title}</MyoxusText>
              )}
            </Group>
          </Paper>
        );
      }
      default:
        return null;
    }
  });
}
