import {
  formatBindingTokens,
  keyboardEventToBinding,
  type KeymapPreset,
  MyoxusCommandRegistry,
} from "@myoxus/core/commands";
import { fuzzyMatchText } from "@myoxus/core/utils/fuzzy-match";
import { useI18n } from "@myoxus/i18n";
import { CloseIcon, ResetIcon } from "@myoxus/icons/react";
import { useLiveData } from "@myoxus/infra";
import { useEffect, useMemo, useState } from "react";

import {
  type ShortcutsInfo,
  useEdgelessShortcuts,
  useGeneralShortcuts,
  useMarkdownShortcuts,
  usePageShortcuts,
} from "../../../../../components/hooks/myoxus/use-shortcuts";
import {
  Badge,
  BadgeList,
  BadgeListItem,
  Box,
  Button,
  Group,
  IconButton,
  Kbd,
  MyoxusSegmentedControl,
  MyoxusText,
  SearchInput,
  SettingHeader,
  SettingRow,
  SettingsListItemTitle,
  SettingWrapper,
  SurfaceList,
  SurfaceListItem,
  SurfaceListItemMain,
} from "../../primitives";

const ShortcutGroupSection = ({ group }: { group: ShortcutsInfo }) => (
  <SettingWrapper title={group.title}>
    <SurfaceList label={group.title} data-testid="keyboard-shortcut-list">
      {Object.entries(group.shortcuts).map(([actionLabel, keys]) => (
        <SurfaceListItem
          key={actionLabel}
          component="li"
          alignItems="center"
          appearance="row"
          density="compact"
          justifyContent="space-between"
          layout="row"
        >
          <SurfaceListItemMain grow compact>
            <SettingsListItemTitle>{actionLabel}</SettingsListItemTitle>
          </SurfaceListItemMain>
          <BadgeList>
            {keys.map((keyCombo) => (
              <BadgeListItem key={keyCombo}>
                <Badge>{keyCombo}</Badge>
              </BadgeListItem>
            ))}
          </BadgeList>
        </SurfaceListItem>
      ))}
    </SurfaceList>
  </SettingWrapper>
);

