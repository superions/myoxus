// SPDX-License-Identifier: AGPL-3.0-or-later
import type { AIModel } from "@myoxus/core/modules/ai-button/services/models";
import { useI18n } from "@myoxus/i18n";
import { SettingsIcon } from "@myoxus/icons/react";
import {
  Badge,
  Button,
  Checkbox,
  Group,
  IconButton,
  MyoxusText,
  Popover,
  PopoverContent,
  PopoverTarget,
  Select,
  Slider,
  Stack,
} from "@myoxus/ui-facade";
import { useId, useMemo, useState } from "react";

const EMPTY_REASONING_LEVELS: readonly string[] = [];

const NATIVE_TOOL_LABEL_KEY = {
  read_doc: "com.myoxus.ai.tools.read-document",
  search_docs: "com.myoxus.ai.tools.search-documents",
  workspace_get: "com.myoxus.ai.tools.read-workspace",
  create_file: "com.myoxus.ai.tools.create-file",
} as const;

export interface ChatPreferenceMenuProps {
  models: AIModel[];
  modelId?: string;
  modelStatus: "loading" | "ready" | "empty" | "error";
  onReloadModels: () => Promise<void>;
  onRefreshModels?: () => Promise<void> | void;
  reasoning?: boolean;
  reasoningAvailable?: boolean;
  reasoningLevel?: string;
  reasoningLevels?: readonly string[];
  searchWorkspace: boolean;
  nativeSearchAvailable?: boolean | null;
  semanticSearchState?: VirgultumPresets.SemanticSearchState;
  toolsSupported?: boolean | null;
  availableTools?: readonly string[];
  disabled: boolean;
  onModelChange: (id: string) => void;
  onReasoningChange?: (enabled: boolean) => void;
  onReasoningLevelChange?: (level: string | null) => void;
  onSearchChange: (enabled: boolean) => void;
}

