// SPDX-License-Identifier: AGPL-3.0-or-later
import { useI18n } from "@myoxus/i18n";
import type { MountReactPortal } from "@myoxus/core/editor/portal";
import {
  ChevronDownIcon,
  ChevronUpIcon,
  PaletteIcon,
} from "@myoxus/icons/react";
import { cssVar } from "@myoxus/theme";
import {
  Box,
  Button,
  ColorSwatch,
  Divider,
  Group,
  IconEditor,
  IconRenderer,
  IconButton,
  InlineContentTrigger,
  MyoxusSegmentedControl,
  MyoxusText,
  MyoxusTextInput,
  Popover,
  PopoverTarget,
  PopoverContent,
  SimpleGrid,
  Stack,
  Switch,
  Tooltip,
} from "@myoxus/ui-facade";
import {
  CalloutTitleHostExtension,
  type CalloutTitleHostProps,
} from "@virgultum/editor/blocks/callout";
import { useEffect, useRef, useState, type ReactNode } from "react";
import {
  type CalloutAppearance,
  type CalloutBlockModel,
  calloutPresentation,
} from "@virgultum/core/models";
import type { IconData } from "@virgultum/core/services";
import type { ReadonlySignal } from "@preact/signals-core";
import { useSignalValue } from "../../../modules/doc-info/utils";
import { calloutSurface } from "@virgultum/content/callout-layout";
import { restorePageRange } from "../../virgultum/doc-editor/plain-page-input";

const PRIMARY_CALLOUT_PRESETS = [
  "note",
  "info",
  "tip",
  "warning",
  "danger",
  "success",
] as const;

const SECONDARY_CALLOUT_PRESETS = [
  "question",
  "todo",
  "abstract",
  "failure",
  "bug",
  "example",
  "quote",
] as const;

type CalloutPresetKey =
  | (typeof PRIMARY_CALLOUT_PRESETS)[number]
  | (typeof SECONDARY_CALLOUT_PRESETS)[number];

const CALLOUT_PRESET_KEY_SET: ReadonlySet<string> = new Set([
  ...PRIMARY_CALLOUT_PRESETS,
  ...SECONDARY_CALLOUT_PRESETS,
]);

const CALLOUT_BACKGROUND_COLORS = [
  {
    name: "grey",
    background: "var(--myoxus-tag-gray)",
    emphasis: "var(--myoxus-text-highlight-foreground-grey)",
  },
  {
    name: "red",
    background: "var(--myoxus-text-highlight-red)",
    emphasis: "var(--myoxus-text-highlight-foreground-red)",
  },
  {
    name: "orange",
    background: "var(--myoxus-text-highlight-orange)",
    emphasis: "var(--myoxus-text-highlight-foreground-orange)",
  },
  {
    name: "yellow",
    background: "var(--myoxus-text-highlight-yellow)",
    emphasis: "var(--myoxus-text-highlight-foreground-yellow)",
  },
  {
    name: "green",
    background: "var(--myoxus-text-highlight-green)",
    emphasis: "var(--myoxus-text-highlight-foreground-green)",
  },
  {
    name: "teal",
    background: "var(--myoxus-text-highlight-teal)",
    emphasis: "var(--myoxus-text-highlight-foreground-teal)",
  },
  {
    name: "blue",
    background: "var(--myoxus-text-highlight-blue)",
    emphasis: "var(--myoxus-text-highlight-foreground-blue)",
  },
  {
    name: "purple",
    background: "var(--myoxus-text-highlight-purple)",
    emphasis: "var(--myoxus-text-highlight-foreground-purple)",
  },
] as const;

function resolveCalloutPresetLabel(
  t: ReturnType<typeof useI18n>,
  type: string,
): string {
  const normalized = type.toLowerCase();
  if (normalized === "note") {
    return t["com.myoxus.editor.callout.note"]();
  }
  if (CALLOUT_PRESET_KEY_SET.has(normalized)) {
    const full =
      t[`com.myoxus.editor.callout.preset.${normalized as CalloutPresetKey}`]();
    const separatorIndex = full.indexOf(": ");
    return separatorIndex >= 0 ? full.slice(separatorIndex + 2) : full;
  }
  return type;
}

function calloutBackgroundSwatch(name: string): {
  background: string;
  emphasis: string;
} {
  return (
    CALLOUT_BACKGROUND_COLORS.find((entry) => entry.name === name) ??
    CALLOUT_BACKGROUND_COLORS[0]
  );
}

