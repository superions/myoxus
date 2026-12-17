// SPDX-License-Identifier: AGPL-3.0-or-later

import {
  Button,
  Group,
  MyoxusTextInput,
  NumberInput,
  Stack,
} from "@myoxus/ui-facade";
import { type DataPieChartItem } from "@myoxus/ui-facade/charts";
import type { MermaidPieReactHostProps } from "@virgultum/block-mermaid";
import { type KeyboardEvent, useEffect, useState } from "react";

export function MermaidPieSlicePopover({
  close,
  draft,
  draftDiagnosis,
  draftValid,
  item,
  onDraftApply,
  onDraftChange,
  onValueApply,
  props,
}: {
  readonly close: () => void;
  readonly draft: boolean;
  readonly draftDiagnosis: string | null;
  readonly draftValid: boolean;
  readonly item: DataPieChartItem;
  readonly onDraftApply: () => void;
  readonly onDraftChange: (label: string, value: number) => void;
  readonly onValueApply: (sliceId: string, value: number) => void;
  readonly props: MermaidPieReactHostProps;
}) {
  const [labelDraft, setLabelDraft] = useState(item.label);
  const [labelTouched, setLabelTouched] = useState(false);
  const [valueDraft, setValueDraft] = useState<number | string>(item.value);
  useEffect(() => {
    setLabelDraft(item.label);
    setValueDraft(item.value);
  }, [item.id, item.label, item.value]);
  useEffect(() => {
    setLabelTouched(false);
  }, [item.id]);
  const handleKeyDown = (event: KeyboardEvent) => {
    if (event.key === "Escape") {
      event.preventDefault();
      close();
    } else if (event.key === "Enter") {
      event.preventDefault();
      if (draft) {
        if (
          draftValid &&
          labelDraft.trim() &&
          typeof valueDraft === "number" &&
          Number.isFinite(valueDraft) &&
          valueDraft >= 0
        ) {
          onDraftApply();
        }
      } else if (
        typeof valueDraft === "number" &&
        Number.isFinite(valueDraft) &&
        valueDraft >= 0
      ) {
        onValueApply(item.id, valueDraft);
        close();
      }
    }
  };
  if (draft) {
    const labelInvalid =
      (labelTouched && draftDiagnosis === "pie.slice-label-empty") ||
      draftDiagnosis === "pie.slice-label-duplicate";
    const valueInvalid =
      typeof valueDraft !== "number" ||
      !Number.isFinite(valueDraft) ||
      valueDraft < 0 ||
      draftDiagnosis === "pie.slice-value-invalid";
    return (
      <Stack gap="xs">
        <MyoxusTextInput
          autoFocus
          aria-label={props.labels.label}
          disabled={props.readonly}
          error={labelInvalid ? props.labels.invalid : undefined}
          label={props.labels.label}
          onChange={(label) => {
            setLabelTouched(true);
            setLabelDraft(label);
            if (typeof valueDraft === "number") {
              onDraftChange(label, valueDraft);
            }
          }}
          onKeyDown={handleKeyDown}
          value={labelDraft}
        />
        <NumberInput
          aria-label={props.labels.value}
          disabled={props.readonly}
          error={valueInvalid ? props.labels.invalid : undefined}
          label={props.labels.value}
          min={0}
          onChange={(value) => {
            setValueDraft(value);
            if (typeof value === "number") {
              onDraftChange(labelDraft, value);
            }
          }}
          onKeyDown={handleKeyDown}
          value={valueDraft}
        />
        <Group gap="xs" justify="flex-end" wrap="nowrap">
          <Button onClick={close} variant="plain">
            {props.labels.cancel}
          </Button>
          <Button
            disabled={props.readonly || !draftValid || valueInvalid}
            onClick={onDraftApply}
            variant="primary"
          >
            {props.labels.add}
          </Button>
        </Group>
      </Stack>
    );
  }
  const valueValid =
    typeof valueDraft === "number" &&
    Number.isFinite(valueDraft) &&
    valueDraft >= 0;
  return (
    <Stack gap="xs">
      <NumberInput
        autoFocus
        aria-label={`${props.labels.value}: ${item.label}`}
        disabled={props.readonly}
        error={valueValid ? undefined : props.labels.invalid}
        label={item.label}
        min={0}
        onChange={(value) => {
          setValueDraft(value);
        }}
        onKeyDown={handleKeyDown}
        value={valueDraft}
      />
      <Group gap="xs" justify="flex-end" wrap="nowrap">
        <Button onClick={close} variant="plain">
          {props.labels.cancel}
        </Button>
        <Button
          disabled={props.readonly || !valueValid || valueDraft === item.value}
          onClick={() => {
            if (valueValid) {
              onValueApply(item.id, valueDraft);
              close();
            }
          }}
        >
          {props.labels.apply}
        </Button>
      </Group>
    </Stack>
  );
}
