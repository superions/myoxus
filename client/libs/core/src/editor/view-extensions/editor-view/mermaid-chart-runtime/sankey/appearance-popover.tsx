// SPDX-License-Identifier: AGPL-3.0-or-later

import { useI18n } from "@myoxus/i18n";
import { ResetIcon } from "@myoxus/icons";
import {
  Badge,
  Button,
  ColorInput,
  Divider,
  Group,
  IconButton,
  MyoxusSwitch,
  MyoxusTextInput,
  NumberInput,
  Scrollable,
  Select,
  Stack,
} from "@myoxus/ui-facade";
import {
  mermaidMessages as messages,
  type MermaidSankeyReactHostProps,
  type SankeyCommand,
  type SankeyConfig,
} from "@virgultum/block-mermaid";
import { useState } from "react";

import { CHART_POPOVER_SCROLL_MAX_HEIGHT } from "../common";

const fieldLabels: Record<
  Exclude<keyof SankeyConfig, "nodeColors">,
  () => string
> = {
  height: messages.xyHeight,
  labelStyle: messages.sankeyLabelStyle,
  linkColor: messages.sankeyLinkColor,
  nodeAlignment: messages.sankeyNodeAlignment,
  nodePadding: messages.sankeyNodePadding,
  nodeWidth: messages.sankeyNodeWidth,
  prefix: messages.sankeyPrefix,
  showValues: messages.sankeyShowValues,
  suffix: messages.sankeySuffix,
  useMaxWidth: messages.xyUseMaxWidth,
  width: messages.xyWidth,
};

function getSelectOptions() {
  return {
    labelStyle: [
      { value: "legacy", label: messages.sankeyLabelLegacy() },
      { value: "outlined", label: messages.sankeyLabelOutlined() },
    ],
    nodeAlignment: [
      { value: "left", label: messages.sankeyLayoutLeft() },
      { value: "right", label: messages.sankeyLayoutRight() },
      { value: "center", label: messages.sankeyLayoutCenter() },
      { value: "justify", label: messages.sankeyLayoutJustify() },
    ],
    linkColor: [
      { value: "gradient", label: messages.sankeyLinkGradient() },
      { value: "source", label: messages.chartSource() },
      { value: "target", label: messages.chartTarget() },
    ],
  } as const;
}

const appearanceFields: readonly Exclude<keyof SankeyConfig, "nodeColors">[] = [
  "nodeAlignment",
  "showValues",
  "prefix",
  "suffix",
  "nodeWidth",
  "nodePadding",
  "labelStyle",
  "linkColor",
  "width",
  "height",
  "useMaxWidth",
];

