// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

import { useI18n } from "@myoxus/i18n";
import {
  ExportIcon,
  ExportToHtmlIcon,
  ExportToMarkdownIcon,
  ExportToPngIcon,
  FileIconDocxIcon,
  FileIconPptxIcon,
  FileTextIcon,
  InformationIcon,
  PageIcon,
  PrinterIcon,
  WorkflowIcon,
} from "@myoxus/icons/react";
import { track } from "@myoxus/track";
import * as UI from "@myoxus/ui-facade";
import { type ComponentType, Fragment, type ReactNode } from "react";

export type ExportFormatType =
  | "pdf"
  | "docx"
  | "odt"
  | "pptx"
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
  officeUnavailableReason?: string;
  pptxUnavailableReason?: string;
  hasFrames?: boolean;
  exportHandler: (format: ExportFormatType) => void;
  isMermaidDiagram?: boolean;
  pageMode?: "edgeless" | "page";
};

type FormatTuple = [ExportFormatType, ComponentType, string, string?];

interface ExportFormatSection {
  readonly id: string;
  readonly label: string;
  readonly items: readonly FormatTuple[];
}

function collectFormatSections(
  t: ReturnType<typeof useI18n>,
  edgeless: boolean,
  mermaid: boolean,
  officeHint?: string,
  pptxHint?: string,
  hasFrames?: boolean,
): ExportFormatSection[] {
  const pptxReason = !edgeless
    ? t["com.myoxus.export.pptx.mode"]()
    : hasFrames === false
      ? t["com.myoxus.export.pptx.empty"]()
      : pptxHint;

  const documents: FormatTuple[] = [
    ["pdf-export", PrinterIcon, t["com.myoxus.export.pdf.menu-label"]()],
    [
      "docx",
      FileIconDocxIcon,
      t["com.myoxus.import.docx"](),
      edgeless ? t["com.myoxus.export.word.mode"]() : officeHint,
    ],
    [
      "odt",
      FileTextIcon,
      t["com.myoxus.export.odt"](),
      edgeless ? t["com.myoxus.export.odt.mode"]() : officeHint,
    ],
    ["pptx", FileIconPptxIcon, t["com.myoxus.import.pptx"](), pptxReason],
  ];

  const webAndText: FormatTuple[] = [
    ["html", ExportToHtmlIcon, t["Export to HTML"]()],
    ["markdown", ExportToMarkdownIcon, t["Export to Markdown"]()],
    ...(!edgeless
      ? [["png", ExportToPngIcon, t["Export to PNG"]()] as FormatTuple]
      : []),
  ];

  const sections: ExportFormatSection[] = [
    {
      id: "documents",
      label: t.Documents(),
      items: documents,
    },
    {
      id: "web-text",
      label: t["com.myoxus.export.section.web-text"](),
      items: webAndText,
    },
  ];

  if (mermaid) {
    sections.push({
      id: "diagrams",
      label: t["com.myoxus.export.section.diagrams"](),
      items: [
        ["mermaid-source", WorkflowIcon, "Mermaid (.mmd)"],
        ["mermaid-markdown", ExportToMarkdownIcon, "Mermaid Markdown"],
        ["mermaid-svg", WorkflowIcon, "Mermaid SVG"],
        ["mermaid-png", ExportToPngIcon, "Mermaid PNG"],
      ],
    });
  }

  sections.push({
    id: "archive",
    label: t["com.myoxus.export.section.archive"](),
    items: [["snapshot", PageIcon, t["Export to Snapshot"]()]],
  });

  return sections;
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

/** Declarative, semantically grouped document export menu for Page, Edgeless, and Mermaid diagrams. */
export function ExportMenuItems(opts: ExportProps) {
  const t = useI18n();
  const sections = collectFormatSections(
    t,
    opts.pageMode === "edgeless",
    Boolean(opts.isMermaidDiagram),
    opts.officeUnavailableReason,
    opts.pptxUnavailableReason,
    opts.hasFrames,
  );
  return (
    <>
      {sections.map((section, index) => (
        <Fragment key={section.id}>
          {index > 0 ? <UI.MenuSeparator /> : null}
          <UI.MenuSectionLabel data-testid={`export-section-${section.id}`}>
            {section.label}
          </UI.MenuSectionLabel>
          {section.items.map(([format, IconComp, caption, hint]) => (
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
        </Fragment>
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
