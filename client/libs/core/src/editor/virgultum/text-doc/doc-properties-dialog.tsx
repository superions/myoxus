// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

import { DocsService } from "@myoxus/core/modules/doc";
import { useI18n } from "@myoxus/i18n";
import { DeleteIcon, PlusIcon } from "@myoxus/icons/react";
import { useLiveData, useServiceOptional } from "@myoxus/infra";
import {
  Badge,
  Box,
  Button,
  Checkbox,
  Divider,
  Group,
  IconButton,
  Input,
  Modal,
  MyoxusText,
  Select,
  SettingsNotice,
  Stack,
} from "@myoxus/ui-facade";
import {
  ensureTextDocRoot,
  getTextDocMeta,
  toPlainObject,
  type TextDocSession,
} from "@virgultum/content/text-doc";
import { useCallback, useEffect, useMemo, useRef, useState } from "react";

/**
 * Mirrors `craft_wordmodel::settings::CustomProp` (`#[serde(rename_all = "camelCase")]`).
 */
interface TextDocCustomPropRecord {
  readonly name: string;
  readonly kind: string;
  readonly value: string;
  readonly linkTarget?: string;
  readonly odfUserField?: boolean;
}

type EditableCustomPropKind = "lpwstr" | "i4" | "r8" | "bool" | "filetime";

interface PropertiesSnapshot {
  readonly title: string;
  readonly subject: string;
  readonly creator: string;
  readonly keywords: string;
  readonly description: string;
  readonly category: string;
  readonly removePersonalInfo: boolean;
  readonly removeDateTime: boolean;
  readonly customPropsJson: string;
}

const EDITABLE_KINDS = new Set<string>([
  "lpwstr",
  "i4",
  "r8",
  "bool",
  "filetime",
]);
const MAX_TITLE_CHARS = 256;
const ISO_FILETIME_RE = /^\d{4}-\d{2}-\d{2}T\d{2}:\d{2}:\d{2}(?:\.\d{1,7})?Z$/;

export interface TextDocPropertiesDialogProps {
  readonly open: boolean;
  readonly onOpenChange: (open: boolean) => void;
  readonly session: TextDocSession;
  readonly docId?: string;
  readonly readonly: boolean;
  readonly onRestoreEditorFocus?: () => void;
}

function isPreservedCustomProp(prop: TextDocCustomPropRecord): boolean {
  return (
    !EDITABLE_KINDS.has(prop.kind) ||
    Boolean(prop.linkTarget) ||
    Boolean(prop.odfUserField)
  );
}

function normalizeBoolPropValue(raw: string): "true" | "false" | null {
  const lower = raw.trim().toLowerCase();
  if (lower === "true" || lower === "1") return "true";
  if (lower === "false" || lower === "0") return "false";
  return null;
}

/**
 * Normalize a user-entered date/time string into ECMA-376 §22.4.2.12
 * `<vt:filetime>` UTC ISO-8601 (`YYYY-MM-DDTHH:MM:SSZ`), or `null` if invalid.
 */
function normalizeFiletimeValue(raw: string): string | null {
  const trimmed = raw.trim();
  if (!trimmed) return null;
  if (ISO_FILETIME_RE.test(trimmed)) return trimmed;
  if (!/[-/]/.test(trimmed)) return null;
  const parsedMs = Date.parse(trimmed);
  if (Number.isNaN(parsedMs)) return null;
  const formatted = new Date(parsedMs).toISOString().replace(/\.\d{3}Z$/, "Z");
  return ISO_FILETIME_RE.test(formatted) ? formatted : null;
}

function normalizeCustomPropValue(
  kind: EditableCustomPropKind,
  value: string,
): string | null {
  const trimmed = value.trim();
  if (kind === "i4") {
    if (!/^-?\d+$/.test(trimmed)) return null;
    const n = Number(trimmed);
    if (!Number.isSafeInteger(n) || n < -2_147_483_648 || n > 2_147_483_647) {
      return null;
    }
    return String(n);
  }
  if (kind === "r8") {
    const normalized = trimmed.replace(",", ".");
    if (!/^-?\d+(?:\.\d+)?$/.test(normalized)) return null;
    const n = Number(normalized);
    return Number.isFinite(n) ? normalized : null;
  }
  if (kind === "bool") {
    return normalizeBoolPropValue(trimmed);
  }
  if (kind === "filetime") {
    return normalizeFiletimeValue(trimmed);
  }
  return trimmed;
}

