// SPDX-License-Identifier: AGPL-3.0-or-later
// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors

import {
  MermaidFamilyReactHostIdentifier,
  mermaidMessages as m,
  mermaidMindmapRendererToken,
  MindmapDesign,
  type PreparedMindmapTree,
  prepareMindmapTree,
  readMermaidSourceLimit,
} from "@virgultum/block-mermaid";
import type { EditorHost } from "@virgultum/editor/std";
import { type ReactNode, useEffect, useMemo, useState } from "react";

import type { MindmapTreeNode } from "./markdown";
import { markdownToMindmap } from "./markdown";

export interface MindmapCandidateState {
  node: MindmapTreeNode | null;
  style: MindmapDesign;
}

export interface MiniMindmapPreviewProps {
  answer: string;
  height?: number;
  host: EditorHost;
  mindmapStyle?: MindmapDesign;
  templateShow?: boolean;
  onCandidateChange?: (state: MindmapCandidateState) => void;
}

/**
 * Renders a live Mermaid mindmap candidate preview inside the AI panel using
 * the active Mermaid family React host, reporting validated candidate state
 * back to the caller without mutating the document during streaming.
 */
export function MiniMindmapPreview({
  answer,
  height = 400,
  host,
  mindmapStyle,
  templateShow = true,
  onCandidateChange,
}: MiniMindmapPreviewProps): ReactNode {
  const [limit, setLimit] = useState<number | null>(null);
  const [limitError, setLimitError] = useState<string | null>(null);
  const [design, setDesign] = useState<MindmapDesign>(
    mindmapStyle ?? MindmapDesign.FOUR,
  );

  useEffect(() => {
    if (mindmapStyle !== undefined) {
      setDesign(mindmapStyle);
    }
  }, [mindmapStyle]);

  useEffect(() => {
    let active = true;
    readMermaidSourceLimit()
      .then((resolved) => {
        if (active) {
          setLimit(resolved);
          setLimitError(null);
        }
      })
      .catch(() => {
        if (active) {
          setLimitError(m.errorTitle());
        }
      });
    return () => {
      active = false;
    };
  }, []);

  const computed = useMemo<{
    candidate: PreparedMindmapTree | null;
    node: MindmapTreeNode | null;
    error: string | null;
  }>(() => {
    if (limitError) {
      return { candidate: null, node: null, error: limitError };
    }
    if (!host || limit === null) {
      return { candidate: null, node: null, error: null };
    }
    try {
      if (answer.length > limit) throw new Error("source-limit");
      const node = markdownToMindmap(
        answer,
        host.store,
        host.std.store.provider,
      );
      if (!node) throw new Error("mindmap-tree");
      return {
        candidate: prepareMindmapTree(node, limit, design),
        node,
        error: null,
      };
    } catch {
      return {
        candidate: null,
        node: null,
        error: m.visualMutationSourceRejected("mindmap"),
      };
    }
  }, [answer, design, host, limit, limitError]);

  useEffect(() => {
    if (!onCandidateChange || limit === null) return;
    if (computed.node && !computed.error) {
      onCandidateChange({ node: computed.node, style: design });
    } else if (computed.error) {
      onCandidateChange({ node: null, style: design });
    }
  }, [computed.error, computed.node, design, limit, onCandidateChange]);

  const mermaidHost = host.std.getOptional(MermaidFamilyReactHostIdentifier);
  if (!mermaidHost) return null;

  if (computed.error) {
    return mermaidHost.renderShellNotice({
      title: m.errorTitle(),
      message: computed.error,
      tone: "error",
    });
  }

  if (!computed.candidate) {
    return m.loading();
  }

  return mermaidHost.renderFamilyEditor(mermaidMindmapRendererToken, {
    surface: "preview",
    host,
    model: computed.candidate.model,
    design,
    height,
    showDesigns: templateShow,
    onDesignChange: setDesign,
  });
}