export function PageCallout({
  model,
  readonly,
  children,
}: {
  model: CalloutBlockModel;
  readonly: boolean;
  children: ReactNode;
}) {
  const el = useRef<HTMLDivElement>(null);
  const {
    type,
    title,
    foldable = false,
    defaultOpen = true,
    icon,
    backgroundColorName: rawBackgroundColorName,
  } = model.props;
  const [view, setView] = useState<{ policy: string; open: boolean }>();
  const policy = `${foldable}:${defaultOpen}`;
  const expanded =
    !foldable || (view?.policy === policy ? view.open : defaultOpen);
  useEffect(() => {
    const node = el.current;
    if (!node || !foldable) return;
    const onExpand = () => setView({ policy, open: true });
    node.addEventListener("myoxus:find-expand", onExpand);
    return () => node.removeEventListener("myoxus:find-expand", onExpand);
  }, [foldable, policy]);
  const writable = () =>
    !readonly &&
    !model.store.readonly &&
    model.store.getModelById(model.id) === model &&
    !model.props.textProtection;
  const { appearance, style } = calloutSurface(model);
  const backgroundColorName =
    !rawBackgroundColorName || rawBackgroundColorName === "default"
      ? "grey"
      : rawBackgroundColorName;
  return (
    <div
      ref={el}
      data-page-callout-readonly={readonly || undefined}
      data-page-callout={model.id}
      data-block-id={model.id}
      data-callout-appearance={appearance}
      data-callout-titled={type ? "true" : undefined}
      style={style}
    >
      <div
        hidden={readonly && !icon}
        data-callout-icon=""
        contentEditable={false}
        data-block-id={model.id}
      >
        {readonly ? (
          <IconRenderer data={icon} size={20} />
        ) : (
          <IconEditor
            icon={icon}
            closeAfterSelect
            triggerVariant="plain"
            onIconChange={(next) => {
              if (writable()) {
                model.store.captureSync();
                model.store.updateBlock(model, () => {
                  model.props.icon = next;
                });
                model.store.captureSync();
              }
            }}
          />
        )}
      </div>
      <div data-callout-content="">
        {type && (
          <div
            contentEditable={false}
            data-block-id={model.id}
            data-callout-title=""
          >
            <CalloutTitle
              type={type}
              appearance={appearance}
              backgroundColorName={backgroundColorName}
              title={title?.toString() ?? ""}
              readonly={readonly}
              foldable={foldable}
              defaultOpen={defaultOpen}
              expanded={expanded}
              toggle={() => setView({ policy, open: !expanded })}
              apply={(value, base) =>
                writable() && model.applyTitle(value, base)
              }
              applySettings={(value) =>
                writable() &&
                model.applySettings(value, {
                  type,
                  foldable,
                  defaultOpen,
                  appearance,
                  backgroundColorName,
                })
              }
              focusEditor={() => {
                if (!writable()) return;
                setView({ policy, open: true });
                requestAnimationFrame(() => {
                  const field = el.current?.querySelector<HTMLElement>(
                      "[data-callout-body] [data-page-text]",
                    ),
                    root = el.current?.closest<HTMLElement>(
                      "[data-page-renderer]",
                    );
                  if (!field || !root || !writable()) return;
                  const id = field.dataset.pageText!,
                    p = {
                      id,
                      offset: model.store.getModelById(id)?.text?.length ?? 0,
                    };
                  root
                    .querySelector<HTMLElement>("[data-page-body]")
                    ?.focus({ preventScroll: true });
                  restorePageRange(root, { anchor: p, focus: p });
                });
              }}
            />
          </div>
        )}
        <div data-callout-body="" hidden={!expanded}>
          {children}
        </div>
      </div>
    </div>
  );
}