export function SankeyAppearancePopover({
  onApply,
  onCancel,
  onPreviewConfig,
  props,
}: {
  readonly onApply: (commands: readonly SankeyCommand[]) => boolean;
  readonly onCancel: () => void;
  readonly onPreviewConfig: (config?: SankeyConfig) => void;
  readonly props: MermaidSankeyReactHostProps;
}) {
  const t = useI18n();
  const [changes, setChanges] = useState<Partial<SankeyConfig>>({});
  const [pickingCustomLinkColor, setPickingCustomLinkColor] = useState(false);
  const commandsFor = (next: Partial<SankeyConfig>) =>
    Object.entries(next).map(([field, value]) => ({
      type: "config.set" as const,
      field: field as keyof SankeyConfig,
      value,
    }));
  const change = <K extends keyof SankeyConfig>(
    field: K,
    value: SankeyConfig[K] | undefined,
  ) => {
    const next = { ...changes, [field]: value };
    const result = props.onPreviewCommand(commandsFor(next));
    onPreviewConfig(result.changed ? result.model.config : props.model.config);
    setChanges(next);
  };
  const commands = commandsFor(changes);
  const preview = props.onPreviewCommand(commands);
  const selectOptions = getSelectOptions();
  return (
    <>
      <Scrollable.Viewport
        autosize
        maxHeight={CHART_POPOVER_SCROLL_MAX_HEIGHT}
        offsetScrollbars="y"
      >
        <Stack gap="xs" pb="xs">
          {appearanceFields.map((field) => {
            const value = Object.hasOwn(changes, field)
              ? changes[field]
              : props.model.config[field];
            const options =
              field === "nodeAlignment" ||
              field === "labelStyle" ||
              field === "linkColor"
                ? selectOptions[field]
                : null;
            const standardLinkColor =
              field === "linkColor" &&
              ["gradient", "source", "target"].includes(String(value));
            const showCustomLinkColor =
              field === "linkColor" &&
              (!standardLinkColor || pickingCustomLinkColor);
            const isOverridden =
              preview.model.configOverrides.includes(field) ||
              Object.hasOwn(changes, field);
            return (
              <Group key={field} align="flex-end" gap="xs" wrap="nowrap">
                <div style={{ flex: 1, minWidth: 0 }}>
                  {field === "linkColor" ? (
                    <Stack gap="xs">
                      <Select
                        block
                        label={fieldLabels[field]()}
                        data={[
                          ...selectOptions.linkColor,
                          {
                            value: "custom",
                            label: t["com.myoxus.editor.color.custom"](),
                          },
                        ]}
                        value={showCustomLinkColor ? "custom" : String(value)}
                        onChange={(next) => {
                          if (next === "custom") {
                            setPickingCustomLinkColor(true);
                            return;
                          }
                          setPickingCustomLinkColor(false);
                          change(field, next);
                        }}
                        disabled={props.readonly}
                      />
                      {showCustomLinkColor ? (
                        <ColorInput
                          allowEmpty
                          aria-label={fieldLabels[field]()}
                          value={standardLinkColor ? "" : String(value ?? "")}
                          onChange={(next) => change(field, next)}
                          disabled={props.readonly}
                        />
                      ) : null}
                    </Stack>
                  ) : options ? (
                    <Select
                      block
                      label={fieldLabels[field]()}
                      data={[...options]}
                      value={typeof value === "string" ? value : null}
                      onChange={(next) =>
                        change(field, next as SankeyConfig[typeof field])
                      }
                      disabled={props.readonly}
                    />
                  ) : typeof props.model.config[field] === "boolean" ? (
                    <MyoxusSwitch
                      checked={Boolean(value)}
                      onChange={(next) => change(field, next)}
                      disabled={props.readonly}
                    >
                      {fieldLabels[field]()}
                    </MyoxusSwitch>
                  ) : typeof props.model.config[field] === "number" ? (
                    <NumberInput
                      label={fieldLabels[field]()}
                      value={typeof value === "number" ? value : ""}
                      onChange={(next) =>
                        change(field, next === "" ? NaN : Number(next))
                      }
                      disabled={props.readonly}
                    />
                  ) : (
                    <MyoxusTextInput
                      label={fieldLabels[field]()}
                      value={typeof value === "string" ? value : ""}
                      onChange={(next) => change(field, next)}
                      disabled={props.readonly}
                    />
                  )}
                </div>
                <Badge>
                  {preview.model.configOverrides.includes(field)
                    ? messages.modeSource()
                    : messages.optionDefault()}
                </Badge>
                <IconButton
                  icon={<ResetIcon />}
                  aria-label={messages.architectureReset()}
                  tooltip={messages.architectureReset()}
                  onClick={() => {
                    if (field === "linkColor") setPickingCustomLinkColor(false);
                    change(field, undefined);
                  }}
                  disabled={props.readonly || !isOverridden}
                />
              </Group>
            );
          })}
        </Stack>
      </Scrollable.Viewport>
      <Divider />
      <Group gap="xs" justify="flex-end" pt="xs">
        <Button
          variant="plain"
          onClick={() => {
            onPreviewConfig(undefined);
            onCancel();
          }}
        >
          {messages.cancel()}
        </Button>
        <Button
          disabled={props.readonly || !preview.changed}
          onClick={() => {
            onPreviewConfig(undefined);
            onApply(commands);
          }}
          variant="primary"
        >
          {messages.architectureApply()}
        </Button>
      </Group>
    </>
  );
}
