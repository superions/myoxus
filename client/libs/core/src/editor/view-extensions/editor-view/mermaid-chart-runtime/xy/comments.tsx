// SPDX-License-Identifier: AGPL-3.0-or-later

import { DownloadIcon, MoreHorizontalIcon } from "@myoxus/icons";
import {
  Button,
  Divider,
  Group,
  IconButton,
  MyoxusTextInput,
  Popover,
  PopoverContent,
  PopoverTarget,
  Stack,
  Textarea,
} from "@myoxus/ui-facade";
import { DataChartCommentMarker } from "@myoxus/ui-facade/charts";
import type {
  MermaidXyCommentAnchor,
  MermaidXyCommentCommand,
  MermaidXyReactHostProps,
} from "@virgultum/block-mermaid";
import { useEffect, useRef, useState } from "react";

import { CHART_POPOVER_Z_INDEX } from "../common";
import { DIAGRAM_POPOVER_WIDTH } from "../../editor-chrome/diagram-studio/popover-widths";

export function MermaidXyCommentMarker({
  anchor,
  onCommand,
  props,
}: {
  readonly anchor: MermaidXyCommentAnchor;
  readonly onCommand: (command: MermaidXyCommentCommand) => boolean;
  readonly props: MermaidXyReactHostProps;
}) {
  const comments = props.model.comments.filter(
    (comment) =>
      (anchor.kind === "diagram" &&
        (comment.anchor.kind === "diagram" ||
          comment.anchor.kind === "metadata")) ||
      (comment.anchor.kind === anchor.kind &&
        anchor.kind !== "diagram" &&
        "id" in comment.anchor &&
        comment.anchor.id === anchor.id),
  );
  const plot =
    anchor.kind === "plot"
      ? props.model.plots.find((candidate) => candidate.id === anchor.id)
      : undefined;
  const anchorLabel =
    anchor.kind === "x-axis"
      ? props.labels.x
      : anchor.kind === "y-axis"
        ? props.labels.y
        : plot
          ? plot.titleExplicit
            ? plot.title
            : `${plot.kind === "bar" ? props.labels.bar : props.labels.line} ${plot.order + 1}`
          : "";
  return (
    <DataChartCommentMarker
      addLabel={props.labels.addComment}
      applyLabel={props.labels.apply}
      deleteLabel={props.labels.delete}
      invalidLabel={props.labels.invalid}
      items={comments}
      label={
        anchorLabel
          ? `${props.labels.comments} · ${anchorLabel}`
          : props.labels.comments
      }
      onAdd={(text) =>
        onCommand({ anchor, position: "after", text, type: "comment.add" })
      }
      onDelete={(commentId) => onCommand({ commentId, type: "comment.delete" })}
      onUpdate={(commentId, text) =>
        onCommand({ commentId, text, type: "comment.update" })
      }
      readonly={props.readonly}
      revision={props.model.sourceHash}
    />
  );
}

export function MermaidXyAccessibilityPopover({
  onApply,
  onOpenedChange,
  opened,
  props,
}: {
  readonly onApply: (title: string, description: string) => boolean;
  readonly onOpenedChange: (opened: boolean) => void;
  readonly opened: boolean;
  readonly props: MermaidXyReactHostProps;
}) {
  const sourceHashRef = useRef(props.model.sourceHash);
  const [title, setTitle] = useState(props.model.accessibilityTitle);
  const [description, setDescription] = useState(
    props.model.accessibilityDescription,
  );
  useEffect(() => {
    if (sourceHashRef.current === props.model.sourceHash) return;
    sourceHashRef.current = props.model.sourceHash;
    onOpenedChange(false);
    setTitle(props.model.accessibilityTitle);
    setDescription(props.model.accessibilityDescription);
  }, [
    props.model.accessibilityDescription,
    props.model.accessibilityTitle,
    props.model.sourceHash,
    onOpenedChange,
  ]);
  const invalidTitle = /[\r\n]/.test(title);
  const invalidDescription = description
    .split(/\r\n|\r|\n/)
    .some((line) => line.trim() === "}");
  return (
    <Popover
      fitViewport
      onChange={onOpenedChange}
      opened={opened}
      position="bottom-start"
      returnFocus
      trapFocus
      width={DIAGRAM_POPOVER_WIDTH.standard}
      zIndex={CHART_POPOVER_Z_INDEX}
    >
      <PopoverTarget>
        <IconButton
          aria-label={props.labels.more}
          aria-pressed={opened}
          icon={<MoreHorizontalIcon />}
          onClick={() => onOpenedChange(!opened)}
          tooltip={props.labels.more}
          tooltipOptions={opened ? { opened: false } : undefined}
          variant={opened ? "solid" : "plain"}
        />
      </PopoverTarget>
      <PopoverContent>
        <Stack gap="xs">
          <MyoxusTextInput
            aria-label={props.labels.accessibilityTitle}
            error={invalidTitle ? props.labels.invalid : undefined}
            label={props.labels.accessibilityTitle}
            onChange={setTitle}
            value={title}
          />
          <Textarea
            aria-label={props.labels.accessibilityDescription}
            error={invalidDescription ? props.labels.invalid : undefined}
            label={props.labels.accessibilityDescription}
            onChange={setDescription}
            value={description}
          />
          <Group gap="xs" justify="flex-end" wrap="nowrap">
            <Button onClick={() => onOpenedChange(false)} variant="plain">
              {props.labels.cancel}
            </Button>
            <Button
              disabled={invalidTitle || invalidDescription}
              onClick={() => {
                if (onApply(title, description)) onOpenedChange(false);
              }}
              variant="primary"
            >
              {props.labels.apply}
            </Button>
          </Group>
          <Divider />
          <Button
            block
            justifyContent="flex-start"
            onClick={() => {
              props.onExportMmd();
              onOpenedChange(false);
            }}
            prefix={<DownloadIcon />}
            variant="plain"
          >
            {props.labels.exportMmd}
          </Button>
        </Stack>
      </PopoverContent>
    </Popover>
  );
}