export function CalloutTitle({
  title,
  readonly,
  apply,
  focusEditor,
  type = "note",
  appearance = "soft",
  backgroundColorName = "grey",
  foldable = false,
  defaultOpen = true,
  expanded = true,
  toggle,
  applySettings,
}: CalloutTitleHostProps) {
  const t = useI18n();
  const [draft, setDraft] = useState(title);
  const [base, setBase] = useState(title);
  const [editing, setEditing] = useState(false);
  const cancelled = useRef(false);
  const [typeDraft, setTypeDraft] = useState(type);
  const typeCancelled = useRef(false);
  const [settingsOpened, setSettingsOpened] = useState(false);
  const normalizedType = type.toLowerCase();
  const isSecondaryType = (
    SECONDARY_CALLOUT_PRESETS as readonly string[]
  ).includes(normalizedType);
  const isCustomType = !CALLOUT_PRESET_KEY_SET.has(normalizedType);
  const [moreTypesOpen, setMoreTypesOpen] = useState(
    isSecondaryType || isCustomType,
  );
  useEffect(() => {
    setTypeDraft(type);
    const nextNormalized = type.toLowerCase();
    if (
      (SECONDARY_CALLOUT_PRESETS as readonly string[]).includes(
        nextNormalized,
      ) ||
      !CALLOUT_PRESET_KEY_SET.has(nextNormalized)
    ) {
      setMoreTypesOpen(true);
    }
  }, [type]);
  useEffect(() => {
    if (!editing || readonly) {
      setDraft(title);
      setBase(title);
    }
  }, [title, editing, readonly]);
  const label = resolveCalloutPresetLabel(t, type);
  const titleDisplay = (
    <MyoxusText typographySlot="heading-small">{title || label}</MyoxusText>
  );
  const titleControl = readonly ? (
    titleDisplay
  ) : !editing ? (
    <InlineContentTrigger
      aria-label={label}
      onClick={(event) => {
        event.stopPropagation();
        setEditing(true);
      }}
      onKeyDown={(event) => event.stopPropagation()}
    >
      {titleDisplay}
    </InlineContentTrigger>
  ) : (
    <MyoxusTextInput
      autoFocus
      noBorder
      block
      aria-label={label}
      placeholder={label}
      value={draft}
      onChange={setDraft}
      onFocus={() => {
        cancelled.current = false;
        setBase(title);
        setDraft(title);
        setEditing(true);
      }}
      onBlur={() => {
        if (!cancelled.current) apply(draft, base);
        setEditing(false);
      }}
      onPaste={(event) => event.stopPropagation()}
      onInput={(event) => event.stopPropagation()}
      onKeyDown={(event) => {
        event.stopPropagation();
        if (event.nativeEvent.isComposing) return;
        if (event.key === "Escape") {
          cancelled.current = true;
          setDraft(title);
          setEditing(false);
          event.currentTarget.blur();
          focusEditor();
        }
        if (event.key === "Enter") {
          event.preventDefault();
          event.currentTarget.blur();
          focusEditor();
        }
      }}
    />
  );

  const renderPresetTile = (preset: CalloutPresetKey) => {
    const selected = normalizedType === preset;
    const presetPresentation = calloutPresentation(preset);
    const swatch = calloutBackgroundSwatch(presetPresentation.background);
    const presetLabel = resolveCalloutPresetLabel(t, preset);
    return (
      <Button
        key={preset}
        block
        size="compact"
        variant="custom"
        justifyContent="flex-start"
        aria-pressed={selected}
        data-testid={`callout-preset-${preset}`}
        data-myoxus-ui-role="callout-preset-option"
        onClick={() => {
          typeCancelled.current = false;
          applySettings?.({
            type: preset,
            foldable,
            defaultOpen,
            appearance,
          });
        }}
        style={{
          background: selected ? swatch.background : "transparent",
          border: `calc(var(--mantine-scale) * 1px) solid ${
            selected ? swatch.emphasis : cssVar("borderColor")
          }`,
          color: cssVar("textPrimaryColor"),
          fontWeight: selected ? 600 : 400,
          paddingInline: "var(--mantine-spacing-xs)",
        }}
      >
        <Group gap="xs" wrap="nowrap" style={{ minWidth: 0 }}>
          <span aria-hidden="true" style={{ flexShrink: 0, lineHeight: 1 }}>
            {presetPresentation.icon}
          </span>
          <MyoxusText
            component="span"
            truncate
            typographySlot="body-small"
            style={{ fontWeight: "inherit" }}
          >
            {presetLabel}
          </MyoxusText>
        </Group>
      </Button>
    );
  };

  const showSettings = !readonly && Boolean(applySettings);
  if (!foldable && !showSettings) return titleControl;
  return (
    <Group wrap="nowrap" align="center" justify="space-between" gap="xs">
      <Box flex={1} miw={0}>
        {titleControl}
      </Box>
      <Group wrap="nowrap" align="center" gap="2xs">
        {foldable && (
          <IconButton
            aria-label={expanded ? t["Collapse"]() : t["Expand"]()}
            aria-expanded={expanded}
            onClick={toggle}
          >
            {expanded ? <ChevronUpIcon /> : <ChevronDownIcon />}
          </IconButton>
        )}
        {showSettings && applySettings && (
          <Popover
            opened={settingsOpened}
            onChange={setSettingsOpened}
            position="bottom-end"
            fitViewport
            closeOnEscape={false}
            trapFocus
            returnFocus
          >
            <PopoverTarget>
              <IconButton
                aria-label={t["com.myoxus.settingSidebar.title"]()}
                data-testid="callout-settings-trigger"
                tooltip={t["com.myoxus.editor.callout.change-appearance"]()}
                tooltipOptions={{
                  opened: settingsOpened ? false : undefined,
                }}
                variant={settingsOpened ? "secondary" : "plain"}
                onClick={() => setSettingsOpened(!settingsOpened)}
              >
                <PaletteIcon />
              </IconButton>
            </PopoverTarget>
            <PopoverContent
              data-testid="callout-settings-popover"
              style={{
                width: "min(20.5rem, calc(100vw - 2rem))",
                maxHeight:
                  "var(--myoxus-popover-available-height, calc(100dvh - 2rem))",
                overflowY: "auto",
              }}
              onKeyDown={(event) => {
                event.stopPropagation();
                if (event.key === "Escape" && !event.nativeEvent.isComposing) {
                  event.preventDefault();
                  // Cancel before Mantine returns focus and blurs the type field.
                  typeCancelled.current = true;
                  setTypeDraft(type);
                  setSettingsOpened(false);
                }
              }}
            >
              <Stack
                gap="sm"
                onKeyDown={(event) => {
                  if (event.key !== "Escape" || event.nativeEvent.isComposing)
                    event.stopPropagation();
                }}
                onPaste={(event) => event.stopPropagation()}
                onInput={(event) => event.stopPropagation()}
              >
                <Stack gap="xs">
                  <MyoxusText tone="secondary" typographySlot="label-compact">
                    {t["com.myoxus.editor.callout.type"]()}
                  </MyoxusText>
                  <SimpleGrid cols={2} spacing="xs">
                    {PRIMARY_CALLOUT_PRESETS.map(renderPresetTile)}
                  </SimpleGrid>
                  <Button
                    variant="plain"
                    size="compact"
                    justifyContent="space-between"
                    block
                    aria-expanded={moreTypesOpen}
                    data-testid="callout-more-types-toggle"
                    style={{ paddingInline: "var(--mantine-spacing-xs)" }}
                    suffix={
                      moreTypesOpen ? <ChevronUpIcon /> : <ChevronDownIcon />
                    }
                    onClick={() => setMoreTypesOpen((open) => !open)}
                  >
                    {t["com.myoxus.editor.callout.more"]()}
                  </Button>
                  {moreTypesOpen && (
                    <Stack gap="xs">
                      <SimpleGrid cols={2} spacing="xs">
                        {SECONDARY_CALLOUT_PRESETS.map(renderPresetTile)}
                      </SimpleGrid>
                      <MyoxusTextInput
                        label={t["com.myoxus.editor.frame.custom"]()}
                        aria-label={t["com.myoxus.editor.callout.type"]()}
                        value={typeDraft}
                        onChange={(value) => {
                          typeCancelled.current = false;
                          setTypeDraft(value);
                        }}
                        onFocus={() => {
                          typeCancelled.current = false;
                        }}
                        error={!/^[a-zA-Z][a-zA-Z0-9_-]*$/.test(typeDraft)}
                        onKeyDown={(event) => {
                          if (event.nativeEvent.isComposing) return;
                          if (event.key === "Enter") {
                            event.preventDefault();
                            event.currentTarget.blur();
                          }
                          if (event.key === "Escape") {
                            typeCancelled.current = true;
                            setTypeDraft(type);
                          }
                        }}
                        onBlur={() => {
                          if (
                            typeCancelled.current ||
                            !applySettings({
                              type: typeDraft,
                              foldable,
                              defaultOpen,
                              appearance,
                            })
                          )
                            setTypeDraft(type);
                        }}
                      />
                    </Stack>
                  )}
                </Stack>

                <Divider />

                <Stack gap="xs">
                  <MyoxusText tone="secondary" typographySlot="label-compact">
                    {t["com.myoxus.editor.callout.appearance"]()}
                  </MyoxusText>
                  <MyoxusSegmentedControl
                    aria-label={t["com.myoxus.editor.callout.appearance"]()}
                    testId="callout-appearance-control"
                    layout="fluid"
                    size="xs"
                    value={appearance}
                    onChange={(next) => {
                      applySettings({
                        type,
                        foldable,
                        defaultOpen,
                        appearance: next as CalloutAppearance,
                        backgroundColorName,
                      });
                    }}
                    data={[
                      {
                        value: "soft",
                        label: t["com.myoxus.editor.callout.appearance.soft"](),
                        testId: "callout-appearance-soft",
                      },
                      {
                        value: "accent",
                        label:
                          t["com.myoxus.editor.callout.appearance.accent"](),
                        testId: "callout-appearance-accent",
                      },
                      {
                        value: "outline",
                        label:
                          t["com.myoxus.editor.callout.appearance.outline"](),
                        testId: "callout-appearance-outline",
                      },
                    ]}
                  />
                </Stack>

                <Stack gap="xs">
                  <MyoxusText tone="secondary" typographySlot="label-compact">
                    {t["com.myoxus.editor.callout.background-title"]()}
                  </MyoxusText>
                  <Group gap="xs" wrap="wrap">
                    {CALLOUT_BACKGROUND_COLORS.map((swatch) => {
                      const selected = backgroundColorName === swatch.name;
                      const swatchLabel =
                        swatch.name === "grey"
                          ? t["com.myoxus.editor.callout.background.default"]()
                          : t[
                              `com.myoxus.editor.callout.background.${swatch.name}`
                            ]();
                      return (
                        <Tooltip key={swatch.name} content={swatchLabel}>
                          <button
                            type="button"
                            aria-label={swatchLabel}
                            aria-pressed={selected}
                            data-testid={`callout-bg-${swatch.name}`}
                            data-myoxus-ui-role="callout-background-swatch"
                            onClick={() => {
                              applySettings({
                                type,
                                foldable,
                                defaultOpen,
                                appearance,
                                backgroundColorName: swatch.name,
                              });
                            }}
                            style={{
                              alignItems: "center",
                              background: "transparent",
                              border: "none",
                              borderRadius: "var(--mantine-radius-xl)",
                              cursor: "pointer",
                              display: "inline-flex",
                              justifyContent: "center",
                              outline: selected
                                ? `0.125rem solid ${cssVar("primaryColor")}`
                                : "none",
                              outlineOffset: "0.0625rem",
                              padding: "var(--mantine-spacing-2xs)",
                            }}
                          >
                            <ColorSwatch
                              color={swatch.background}
                              outlineColor={swatch.emphasis}
                              shape="circle"
                              size="1.25rem"
                            />
                          </button>
                        </Tooltip>
                      );
                    })}
                  </Group>
                </Stack>

                <Divider />

                <Stack gap="xs">
                  <Switch
                    checked={foldable}
                    onChange={(value) =>
                      applySettings({
                        type,
                        foldable: value,
                        defaultOpen,
                        appearance,
                        backgroundColorName,
                      })
                    }
                  >
                    {t["com.myoxus.editor.callout.foldable"]()}
                  </Switch>
                  {foldable && (
                    <Switch
                      checked={defaultOpen}
                      onChange={(value) =>
                        applySettings({
                          type,
                          foldable,
                          defaultOpen: value,
                          appearance,
                          backgroundColorName,
                        })
                      }
                    >
                      {t["com.myoxus.editor.callout.default-open"]()}
                    </Switch>
                  )}
                </Stack>
              </Stack>
            </PopoverContent>
          </Popover>
        )}
      </Group>
    </Group>
  );
}
function BoundTitle({
  state,
}: {
  state: ReadonlySignal<CalloutTitleHostProps>;
}) {
  return <CalloutTitle {...useSignalValue(state)} />;
}
function BoundIcon({ state }: { state: ReadonlySignal<IconData | undefined> }) {
  return <IconRenderer data={useSignalValue(state)} size={20} />;
}
export function patchCalloutTitleHost(mountPortal: MountReactPortal) {
  return CalloutTitleHostExtension({
    mountTitle: (anchor, state) =>
      mountPortal(anchor, <BoundTitle state={state} />),
    mountIcon: (anchor, state) =>
      mountPortal(anchor, <BoundIcon state={state} />),
  });
}
