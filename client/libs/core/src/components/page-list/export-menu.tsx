// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

import { useI18n } from "@myoxus/i18n";
import {
  ExportIcon,
  ExportToHtmlIcon,
  ExportToMarkdownIcon,
  ExportToPngIcon,
  FileIconDocxIcon,
  InformationIcon,
  PageIcon,
  PrinterIcon,
  WorkflowIcon,
} from "@myoxus/icons/react";
import { track } from "@myoxus/track";
import * as UI from "@myoxus/ui-facade";
import type { ComponentType, ReactNode } from "react";

export type ExportFormatType =
  | "pdf"
  | "docx"
  | "html"
  | "png"
  | "markdown"
  | "snapshot"
  | "pdf-export"
  | "mermaid-source"
  | "mermaid-markdown"
  | "mermaid-svg"
  | "mermaid-png";

export type ExportMenuItemProps<T> = {
  className?: string;
  disabled?: boolean;
  icon: ReactNode;
  label: string;
  onSelect: () => void;
  suffix?: ReactNode;
  type: T;
  unavailableReason?: string;
};

export type ExportProps = {
  className?: string;
  docxUnavailableReason?: string;
  exportHandler: (format: ExportFormatType) => void;
  isMermaidDiagram?: boolean;
  pageMode?: "edgeless" | "page";
};

type FormatTuple = [ExportFormatType, ComponentType, string, string?];

function collectFormats(
  t: ReturnType<typeof useI18n>,
  edgeless: boolean,
  mermaid: boolean,
  docxHint?: string,
): FormatTuple[] {
  const rows: FormatTuple[] = [
    ["html", ExportToHtmlIcon, t["Export to HTML"]()],
  ];
  if (!edgeless) rows.push(["png", ExportToPngIcon, t["Export to PNG"]()]);
  rows.push(["markdown", ExportToMarkdownIcon, t["Export to Markdown"]()]);
  if (mermaid) {
    rows.push(
      ["mermaid-source", WorkflowIcon, "Mermaid (.mmd)"],
      ["mermaid-markdown", ExportToMarkdownIcon, "Mermaid Markdown"],
      ["mermaid-svg", WorkflowIcon, "Mermaid SVG"],
      ["mermaid-png", ExportToPngIcon, "Mermaid PNG"],
    );
  }
  rows.push(
    ["pdf-export", PrinterIcon, t["com.myoxus.export.pdf.menu-label"]()],
    [
      "docx",
      FileIconDocxIcon,
      t["com.myoxus.import.docx"](),
      edgeless ? t["com.myoxus.export.word.mode"]() : docxHint,
    ],
    ["snapshot", PageIcon, t["Export to Snapshot"]()],
  );
  return rows;
}

export function ExportMenuItem<T>(cfg: ExportMenuItemProps<T>) {
  const locked = Boolean(cfg.unavailableReason);
  const itemNode = (
    <UI.MenuItem
      aria-description={cfg.unavailableReason}
      aria-disabled={locked || cfg.disabled}
      block
      className={cfg.className}
      closeMenuOnClick={!locked}
      data-testid={`export-to-${cfg.type}`}
      disabled={cfg.disabled}
      onSelect={() => {
        if (!locked) cfg.onSelect();
      }}
      prefixIcon={cfg.icon}
      suffix={locked ? <InformationIcon /> : cfg.suffix}
    >
      {cfg.label}
    </UI.MenuItem>
  );
  return locked ? (
    <UI.Tooltip
      content={cfg.unavailableReason}
      events={{ focus: true, hover: true, touch: false }}
    >
      {itemNode}
    </UI.Tooltip>
  ) : (
    itemNode
  );
}

export const PrintMenuItems = (opts: ExportProps) => (
  <ExportMenuItem
    className={opts.className}
    icon={<PrinterIcon />}
    label={useI18n()["com.myoxus.export.print"]()}
    onSelect={() => opts.exportHandler("pdf")}
    type="pdf"
  />
);

/** Declarative document export format list for Page, Edgeless, and Mermaid diagrams. */
export function ExportMenuItems(opts: ExportProps) {
  const t = useI18n();
  const entries = collectFormats(
    t,
    opts.pageMode === "edgeless",
    Boolean(opts.isMermaidDiagram),
    opts.docxUnavailableReason,
  );
  return (
    <>
      {entries.map(([format, IconComp, caption, hint]) => (
        <ExportMenuItem
          key={format}
          className={opts.className}
          icon={<IconComp />}
          label={caption}
          onSelect={() => opts.exportHandler(format)}
          type={format}
          unavailableReason={hint}
        />
      ))}
    </>
  );
}

export function Export(opts: ExportProps) {
  const t = useI18n();
  return (
    <UI.MenuSub
      items={
        <>
          <ExportMenuItems {...opts} />
          {opts.pageMode !== "edgeless" ? (
            <>
              <UI.MenuSeparator />
              <PrintMenuItems {...opts} />
            </>
          ) : null}
        </>
      }
      narrowBehavior="inline"
      subOptions={{
        onOpenChange: (isOpen) => {
          if (isOpen) track.$.header.docOptions.export();
        },
      }}
      triggerOptions={{
        "data-testid": "export-menu",
        prefixIcon: <ExportIcon />,
      }}
    >
      {t.Export()}
    </UI.MenuSub>
  );
}