function CustomizableHotkeysSection() {
  const t = useI18n();
  const revision = useLiveData(MyoxusCommandRegistry.revision$);
  const preset = useLiveData(MyoxusCommandRegistry.preset$);
  const overrides = useLiveData(MyoxusCommandRegistry.overrides$);
  const [filterQuery, setFilterQuery] = useState("");
  const [recordingId, setRecordingId] = useState<string | null>(null);

  useEffect(() => {
    if (!recordingId) return;
    const handleKeyDown = (event: KeyboardEvent) => {
      event.preventDefault();
      event.stopPropagation();
      event.stopImmediatePropagation();
      if (event.key === "Escape") {
        setRecordingId(null);
        return;
      }
      const nextBinding = keyboardEventToBinding(event);
      if (nextBinding) {
        MyoxusCommandRegistry.setOverride(recordingId, nextBinding);
        setRecordingId(null);
      }
    };
    window.addEventListener("keydown", handleKeyDown, true);
    return () => window.removeEventListener("keydown", handleKeyDown, true);
  }, [recordingId]);

  const commands = useMemo(() => {
    void revision;
    const all = MyoxusCommandRegistry.getAll().filter((cmd) =>
      Boolean(cmd.label.title?.trim()),
    );
    const sorted = [...all].sort((a, b) => {
      const aBound = a.keyBinding?.binding ? 0 : 1;
      const bBound = b.keyBinding?.binding ? 0 : 1;
      return aBound - bBound || a.label.title.localeCompare(b.label.title);
    });
    const trimmed = filterQuery.trim();
    if (!trimmed) return sorted;
    return sorted
      .map((cmd) => ({
        cmd,
        match: fuzzyMatchText(cmd.label.title, trimmed),
      }))
      .filter((entry) => entry.match.matched)
      .sort((a, b) => b.match.score - a.match.score)
      .map((entry) => entry.cmd);
  }, [filterQuery, revision]);

  const conflicts = useMemo(() => {
    void revision;
    return MyoxusCommandRegistry.getConflicts();
  }, [revision]);

  const presetData = useMemo(
    () => [
      {
        value: "default",
        label: t["com.myoxus.keyboardShortcuts.preset.default"](),
      },
      {
        value: "obsidian",
        label: t["com.myoxus.keyboardShortcuts.preset.obsidian"](),
      },
    ],
    [t],
  );

  const hasAnyOverrides = Object.keys(overrides).length > 0;

  return (
    <>
      <SettingWrapper>
        <SettingRow
          name={t["com.myoxus.keyboardShortcuts.preset.title"]()}
          desc={t["com.myoxus.keyboardShortcuts.preset.description"]()}
          spreadCol={false}
        >
          <MyoxusSegmentedControl
            layout="inline"
            data={presetData}
            value={preset}
            onChange={(next) => {
              if (next === "default" || next === "obsidian") {
                MyoxusCommandRegistry.setPreset(next as KeymapPreset);
              }
            }}
            testId="keymap-preset-control"
          />
        </SettingRow>
      </SettingWrapper>

      {commands.length > 0 || filterQuery.trim() ? (
        <SettingWrapper
          title={t["com.myoxus.keyboardShortcuts.custom.title"]()}
        >
          <Group justify="space-between" wrap="nowrap" mb="xs">
            <Box miw={0} flex={1}>
              <SearchInput
                block
                clearable
                value={filterQuery}
                onChange={setFilterQuery}
                placeholder={t["com.myoxus.keyboardShortcuts.custom.search"]()}
                aria-label={t["com.myoxus.keyboardShortcuts.custom.search"]()}
                data-testid="hotkeys-filter-input"
              />
            </Box>
            {hasAnyOverrides ? (
              <Button
                variant="secondary"
                size="compact"
                onClick={() => MyoxusCommandRegistry.resetAllOverrides()}
                data-testid="hotkeys-reset-all"
              >
                {t["com.myoxus.keyboardShortcuts.custom.reset-all"]()}
              </Button>
            ) : null}
          </Group>

          <SurfaceList
            label={t["com.myoxus.keyboardShortcuts.custom.title"]()}
            data-testid="customizable-hotkeys-list"
          >
            {commands.map((cmd) => {
              const effectiveBinding = cmd.keyBinding?.binding;
              const isRecording = recordingId === cmd.id;
              const hasOverride = MyoxusCommandRegistry.hasCustomOverride(
                cmd.id,
              );
              const hasConflict = conflicts.has(cmd.id);
              const tokens = effectiveBinding
                ? formatBindingTokens(effectiveBinding)
                : [];

              return (
                <SurfaceListItem
                  key={cmd.id}
                  component="li"
                  alignItems="center"
                  appearance="row"
                  density="compact"
                  justifyContent="space-between"
                  layout="row"
                  data-testid={`hotkey-row-${cmd.id}`}
                >
                  <SurfaceListItemMain grow compact>
                    <Group wrap="nowrap">
                      <SettingsListItemTitle>
                        {cmd.label.title}
                      </SettingsListItemTitle>
                      {hasConflict ? (
                        <Badge
                          tone="warning"
                          data-testid={`hotkey-conflict-${cmd.id}`}
                        >
                          {t["com.myoxus.keyboardShortcuts.custom.conflict"]()}
                        </Badge>
                      ) : null}
                    </Group>
                  </SurfaceListItemMain>

                  <Group wrap="nowrap">
                    {isRecording ? (
                      <Button
                        variant="primary"
                        size="compact"
                        onClick={() => setRecordingId(null)}
                        data-testid={`hotkey-recording-${cmd.id}`}
                      >
                        {t["com.myoxus.keyboardShortcuts.custom.record"]()}
                      </Button>
                    ) : (
                      <Button
                        variant="secondary"
                        size="compact"
                        aria-label={`${t["com.myoxus.keyboardShortcuts.custom.set"]()}: ${cmd.label.title}`}
                        onClick={() => setRecordingId(cmd.id)}
                        data-testid={`hotkey-record-${cmd.id}`}
                      >
                        {tokens.length > 0 ? (
                          <Group wrap="nowrap">
                            {tokens.map((token, idx) => (
                              <Kbd key={`${token}-${idx}`} size="xs">
                                {token}
                              </Kbd>
                            ))}
                          </Group>
                        ) : (
                          <MyoxusText tone="secondary" typographySlot="caption">
                            {t[
                              "com.myoxus.keyboardShortcuts.custom.unassigned"
                            ]()}
                          </MyoxusText>
                        )}
                      </Button>
                    )}

                    {effectiveBinding && !isRecording ? (
                      <IconButton
                        size="sm"
                        icon={<CloseIcon />}
                        aria-label={t[
                          "com.myoxus.keyboardShortcuts.custom.clear-one"
                        ]()}
                        tooltip={t[
                          "com.myoxus.keyboardShortcuts.custom.clear-one"
                        ]()}
                        onClick={() =>
                          MyoxusCommandRegistry.setOverride(cmd.id, null)
                        }
                        data-testid={`hotkey-clear-${cmd.id}`}
                      />
                    ) : null}

                    {hasOverride && !isRecording ? (
                      <IconButton
                        size="sm"
                        icon={<ResetIcon />}
                        aria-label={t[
                          "com.myoxus.keyboardShortcuts.custom.reset-one"
                        ]()}
                        tooltip={t[
                          "com.myoxus.keyboardShortcuts.custom.reset-one"
                        ]()}
                        onClick={() =>
                          MyoxusCommandRegistry.resetOverride(cmd.id)
                        }
                        data-testid={`hotkey-reset-${cmd.id}`}
                      />
                    ) : null}
                  </Group>
                </SurfaceListItem>
              );
            })}
          </SurfaceList>
        </SettingWrapper>
      ) : null}
    </>
  );
}

export const Shortcuts = () => {
  const t = useI18n();
  const general = useGeneralShortcuts();
  const page = usePageShortcuts();
  const edgeless = useEdgelessShortcuts();
  const markdown = useMarkdownShortcuts();

  return (
    <>
      <SettingHeader
        title={t["com.myoxus.keyboardShortcuts.title"]()}
        subtitle={t["com.myoxus.keyboardShortcuts.subtitle"]()}
        data-testid="keyboard-shortcuts-title"
      />
      <CustomizableHotkeysSection />
      <ShortcutGroupSection group={general} />
      <ShortcutGroupSection group={page} />
      <ShortcutGroupSection group={edgeless} />
      <ShortcutGroupSection group={markdown} />
    </>
  );
};