function readCustomPropsList(raw: unknown): TextDocCustomPropRecord[] {
  if (!Array.isArray(raw)) return [];
  const out: TextDocCustomPropRecord[] = [];
  for (const item of raw) {
    const obj = toPlainObject(item);
    if (!obj || typeof obj.name !== "string") continue;
    const kind = typeof obj.kind === "string" && obj.kind ? obj.kind : "lpwstr";
    const rawValue = typeof obj.value === "string" ? obj.value : "";
    const normalizedValue =
      kind === "bool" && !obj.linkTarget && !obj.odfUserField
        ? (normalizeBoolPropValue(rawValue) ?? rawValue)
        : rawValue;
    const record: TextDocCustomPropRecord = {
      name: obj.name,
      kind,
      value: normalizedValue,
      ...(typeof obj.linkTarget === "string" && obj.linkTarget
        ? { linkTarget: obj.linkTarget }
        : {}),
      ...(obj.odfUserField === true ? { odfUserField: true } : {}),
    };
    out.push(record);
  }
  return out;
}

/**
 * Unified Word Document Properties dialog (`WD-07c`):
 * - Title edits `docs.title` directly via `DocsService.changeDocTitle` ->
 *   `renameTextDoc` (single source of truth without dirtying Yjs on a
 *   Title-only rename).
 * - `CoreProps` (`subject`, `creator`, `keywords`, `description`, `category`)
 *   and `CustomProp` key/type/value pairs sync via `meta.coreProps` /
 *   `meta.customProps` (preserving imported `raw` / `linkTarget` /
 *   `odfUserField` properties untouched).
 * - Displays and toggles `removePersonalInfo` / `removeDateTime` privacy flags
 *   in `meta.settings` with an explicit warning notice when active.
 */
