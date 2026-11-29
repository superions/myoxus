// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

import type { TranscriptionBlockModel } from "@myoxus/core/editor/ai/blocks/transcription-block/model";
import { LiveData, useLiveData } from "@myoxus/infra";
import { MyoxusText, Paper, Stack } from "@myoxus/ui-facade";
import type { BlockModel } from "@virgultum/editor/store";
import { useMemo } from "react";

function collectTranscriptLines(block: BlockModel): string[] {
  const lines: string[] = [];
  const visit = (node: BlockModel) => {
    const props = node.props as { text?: { toString?: () => string } };
    const text = props.text?.toString?.().trim();
    if (text) {
      lines.push(text);
    }
    for (const child of node.children ?? []) {
      visit(child);
    }
  };
  visit(block);
  return lines;
}

export interface TranscriptionBlockProps {
  readonly model: TranscriptionBlockModel;
}

/**
 * Renders persisted audio transcript paragraphs stored under a
 * `TranscriptionBlockModel` on shared Mantine/Facade typography primitives.
 */
export function TranscriptionBlock({ model }: TranscriptionBlockProps) {
  const childMap$ = useMemo(() => LiveData.fromSignal(model.childMap), [model]);
  const childMap = useLiveData(childMap$);

  const lines = useMemo(() => {
    void childMap;
    return collectTranscriptLines(model as unknown as BlockModel);
  }, [childMap, model]);

  if (lines.length === 0) return null;

  return (
    <Paper withBorder p="sm" radius="sm" data-myoxus-ui-role="audio-transcript">
      <Stack gap="xs">
        {lines.map((line, index) => (
          <MyoxusText
            key={`${index}-${line.slice(0, 24)}`}
            component="p"
            m={0}
            tone={index === 0 ? "primary" : "secondary"}
            typographySlot={index === 0 ? "label-compact" : "body-small"}
          >
            {line}
          </MyoxusText>
        ))}
      </Stack>
    </Paper>
  );
}