/** Native preference controls project existing services, not view-owned copies. */
export function ChatPreferenceMenu(props: ChatPreferenceMenuProps) {
  const t = useI18n();
  const [open, setOpen] = useState(false);
  const reasoningLabelId = useId();

  const reasoningLevels = props.reasoningLevels ?? EMPTY_REASONING_LEVELS;
  const showReasoningControl =
    reasoningLevels.length > 0 && Boolean(props.onReasoningLevelChange);

  const reasoningSteps = useMemo(() => {
    if (!showReasoningControl) return [];
    return [
      {
        value: "",
        label: t["com.myoxus.ai.chat-panel.reasoning-level.default"](),
      },
      ...reasoningLevels.map((level) => ({
        value: level,
        label: level,
      })),
    ];
  }, [reasoningLevels, showReasoningControl, t]);

  const propReasoningIndex = useMemo(() => {
    if (!reasoningSteps.length) return 0;
    if (!props.reasoningLevel) return 0;
    const found = reasoningSteps.findIndex(
      (step) => step.value === props.reasoningLevel,
    );
    return found >= 0 ? found : 0;
  }, [props.reasoningLevel, reasoningSteps]);

  const [syncedPropIndex, setSyncedPropIndex] = useState(propReasoningIndex);
  const [sliderIndex, setSliderIndex] = useState(propReasoningIndex);
  if (syncedPropIndex !== propReasoningIndex) {
    setSyncedPropIndex(propReasoningIndex);
    setSliderIndex(propReasoningIndex);
  }
  const boundedIndex = Math.max(
    0,
    Math.min(sliderIndex, Math.max(0, reasoningSteps.length - 1)),
  );
  const activeReasoningStep = reasoningSteps[boundedIndex];
  const sliderNodes = useMemo(
    () => reasoningSteps.map((_, index) => index),
    [reasoningSteps],
  );

  const handleOpenChange = (nextOpen: boolean) => {
    setOpen(nextOpen);
    if (nextOpen) {
      void props.onRefreshModels?.();
    }
  };

  const activeToolLabels = (props.availableTools ?? []).map((toolName) => {
    const key =
      NATIVE_TOOL_LABEL_KEY[toolName as keyof typeof NATIVE_TOOL_LABEL_KEY];
    return key ? t[key]() : toolName;
  });

  return (
    <Popover
      open={open}
      onOpenChange={handleOpenChange}
      position="bottom-start"
      contentMeasure="reading"
      fitViewport
      trapFocus
      returnFocus
      closeOnEscape
    >
      <PopoverTarget>
        <IconButton
          size="small"
          data-testid="chat-input-preference-trigger"
          aria-label={t["com.myoxus.ai.chat-panel.model"]()}
          tooltip={t["com.myoxus.ai.chat-panel.model"]()}
          tooltipOptions={{ opened: open ? false : undefined }}
          disabled={props.disabled}
          aria-expanded={open}
          onClick={() => handleOpenChange(!open)}
        >
          <SettingsIcon />
        </IconButton>
      </PopoverTarget>
      <PopoverContent
        role="dialog"
        aria-label={t["com.myoxus.ai.chat-panel.model"]()}
      >
        <Stack data-testid="chat-input-preference">
          {props.modelStatus === "loading" ? (
            <MyoxusText role="status">{t["Loading"]()}</MyoxusText>
          ) : null}
          {props.modelStatus === "empty" ? (
            <MyoxusText role="status">
              {t["com.myoxus.ai.models.empty"]()}
            </MyoxusText>
          ) : null}
          {props.modelStatus === "error" ? (
            <MyoxusText role="alert">
              {t["com.myoxus.ai.models.load-error"]()}
            </MyoxusText>
          ) : null}
          {props.modelStatus === "empty" || props.modelStatus === "error" ? (
            <Button onClick={() => void props.onReloadModels()}>
              {t["Retry"]()}
            </Button>
          ) : null}
          <Select
            block
            label={t["com.myoxus.ai.chat-panel.model"]()}
            value={props.modelId ?? null}
            data={props.models.map((model) => ({
              value: model.id,
              label: model.name,
            }))}
            disabled={
              props.disabled ||
              props.modelStatus !== "ready" ||
              !props.models.length
            }
            onChange={(id) => {
              if (id) props.onModelChange(id);
            }}
          />
          {props.modelStatus === "ready" &&
          props.modelId &&
          !props.models.some((model) => model.id === props.modelId) ? (
            <MyoxusText role="alert">
              {t["com.myoxus.ai.models.selection-unavailable"]()}
            </MyoxusText>
          ) : null}
          {showReasoningControl && activeReasoningStep ? (
            <Stack gap="xs" data-testid="chat-reasoning-level-control">
              <Group justify="space-between" wrap="nowrap" gap="xs">
                <MyoxusText
                  component="span"
                  id={reasoningLabelId}
                  typographySlot="bodySmall"
                  style={{ minWidth: 0 }}
                >
                  {t["com.myoxus.ai.chat-panel.reasoning-level"]()}
                </MyoxusText>
                <Badge
                  tone={boundedIndex > 0 ? "info" : "neutral"}
                  data-testid="chat-reasoning-level-value"
                  style={{ maxWidth: "55%", flexShrink: 0 }}
                >
                  {activeReasoningStep.label}
                </Badge>
              </Group>
              <Slider
                block
                data-testid="chat-reasoning-level-slider"
                min={0}
                max={reasoningSteps.length - 1}
                step={1}
                nodes={sliderNodes}
                restrictToMarks
                value={boundedIndex}
                disabled={props.disabled}
                aria-labelledby={reasoningLabelId}
                thumbLabel={t["com.myoxus.ai.chat-panel.reasoning-level"]()}
                label={null}
                thumbValueText={(idx) => reasoningSteps[idx]?.label ?? ""}
                onChange={(nextIndex) => {
                  setSliderIndex(nextIndex);
                }}
                onChangeEnd={(nextIndex) => {
                  setSliderIndex(nextIndex);
                  const step = reasoningSteps[nextIndex];
                  props.onReasoningLevelChange?.(step?.value || null);
                }}
              />
              <Group justify="space-between" wrap="nowrap" gap="xs">
                <MyoxusText
                  typographySlot="caption"
                  tone="secondary"
                  style={{
                    flex: 1,
                    minWidth: 0,
                    overflow: "hidden",
                    textOverflow: "ellipsis",
                    whiteSpace: "nowrap",
                  }}
                >
                  {reasoningSteps[0]?.label}
                </MyoxusText>
                {reasoningSteps.length === 3 ? (
                  <MyoxusText
                    typographySlot="caption"
                    tone="secondary"
                    style={{
                      maxWidth: "34%",
                      textAlign: "center",
                      overflow: "hidden",
                      textOverflow: "ellipsis",
                      whiteSpace: "nowrap",
                    }}
                  >
                    {reasoningSteps[1]?.label}
                  </MyoxusText>
                ) : null}
                <MyoxusText
                  typographySlot="caption"
                  tone="secondary"
                  style={{
                    flex: 1,
                    minWidth: 0,
                    textAlign: "right",
                    overflow: "hidden",
                    textOverflow: "ellipsis",
                    whiteSpace: "nowrap",
                  }}
                >
                  {reasoningSteps[reasoningSteps.length - 1]?.label}
                </MyoxusText>
              </Group>
            </Stack>
          ) : null}
          <Checkbox
            label={t["com.myoxus.ai.chat-panel.search-workspace"]()}
            checked={props.searchWorkspace}
            disabled={props.disabled}
            onChange={(event) =>
              props.onSearchChange(event.currentTarget.checked)
            }
          />
          {props.searchWorkspace ? (
            <Stack gap="2xs" data-testid="chat-search-capability-summary">
              {props.toolsSupported === false ? (
                <MyoxusText typographySlot="caption" tone="secondary">
                  {props.semanticSearchState === "available"
                    ? t[
                        "com.myoxus.ai.chat-panel.model-tools-disabled-semantic-active"
                      ]()
                    : t["com.myoxus.ai.chat-panel.model-tools-disabled"]()}
                </MyoxusText>
              ) : (
                <>
                  {props.nativeSearchAvailable ? (
                    <MyoxusText typographySlot="caption" tone="secondary">
                      {t[
                        "com.myoxus.ai.chat-panel.search-status-native-active"
                      ]()}
                    </MyoxusText>
                  ) : null}
                  {activeToolLabels.length > 0 ? (
                    <MyoxusText
                      typographySlot="caption"
                      tone="secondary"
                      data-testid="chat-active-tools-summary"
                    >
                      {t["com.myoxus.ai.chat-panel.search-status-tools-active"](
                        {
                          tools: activeToolLabels.join(", "),
                        },
                      )}
                    </MyoxusText>
                  ) : null}
                </>
              )}
              {props.semanticSearchState === "available" ? (
                <MyoxusText
                  typographySlot="caption"
                  tone="secondary"
                  data-testid="chat-semantic-search-active"
                >
                  {t[
                    "com.myoxus.ai.chat-panel.search-status-semantic-active"
                  ]()}
                </MyoxusText>
              ) : props.semanticSearchState === "unconfigured" ? (
                <MyoxusText typographySlot="caption" tone="secondary">
                  {t[
                    "com.myoxus.ai.chat-panel.search-status-semantic-unconfigured"
                  ]()}
                </MyoxusText>
              ) : props.semanticSearchState === "processing" ? (
                <MyoxusText typographySlot="caption" tone="secondary">
                  {t[
                    "com.myoxus.ai.chat-panel.search-status-semantic-processing"
                  ]()}
                </MyoxusText>
              ) : props.semanticSearchState === "unavailable" ? (
                <MyoxusText typographySlot="caption" tone="secondary">
                  {t[
                    "com.myoxus.ai.chat-panel.search-status-semantic-unavailable"
                  ]()}
                </MyoxusText>
              ) : null}
            </Stack>
          ) : null}
        </Stack>
      </PopoverContent>
    </Popover>
  );
}
