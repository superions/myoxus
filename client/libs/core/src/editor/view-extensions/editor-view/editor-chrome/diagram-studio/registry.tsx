// SPDX-License-Identifier: AGPL-3.0-or-later
// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors

import type { Doc } from "@myoxus/core/modules/doc";
import { useLiveData } from "@myoxus/infra";
import type { EditorHost } from "@virgultum/editor/std";
import { FlowchartAuthoringToolbar } from "../flowchart-authoring";
import { ArchitectureStudioToolbar } from "./architecture/toolbar";
import { BlockStudioToolbar } from "./block/toolbar";
import { C4StudioToolbar } from "./c4/toolbar";
import { ClassStudioToolbar } from "./class/toolbar";
import { ErStudioToolbar } from "./er/toolbar";
import { GitGraphStudioToolbar } from "./gitgraph/toolbar";
import { MindmapStudioToolbar } from "./mindmap/toolbar";
import { RequirementStudioToolbar } from "./requirement/toolbar";
import { SequenceStudioToolbar } from "./sequence/toolbar";
import { StateStudioToolbar } from "./state/toolbar";
import { resolveDiagramStudioFamily } from "./studio-meta";

export interface DiagramStudioToolbarProps {
  readonly editor: EditorHost | null;
  readonly doc: Doc;
  readonly readonly?: boolean;
}

/**
 * Lazy-loaded router mounting the active Mermaid Diagram Studio Ribbon for
 * Edgeless diagram documents.
 */
export function DiagramStudioToolbar({
  editor,
  doc,
  readonly = false,
}: DiagramStudioToolbarProps) {
  const docMeta = useLiveData(doc.meta$);
  const family = resolveDiagramStudioFamily(docMeta);

  switch (family) {
    case "flowchart":
      return (
        <FlowchartAuthoringToolbar
          editor={editor}
          doc={doc}
          readonly={readonly}
        />
      );
    case "sequence":
      return (
        <SequenceStudioToolbar editor={editor} doc={doc} readonly={readonly} />
      );
    case "architecture":
      return (
        <ArchitectureStudioToolbar
          editor={editor}
          doc={doc}
          readonly={readonly}
        />
      );
    case "c4":
      return <C4StudioToolbar editor={editor} doc={doc} readonly={readonly} />;
    case "er":
      return <ErStudioToolbar editor={editor} doc={doc} readonly={readonly} />;
    case "mindmap":
      return (
        <MindmapStudioToolbar editor={editor} doc={doc} readonly={readonly} />
      );
    case "state":
      return (
        <StateStudioToolbar editor={editor} doc={doc} readonly={readonly} />
      );
    case "class":
      return (
        <ClassStudioToolbar editor={editor} doc={doc} readonly={readonly} />
      );
    case "requirement":
      return (
        <RequirementStudioToolbar
          editor={editor}
          doc={doc}
          readonly={readonly}
        />
      );
    case "block":
      return (
        <BlockStudioToolbar editor={editor} doc={doc} readonly={readonly} />
      );
    case "gitgraph":
      return (
        <GitGraphStudioToolbar editor={editor} doc={doc} readonly={readonly} />
      );
    default:
      return null;
  }
}