export function TextDocPropertiesDialog({
  open,
  onOpenChange,
  session,
  docId,
  readonly,
  onRestoreEditorFocus,
}: TextDocPropertiesDialogProps) {
  const t = useI18n();
  const docsService = useServiceOptional(DocsService);
  const docRecord = useLiveData(
    useMemo(
      () => (docsService && docId ? docsService.list.doc$(docId) : null),
      [docId, docsService],
    ),
  );
  const liveDocTitle = useLiveData(docRecord?.title$ ?? null);
  const liveTitleRef = useRef<string | null>(liveDocTitle ?? null);
  liveTitleRef.current = liveDocTitle ?? null;

  const wasOpenRef = useRef(false);
  const initialRef = useRef<PropertiesSnapshot | null>(null);
  const disabled = readonly || session.readonly;

  const [title, setTitle] = useState("");
  const [subject, setSubject] = useState("");
  const [creator, setCreator] = useState("");
  const [keywords, setKeywords] = useState("");
  const [description, setDescription] = useState("");
  const [category, setCategory] = useState("");
  const [removePersonalInfo, setRemovePersonalInfo] = useState(false);
  const [removeDateTime, setRemoveDateTime] = useState(false);
  const [customProps, setCustomProps] = useState<TextDocCustomPropRecord[]>([]);
  const [newPropName, setNewPropName] = useState("");
  const [newPropKind, setNewPropKind] =
    useState<EditableCustomPropKind>("lpwstr");
  const [newPropValue, setNewPropValue] = useState("");
  const [saving, setSaving] = useState(false);
  const [errorMsg, setErrorMsg] = useState<string | null>(null);

  const closeAndRestoreFocus = useCallback(() => {
    onOpenChange(false);
    onRestoreEditorFocus?.();
  }, [onOpenChange, onRestoreEditorFocus]);

  // Hydrate strictly on the `open` transition (false -> true) so optimistic
  // liveDocTitle updates/reverts or concurrent renames never wipe unsaved edits
  // or clear inline save errors.
  useEffect(() => {
    if (!open) {
      wasOpenRef.current = false;
      return;
    }
    if (wasOpenRef.current) return;
    wasOpenRef.current = true;

    const meta = getTextDocMeta(session.ydoc);
    const core = toPlainObject(meta?.get("coreProps")) ?? {};
    const settings = toPlainObject(meta?.get("settings")) ?? {};
    const resolvedTitle =
      (typeof liveTitleRef.current === "string" &&
        liveTitleRef.current.trim()) ||
      (typeof core.title === "string" ? core.title : "");
    const resolvedSubject =
      typeof core.subject === "string" ? core.subject : "";
    const resolvedCreator =
      typeof core.creator === "string" ? core.creator : "";
    const resolvedKeywords =
      typeof core.keywords === "string" ? core.keywords : "";
    const resolvedDescription =
      typeof core.description === "string" ? core.description : "";
    const resolvedCategory =
      typeof core.category === "string" ? core.category : "";
    const resolvedRemovePersonal = Boolean(settings.removePersonalInfo);
    const resolvedRemoveDate = Boolean(settings.removeDateTime);
    const resolvedCustom = readCustomPropsList(meta?.get("customProps"));

    initialRef.current = {
      title: resolvedTitle,
      subject: resolvedSubject,
      creator: resolvedCreator,
      keywords: resolvedKeywords,
      description: resolvedDescription,
      category: resolvedCategory,
      removePersonalInfo: resolvedRemovePersonal,
      removeDateTime: resolvedRemoveDate,
      customPropsJson: JSON.stringify(resolvedCustom),
    };

    setTitle(resolvedTitle);
    setSubject(resolvedSubject);
    setCreator(resolvedCreator);
    setKeywords(resolvedKeywords);
    setDescription(resolvedDescription);
    setCategory(resolvedCategory);
    setRemovePersonalInfo(resolvedRemovePersonal);
    setRemoveDateTime(resolvedRemoveDate);
    setCustomProps(resolvedCustom);
    setNewPropName("");
    setNewPropKind("lpwstr");
    setNewPropValue("");
    setErrorMsg(null);
  }, [open, session]);

  const kindOptions = useMemo(
    () => [
      {
        value: "lpwstr",
        label: t["com.myoxus.text-doc.layout.properties.custom-type-text"](),
      },
      {
        value: "i4",
        label: t["com.myoxus.text-doc.layout.properties.custom-type-int"](),
      },
      {
        value: "r8",
        label: t["com.myoxus.text-doc.layout.properties.custom-type-float"](),
      },
      {
        value: "bool",
        label: t["com.myoxus.text-doc.layout.properties.custom-type-bool"](),
      },
      {
        value: "filetime",
        label: t["com.myoxus.text-doc.layout.properties.custom-type-date"](),
      },
    ],
    [t],
  );

  const boolOptions = useMemo(
    () => [
      {
        value: "true",
        label: t["com.myoxus.text-doc.layout.properties.bool-yes"](),
      },
      {
        value: "false",
        label: t["com.myoxus.text-doc.layout.properties.bool-no"](),
      },
    ],
    [t],
  );

  const handleAddCustomProp = useCallback(() => {
    if (disabled) return;
    const trimmedName = newPropName.trim();
    if (!trimmedName) return;
    if (
      customProps.some(
        (p) => p.name.toLowerCase() === trimmedName.toLowerCase(),
      )
    ) {
      setErrorMsg(
        t["com.myoxus.text-doc.layout.properties.custom-duplicate"](),
      );
      return;
    }
    const effectiveValue =
      newPropKind === "bool" && !newPropValue.trim() ? "true" : newPropValue;
    const normalized = normalizeCustomPropValue(newPropKind, effectiveValue);
    if (normalized === null) {
      setErrorMsg(
        t["com.myoxus.text-doc.layout.properties.custom-invalid-value"](),
      );
      return;
    }

    setCustomProps((prev) => [
      ...prev,
      { name: trimmedName, kind: newPropKind, value: normalized },
    ]);
    setNewPropName("");
    setNewPropValue("");
    setErrorMsg(null);
  }, [customProps, disabled, newPropKind, newPropName, newPropValue, t]);

  const handleUpdateCustomValue = useCallback(
    (index: number, nextValue: string) => {
      setCustomProps((prev) =>
        prev.map((item, i) =>
          i === index ? { ...item, value: nextValue } : item,
        ),
      );
      if (errorMsg) setErrorMsg(null);
    },
    [errorMsg],
  );

  const handleRemoveCustomProp = useCallback((index: number) => {
    setCustomProps((prev) => prev.filter((_, i) => i !== index));
  }, []);

  const handleSave = useCallback(async () => {
    if (disabled || saving) return;
    const trimmedTitle = title.trim();
    if (docsService && docId && !trimmedTitle) {
      setErrorMsg(t["com.myoxus.text-doc.layout.properties.title-required"]());
      return;
    }
    if ([...trimmedTitle].length > MAX_TITLE_CHARS) {
      setErrorMsg(t["com.myoxus.text-doc.layout.properties.title-too-long"]());
      return;
    }

    // Validate and normalize all editable custom property values before saving.
    const normalizedCustom: TextDocCustomPropRecord[] = [];
    for (const prop of customProps) {
      if (isPreservedCustomProp(prop)) {
        normalizedCustom.push(structuredClone(prop));
        continue;
      }
      const normalized = normalizeCustomPropValue(
        prop.kind as EditableCustomPropKind,
        prop.value,
      );
      if (normalized === null) {
        setErrorMsg(
          t["com.myoxus.text-doc.layout.properties.custom-invalid-value"](),
        );
        return;
      }
      normalizedCustom.push({
        name: prop.name,
        kind: prop.kind,
        value: normalized,
      });
    }

    const init = initialRef.current;
    const titleChanged = trimmedTitle !== (init?.title.trim() ?? "");
    const coreChanged =
      subject.trim() !== (init?.subject.trim() ?? "") ||
      creator.trim() !== (init?.creator.trim() ?? "") ||
      keywords.trim() !== (init?.keywords.trim() ?? "") ||
      description.trim() !== (init?.description.trim() ?? "") ||
      category.trim() !== (init?.category.trim() ?? "") ||
      (!(docsService && docId) && titleChanged);
    const customChanged =
      JSON.stringify(normalizedCustom) !== (init?.customPropsJson ?? "[]");
    const settingsChanged =
      removePersonalInfo !== Boolean(init?.removePersonalInfo) ||
      removeDateTime !== Boolean(init?.removeDateTime);

    setSaving(true);
    setErrorMsg(null);
    try {
      // Single source of truth for document Title: docs.title via changeDocTitle -> renameTextDoc.
      if (docsService && docId && trimmedTitle && titleChanged) {
        await docsService.changeDocTitle(docId, trimmedTitle);
      }

      // Skip Yjs metadata writes on Title-only renames or no-op saves so
      // unedited `.docx` packages preserve byte-for-byte integrity and
      // untouched peer fields are never clobbered.
      if (coreChanged || customChanged || settingsChanged) {
        ensureTextDocRoot(session.ydoc, session.localOrigin);
        session.ydoc.transact(() => {
          const meta = getTextDocMeta(session.ydoc);
          if (!meta) return;

          if (coreChanged) {
            const existingCore = toPlainObject(meta.get("coreProps")) ?? {};
            const nextCore: Record<string, unknown> = {
              ...existingCore,
              ...(trimmedTitle ? { title: trimmedTitle } : {}),
              subject: subject.trim(),
              creator: creator.trim(),
              keywords: keywords.trim(),
              description: description.trim(),
              category: category.trim(),
            };
            meta.set("coreProps", structuredClone(nextCore));
          }

          if (customChanged) {
            meta.set("customProps", structuredClone(normalizedCustom));
          }

          if (settingsChanged) {
            const existingSettings = toPlainObject(meta.get("settings")) ?? {};
            const nextSettings: Record<string, unknown> = {
              ...existingSettings,
              removePersonalInfo,
              removeDateTime,
            };
            meta.set("settings", structuredClone(nextSettings));
          }
        }, session.localOrigin);
      }

      closeAndRestoreFocus();
    } catch {
      setErrorMsg(t["com.myoxus.text-doc.layout.properties.save-failed"]());
    } finally {
      setSaving(false);
    }
  }, [
    category,
    closeAndRestoreFocus,
    creator,
    customProps,
    description,
    disabled,
    docId,
    docsService,
    keywords,
    removeDateTime,
    removePersonalInfo,
    saving,
    session,
    subject,
    t,
    title,
  ]);

  return (
    <Modal
      open={open}
      scrollable
      returnFocus={false}
      onOpenChange={(next) => {
        if (!saving && !next) closeAndRestoreFocus();
      }}
      title={t["com.myoxus.text-doc.layout.properties.title"]()}
      contentOptions={{ "data-testid": "text-doc-properties-dialog" }}
    >
      <Stack gap="sm">
        {/* Core properties (Title edits docs.title directly) */}
        <Input
          label={t["com.myoxus.editor.toolbar.document-title"]()}
          value={title}
          maxLength={MAX_TITLE_CHARS}
          block
          disabled={disabled || saving}
          data-testid="text-doc-props-title-input"
          onChange={(val) => {
            setTitle(val);
            if (errorMsg) setErrorMsg(null);
          }}
        />
        <Group gap="sm" grow>
          <Input
            label={t["com.myoxus.text-doc.layout.properties.subject"]()}
            value={subject}
            block
            disabled={disabled || saving}
            data-testid="text-doc-props-subject-input"
            onChange={setSubject}
          />
          <Input
            label={t["com.myoxus.text-doc.layout.properties.author"]()}
            value={creator}
            block
            disabled={disabled || saving}
            data-testid="text-doc-props-author-input"
            onChange={setCreator}
          />
        </Group>
        <Group gap="sm" grow>
          <Input
            label={t["com.myoxus.text-doc.layout.properties.keywords"]()}
            value={keywords}
            block
            disabled={disabled || saving}
            data-testid="text-doc-props-keywords-input"
            onChange={setKeywords}
          />
          <Input
            label={t["com.myoxus.text-doc.layout.properties.category"]()}
            value={category}
            block
            disabled={disabled || saving}
            data-testid="text-doc-props-category-input"
            onChange={setCategory}
          />
        </Group>
        <Input
          label={t["com.myoxus.text-doc.layout.properties.description"]()}
          value={description}
          block
          disabled={disabled || saving}
          data-testid="text-doc-props-description-input"
          onChange={setDescription}
        />

        <Divider />

        {/* Privacy scrubbing notice & flags */}
        <Stack gap="xs">
          <MyoxusText typographySlot="label-compact" tone="secondary">
            {t["com.myoxus.text-doc.layout.properties.privacy-heading"]()}
          </MyoxusText>
          {removePersonalInfo || removeDateTime ? (
            <SettingsNotice
              tone="warning"
              data-testid="text-doc-props-privacy-notice"
            >
              {t["com.myoxus.text-doc.layout.properties.privacy-notice"]()}
            </SettingsNotice>
          ) : null}
          <Checkbox
            checked={removePersonalInfo}
            disabled={disabled || saving}
            label={t[
              "com.myoxus.text-doc.layout.properties.remove-personal-info"
            ]()}
            data-testid="text-doc-props-remove-personal-info"
            onChange={(_ev, checked) => setRemovePersonalInfo(checked)}
          />
          <Checkbox
            checked={removeDateTime}
            disabled={disabled || saving}
            label={t[
              "com.myoxus.text-doc.layout.properties.remove-date-time"
            ]()}
            data-testid="text-doc-props-remove-date-time"
            onChange={(_ev, checked) => setRemoveDateTime(checked)}
          />
        </Stack>

        <Divider />

        {/* Custom properties */}
        <Stack gap="xs">
          <MyoxusText typographySlot="label-compact" tone="secondary">
            {t["com.myoxus.text-doc.layout.properties.custom-heading"]()}
          </MyoxusText>

          {customProps.length === 0 ? (
            <MyoxusText typographySlot="body-small" tone="secondary">
              {t["com.myoxus.text-doc.layout.properties.custom-empty"]()}
            </MyoxusText>
          ) : (
            <Stack gap="2xs" data-testid="text-doc-props-custom-list">
              {customProps.map((prop, idx) => {
                const preserved = isPreservedCustomProp(prop);
                const kindLabel =
                  kindOptions.find((k) => k.value === prop.kind)?.label ??
                  prop.kind;
                return (
                  <Group
                    key={`${prop.name}-${idx}`}
                    gap="xs"
                    align="center"
                    wrap="nowrap"
                    data-testid={`text-doc-props-custom-row-${prop.name}`}
                  >
                    <Box style={{ flex: "0 0 8rem", minWidth: 0 }}>
                      <MyoxusText
                        typographySlot="body-small"
                        truncate="end"
                        title={prop.name}
                      >
                        {prop.name}
                      </MyoxusText>
                    </Box>
                    <Badge tone="neutral">{kindLabel}</Badge>
                    <Box style={{ flex: 1, minWidth: 0 }}>
                      {preserved ? (
                        <Badge tone="info">
                          {t[
                            "com.myoxus.text-doc.layout.properties.custom-preserved"
                          ]()}
                        </Badge>
                      ) : prop.kind === "bool" ? (
                        <Select
                          value={
                            normalizeBoolPropValue(prop.value) === "true"
                              ? "true"
                              : "false"
                          }
                          block
                          disabled={disabled || saving}
                          data={boolOptions}
                          onChange={(val) => {
                            if (val) handleUpdateCustomValue(idx, val);
                          }}
                        />
                      ) : (
                        <Input
                          value={prop.value}
                          block
                          disabled={disabled || saving}
                          onChange={(val) => handleUpdateCustomValue(idx, val)}
                        />
                      )}
                    </Box>
                    {!disabled && !preserved ? (
                      <IconButton
                        size="xs"
                        variant="plain"
                        disabled={saving}
                        aria-label={t["Delete"]()}
                        onClick={() => handleRemoveCustomProp(idx)}
                      >
                        <DeleteIcon />
                      </IconButton>
                    ) : null}
                  </Group>
                );
              })}
            </Stack>
          )}

          {!disabled ? (
            <Group gap="xs" align="flex-end" wrap="wrap">
              <Box style={{ flex: "1 1 7rem", minWidth: 0 }}>
                <Input
                  label={t[
                    "com.myoxus.text-doc.layout.properties.custom-name"
                  ]()}
                  value={newPropName}
                  block
                  disabled={saving}
                  data-testid="text-doc-props-custom-name-input"
                  onChange={(val) => {
                    setNewPropName(val);
                    if (errorMsg) setErrorMsg(null);
                  }}
                />
              </Box>
              <Box style={{ flex: "0 1 7.5rem", minWidth: 0 }}>
                <Select
                  label={t[
                    "com.myoxus.text-doc.layout.properties.custom-type"
                  ]()}
                  value={newPropKind}
                  block
                  disabled={saving}
                  data={kindOptions}
                  data-testid="text-doc-props-custom-type-select"
                  onChange={(val) => {
                    if (val) {
                      const nextKind = val as EditableCustomPropKind;
                      setNewPropKind(nextKind);
                      if (nextKind === "bool") setNewPropValue("true");
                      if (errorMsg) setErrorMsg(null);
                    }
                  }}
                />
              </Box>
              <Box style={{ flex: "1 1 8rem", minWidth: 0 }}>
                {newPropKind === "bool" ? (
                  <Select
                    label={t[
                      "com.myoxus.text-doc.layout.properties.custom-value"
                    ]()}
                    value={newPropValue === "false" ? "false" : "true"}
                    block
                    disabled={saving}
                    data={boolOptions}
                    data-testid="text-doc-props-custom-value-input"
                    onChange={(val) => {
                      if (val) setNewPropValue(val);
                    }}
                  />
                ) : (
                  <Input
                    label={t[
                      "com.myoxus.text-doc.layout.properties.custom-value"
                    ]()}
                    value={newPropValue}
                    block
                    disabled={saving}
                    data-testid="text-doc-props-custom-value-input"
                    onChange={(val) => {
                      setNewPropValue(val);
                      if (errorMsg) setErrorMsg(null);
                    }}
                    onEnter={handleAddCustomProp}
                  />
                )}
              </Box>
              <Button
                size="sm"
                variant="secondary"
                prefix={<PlusIcon />}
                disabled={saving || !newPropName.trim()}
                data-testid="text-doc-props-custom-add-btn"
                onClick={handleAddCustomProp}
              >
                {t["com.myoxus.text-doc.layout.properties.add-custom"]()}
              </Button>
            </Group>
          ) : null}
        </Stack>

        {errorMsg ? (
          <SettingsNotice tone="error">{errorMsg}</SettingsNotice>
        ) : null}

        <Group justify="flex-end" gap="xs">
          <Button
            variant="secondary"
            disabled={saving}
            onClick={closeAndRestoreFocus}
          >
            {t["Cancel"]()}
          </Button>
          <Button
            variant="primary"
            disabled={disabled || saving}
            aria-busy={saving}
            data-testid="text-doc-props-save-btn"
            onClick={() => void handleSave()}
          >
            {t["Save"]()}
          </Button>
        </Group>
      </Stack>
    </Modal>
  );
}
