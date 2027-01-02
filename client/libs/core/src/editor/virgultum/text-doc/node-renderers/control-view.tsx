// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

import { useI18n } from "@myoxus/i18n";
import {
  CheckBoxCheckSolidIcon,
  CheckBoxUnIcon,
  ChevronDownIcon,
  DeleteIcon,
  LockIcon,
  PlusIcon,
  Settings2Icon,
} from "@myoxus/icons/react";
import {
  Badge,
  Button,
  Checkbox,
  Divider,
  Group,
  IconButton,
  Input,
  MyoxusText,
  Popover,
  PopoverContent,
  PopoverTarget,
  Select,
  SettingsNotice,
  Stack,
  Textarea,
} from "@myoxus/ui-facade";
import {
  getParagraphYText,
  getTextDocObjects,
} from "@virgultum/content/text-doc";
import {
  canDeleteControl,
  canEditControlContent,
  deleteContentControl,
  getContentControl,
  listContentControls,
  setContentControlValue,
  toggleCheckBoxControl,
  updateContentControlProps,
  type TextDocContentControl,
  type TextDocControlKind,
  type TextDocControlListItem,
  type TextDocControlLock,
} from "@virgultum/content/text-doc/objects-ops";
import { useEffect, useMemo, useRef, useState } from "react";
import type * as Y from "yjs";

import type { TextDocInlineObjectViewProps } from "./index";

const DATE_FORMAT_OPTIONS: ReadonlyArray<{
  readonly value: string;
  readonly label: string;
}> = [
  { value: "yyyy-MM-dd", label: "YYYY-MM-DD" },
  { value: "dd.MM.yyyy", label: "DD.MM.YYYY" },
  { value: "MM/dd/yyyy", label: "MM/DD/YYYY" },
  { value: "MMMM d, yyyy", label: "MMMM D, YYYY" },
];

/**
 * Single-pass OOXML date picture formatter preserving `'literal'` runs and
 * avoiding sequential `.replace()` collisions inside month names.
 */
function formatControlDateValue(
  isoDate: string,
  mask: string,
  locale: string,
): string {
  const m = /^(\d{4})-(\d{2})-(\d{2})/.exec(isoDate.trim());
  if (!m) return isoDate;
  const year = Number(m[1]);
  const month = Number(m[2]);
  const day = Number(m[3]);
  const dateObj = new Date(Date.UTC(year, month - 1, day, 12, 0, 0));
  if (Number.isNaN(dateObj.getTime())) return isoDate;

  const pattern = mask.trim() || "yyyy-MM-dd";
  const monthLong = new Intl.DateTimeFormat(locale || "en-US", {
    month: "long",
    timeZone: "UTC",
  }).format(dateObj);
  const monthShort = new Intl.DateTimeFormat(locale || "en-US", {
    month: "short",
    timeZone: "UTC",
  }).format(dateObj);

  return pattern.replace(
    /'([^']*)'|yyyy|yy|MMMM|MMM|MM|M|dd|d/g,
    (token, literal?: string) => {
      if (literal !== undefined) return literal;
      switch (token) {
        case "yyyy":
          return String(year).padStart(4, "0");
        case "yy":
          return String(year % 100).padStart(2, "0");
        case "MMMM":
          return monthLong;
        case "MMM":
          return monthShort;
        case "MM":
          return String(month).padStart(2, "0");
        case "M":
          return String(month);
        case "dd":
          return String(day).padStart(2, "0");
        case "d":
          return String(day);
        default:
          return token;
      }
    },
  );
}

function toIsoDateInputValue(fullDate: string | undefined): string {
  if (!fullDate) return "";
  const match = /^(\d{4}-\d{2}-\d{2})/.exec(fullDate.trim());
  return match ? match[1]! : "";
}

function controlKindLabel(
  t: ReturnType<typeof useI18n>,
  kind: TextDocControlKind,
): string {
  switch (kind.type) {
    case "checkBox":
      return t["com.myoxus.text-doc.control.kind.checkbox"]();
    case "dropDown":
      return t["com.myoxus.text-doc.control.kind.dropdown"]();
    case "comboBox":
      return t["com.myoxus.text-doc.control.kind.combobox"]();
    case "date":
      return t["com.myoxus.text-doc.control.kind.date"]();
    case "text":
      return t["com.myoxus.text-doc.control.kind.text"]();
    case "richText":
      return t["com.myoxus.text-doc.control.kind.richtext"]();
    default:
      return t["com.myoxus.text-doc.control.kind.preserved"]();
  }
}

/**
 * Interactive Myoxus Content Control (`w:sdt`) renderer (`WD-09c`):
 * supports CheckBox, DropDown, ComboBox, Date, Plain Text, and Rich Text
 * controls while strictly enforcing `ControlLock` and preserving
 * `ContentControl.extra` & XML round-trip properties.
 */
export function TextDocControlView({
  session,
  storyId,
  blockId,
  objId,
  objectData,
  readonly,
  selected,
  onSelectObject,
}: TextDocInlineObjectViewProps) {
  const t = useI18n();
  const isReadonly = readonly || session.readonly;
  const wasOpenRef = useRef(false);
  const [rev, setRev] = useState(0);
  const [popoverOpen, setPopoverOpen] = useState(false);

  const [valueDraft, setValueDraft] = useState("");
  const [dateDraft, setDateDraft] = useState("");
  const [titleDraft, setTitleDraft] = useState("");
  const [tagDraft, setTagDraft] = useState("");
  const [placeholderDraft, setPlaceholderDraft] = useState("");
  const [newItemDraft, setNewItemDraft] = useState("");

  const isStart = objectData.type === "controlStart";

  // Observe strictly this control's Y.Map plus its owning paragraph Y.Text.
  useEffect(() => {
    if (!isStart) return;
    const objects = getTextDocObjects(session.ydoc);
    const objMap = objects?.get(objId);
    const bump = () => setRev((v) => v + 1);

    if (objMap && typeof (objMap as Y.Map<unknown>).observe === "function") {
      (objMap as Y.Map<unknown>).observe(bump);
    }
    const ytext = getParagraphYText(session.ydoc, storyId, blockId);
    ytext?.observe(bump);

    return () => {
      if (
        objMap &&
        typeof (objMap as Y.Map<unknown>).unobserve === "function"
      ) {
        (objMap as Y.Map<unknown>).unobserve(bump);
      }
      ytext?.unobserve(bump);
    };
  }, [blockId, isStart, objId, session.ydoc, storyId]);

  const control: TextDocContentControl | null = useMemo(() => {
    void rev;
    if (!isStart) return null;
    return getContentControl(session.ydoc, objId);
  }, [isStart, objId, rev, session.ydoc]);

  // Hydrate drafts strictly on false -> true open transitions so edits elsewhere
  // in the paragraph never clobber in-progress popover inputs.
  useEffect(() => {
    const justOpened = popoverOpen && !wasOpenRef.current;
    wasOpenRef.current = popoverOpen;
    if (!justOpened || !control) return;

    const range = listContentControls(session.ydoc, storyId).find(
      (r) => r.startObjId === objId,
    );
    const liveText = range?.text ?? "";

    setTitleDraft(control.title);
    setTagDraft(control.tag);
    setPlaceholderDraft(control.placeholderText);
    setNewItemDraft("");
    if (control.kind.type === "date") {
      setDateDraft(toIsoDateInputValue(control.kind.fullDate));
      setValueDraft(control.showingPlaceholder ? "" : liveText);
    } else if (control.kind.type === "dropDown") {
      setValueDraft(
        control.kind.lastValue || (control.showingPlaceholder ? "" : liveText),
      );
    } else if (control.kind.type === "comboBox") {
      setValueDraft(
        !control.showingPlaceholder && liveText.length > 0
          ? liveText
          : (control.kind.lastValue ?? ""),
      );
    } else {
      setValueDraft(control.showingPlaceholder ? "" : liveText);
    }
  }, [control, objId, popoverOpen, session.ydoc, storyId]);

  if (!isStart) {
    return (
      <span
        className="text-doc-control-end"
        contentEditable={false}
        aria-hidden="true"
        data-word-obj-id={objId}
        data-word-obj-type="controlEnd"
      />
    );
  }

  if (!control) return null;

  const canEdit = !isReadonly && canEditControlContent(control.lock);
  const canDelete = !isReadonly && canDeleteControl(control.lock);
  const isLocked = control.lock !== "unlocked";
  const labelText = control.title || controlKindLabel(t, control.kind);

  const lockOptions: Array<{ value: TextDocControlLock; label: string }> = [
    {
      value: "unlocked",
      label: t["com.myoxus.text-doc.control.lock.unlocked"](),
    },
    {
      value: "sdtLocked",
      label: t["com.myoxus.text-doc.control.lock.sdt-locked"](),
    },
    {
      value: "contentLocked",
      label: t["com.myoxus.text-doc.control.lock.content-locked"](),
    },
    {
      value: "sdtContentLocked",
      label: t["com.myoxus.text-doc.control.lock.sdt-content-locked"](),
    },
  ];

  const handleToggleCheckbox = () => {
    if (!canEdit || control.kind.type !== "checkBox") return;
    toggleCheckBoxControl(
      session.ydoc,
      storyId,
      objId,
      undefined,
      session.localOrigin,
    );
  };

  const handleCommitValue = (nextVal: string, fullDate?: string) => {
    if (!canEdit) return;
    const res = setContentControlValue(session.ydoc, storyId, objId, nextVal, {
      ...(fullDate !== undefined ? { fullDate } : {}),
      origin: session.localOrigin,
    });
    if (res.ok && res.unwrapped) {
      setPopoverOpen(false);
    }
  };

  const handleDatePicked = (isoDate: string) => {
    setDateDraft(isoDate);
    if (!canEdit || control.kind.type !== "date") return;
    if (!isoDate) {
      handleCommitValue("", "");
      return;
    }
    const formatted = formatControlDateValue(
      isoDate,
      control.kind.format || "yyyy-MM-dd",
      t.language || "en-US",
    );
    handleCommitValue(formatted, `${isoDate}T00:00:00Z`);
  };

  const handleAddListItem = () => {
    if (
      isReadonly ||
      (control.kind.type !== "dropDown" && control.kind.type !== "comboBox")
    ) {
      return;
    }
    const trimmed = newItemDraft.trim();
    if (!trimmed) return;
    const alreadyExists = control.kind.items.some(
      (item) => (item.value || item.display) === trimmed,
    );
    if (alreadyExists) {
      setNewItemDraft("");
      return;
    }
    const nextItems: TextDocControlListItem[] = [
      ...control.kind.items,
      { display: trimmed, value: trimmed },
    ];
    updateContentControlProps(session.ydoc, objId, {
      items: nextItems,
      origin: session.localOrigin,
    });
    setNewItemDraft("");
  };

  const handleRemoveListItem = (idx: number) => {
    if (
      isReadonly ||
      (control.kind.type !== "dropDown" && control.kind.type !== "comboBox")
    ) {
      return;
    }
    const nextItems = control.kind.items.filter((_, i) => i !== idx);
    updateContentControlProps(session.ydoc, objId, {
      items: nextItems,
      origin: session.localOrigin,
    });
  };

  const handleUnwrapControl = () => {
    if (!canDelete) return;
    const res = deleteContentControl(session.ydoc, storyId, objId, {
      keepContent: true,
      origin: session.localOrigin,
    });
    if (res.ok) setPopoverOpen(false);
  };

  const handleDeleteControl = () => {
    if (!canDelete || !canEdit) return;
    const res = deleteContentControl(session.ydoc, storyId, objId, {
      keepContent: false,
      origin: session.localOrigin,
    });
    if (res.ok) setPopoverOpen(false);
  };

  // Deduplicate DropDown options by value so Mantine `<Select>` never crashes on
  // imported `.docx` controls with repeated values, and match display OR value.
  let dropDownData: Array<{ value: string; label: string }> = [];
  let selectedDropDownValue: string | null = null;
  if (control.kind.type === "dropDown") {
    const seen = new Set<string>();
    for (let idx = 0; idx < control.kind.items.length; idx += 1) {
      const item = control.kind.items[idx]!;
      const val = item.value || item.display || String(idx);
      if (seen.has(val)) continue;
      seen.add(val);
      const label = item.display || item.value || String(idx);
      dropDownData.push({ value: val, label });
      if (
        selectedDropDownValue === null &&
        valueDraft.length > 0 &&
        (val === valueDraft || item.display === valueDraft)
      ) {
        selectedDropDownValue = val;
      }
    }
  }

  let dateFormatOptions: Array<{ value: string; label: string }> =
    DATE_FORMAT_OPTIONS.map((o) => ({ value: o.value, label: o.label }));
  let activeDateFormat = "yyyy-MM-dd";
  if (control.kind.type === "date") {
    const rawFmt = control.kind.format?.trim() || "yyyy-MM-dd";
    activeDateFormat = rawFmt;
    if (!dateFormatOptions.some((o) => o.value === rawFmt)) {
      dateFormatOptions = [
        ...dateFormatOptions,
        { value: rawFmt, label: rawFmt },
      ];
    }
  }

  const popoverBody = (
    <PopoverContent
      className="text-doc-control-popover"
      data-testid="text-doc-control-popover"
      onMouseDown={(e) => e.stopPropagation()}
      onClick={(e) => e.stopPropagation()}
      onKeyDown={(e) => e.stopPropagation()}
    >
      <Stack gap="xs">
        <Group justify="space-between" align="center" wrap="nowrap">
          <MyoxusText typographySlot="label">{labelText}</MyoxusText>
          <Badge tone={isLocked ? "warning" : "neutral"}>
            {controlKindLabel(t, control.kind)}
          </Badge>
        </Group>

        {!canEdit && !isReadonly ? (
          <SettingsNotice
            tone="info"
            data-testid="text-doc-control-locked-notice"
          >
            {t["com.myoxus.text-doc.control.content-locked-hint"]()}
          </SettingsNotice>
        ) : null}

        {control.kind.type === "checkBox" ? (
          <Checkbox
            checked={control.kind.checked}
            disabled={!canEdit}
            label={labelText}
            data-testid="text-doc-control-popover-checkbox"
            onChange={(e) => {
              toggleCheckBoxControl(
                session.ydoc,
                storyId,
                objId,
                e.currentTarget.checked,
                session.localOrigin,
              );
            }}
          />
        ) : control.kind.type === "dropDown" ? (
          <Select
            label={t["com.myoxus.text-doc.control.value"]()}
            placeholder={t["com.myoxus.text-doc.control.choose-option"]()}
            size="xs"
            disabled={!canEdit}
            data={dropDownData}
            value={selectedDropDownValue}
            data-testid="text-doc-control-dropdown-select"
            onChange={(val) => {
              if (val) {
                setValueDraft(val);
                handleCommitValue(val);
              }
            }}
          />
        ) : control.kind.type === "comboBox" ? (
          <Stack gap="2xs">
            <Group gap="2xs" align="flex-end" wrap="nowrap">
              <Input
                label={t["com.myoxus.text-doc.control.value"]()}
                placeholder={t["com.myoxus.text-doc.control.enter-or-choose"]()}
                disabled={!canEdit}
                value={valueDraft}
                data-testid="text-doc-control-combobox-input"
                onChange={(val) => setValueDraft(val)}
                onEnter={() => handleCommitValue(valueDraft)}
              />
              <Button
                size="compact"
                variant="secondary"
                disabled={!canEdit}
                data-testid="text-doc-control-value-apply"
                onClick={() => handleCommitValue(valueDraft)}
              >
                {t["com.myoxus.text-doc.control.apply"]()}
              </Button>
            </Group>
            {control.kind.items.length > 0 ? (
              <Group gap="2xs" wrap="wrap">
                {control.kind.items.map((item, idx) => (
                  <Button
                    key={`${item.value}:${idx}`}
                    size="compact"
                    variant="plain"
                    disabled={!canEdit}
                    data-testid={`text-doc-control-combo-opt-${idx}`}
                    onClick={() => {
                      const nextVal = item.value || item.display;
                      setValueDraft(item.display || item.value);
                      handleCommitValue(nextVal);
                    }}
                  >
                    {item.display || item.value}
                  </Button>
                ))}
              </Group>
            ) : null}
          </Stack>
        ) : control.kind.type === "date" ? (
          <Stack gap="2xs">
            <Input
              label={t["com.myoxus.text-doc.control.value"]()}
              type="date"
              disabled={!canEdit}
              value={dateDraft}
              data-testid="text-doc-control-date-input"
              onChange={(val) => handleDatePicked(val)}
            />
            {!isReadonly ? (
              <Select
                label={t["com.myoxus.text-doc.fields.date-format"]()}
                size="xs"
                data={dateFormatOptions}
                value={activeDateFormat}
                data-testid="text-doc-control-date-format-select"
                onChange={(val) => {
                  if (!val) return;
                  updateContentControlProps(session.ydoc, objId, {
                    dateFormat: val,
                    origin: session.localOrigin,
                  });
                  if (dateDraft && canEdit) {
                    const formatted = formatControlDateValue(
                      dateDraft,
                      val,
                      t.language || "en-US",
                    );
                    handleCommitValue(formatted, `${dateDraft}T00:00:00Z`);
                  }
                }}
              />
            ) : null}
          </Stack>
        ) : control.kind.type === "text" || control.kind.type === "richText" ? (
          <Stack gap="2xs">
            {control.kind.type === "richText" || control.kind.multiLine ? (
              <Textarea
                label={t["com.myoxus.text-doc.control.value"]()}
                minRows={2}
                disabled={!canEdit}
                value={valueDraft}
                data-testid="text-doc-control-text-input"
                onChange={(val) => setValueDraft(val)}
              />
            ) : (
              <Input
                label={t["com.myoxus.text-doc.control.value"]()}
                disabled={!canEdit}
                value={valueDraft}
                data-testid="text-doc-control-text-input"
                onChange={(val) => setValueDraft(val)}
                onEnter={() => handleCommitValue(valueDraft)}
              />
            )}
            <Group justify="flex-end">
              <Button
                size="compact"
                variant="secondary"
                disabled={!canEdit}
                data-testid="text-doc-control-value-apply"
                onClick={() => handleCommitValue(valueDraft)}
              >
                {t["com.myoxus.text-doc.control.apply"]()}
              </Button>
            </Group>
          </Stack>
        ) : null}

        {!isReadonly ? (
          <>
            <Divider />

            <MyoxusText typographySlot="caption" tone="secondary">
              {t["com.myoxus.text-doc.control.properties"]()}
            </MyoxusText>

            <Group gap="xs" wrap="nowrap">
              <Input
                label={t["com.myoxus.text-doc.control.title"]()}
                value={titleDraft}
                data-testid="text-doc-control-title-input"
                onChange={(val) => setTitleDraft(val)}
                onBlur={() =>
                  updateContentControlProps(session.ydoc, objId, {
                    title: titleDraft,
                    origin: session.localOrigin,
                  })
                }
              />
              <Input
                label={t["com.myoxus.text-doc.control.tag"]()}
                value={tagDraft}
                data-testid="text-doc-control-tag-input"
                onChange={(val) => setTagDraft(val)}
                onBlur={() =>
                  updateContentControlProps(session.ydoc, objId, {
                    tag: tagDraft,
                    origin: session.localOrigin,
                  })
                }
              />
            </Group>

            <Input
              label={t["com.myoxus.text-doc.control.placeholder"]()}
              value={placeholderDraft}
              data-testid="text-doc-control-placeholder-input"
              onChange={(val) => setPlaceholderDraft(val)}
              onBlur={() =>
                updateContentControlProps(session.ydoc, objId, {
                  placeholderText: placeholderDraft,
                  origin: session.localOrigin,
                })
              }
            />

            <Select
              label={t["com.myoxus.text-doc.control.lock"]()}
              size="xs"
              data={lockOptions}
              value={control.lock}
              data-testid="text-doc-control-lock-select"
              onChange={(val) => {
                if (val) {
                  updateContentControlProps(session.ydoc, objId, {
                    lock: val as TextDocControlLock,
                    origin: session.localOrigin,
                  });
                }
              }}
            />

            {control.kind.type === "text" ? (
              <Checkbox
                checked={Boolean(control.kind.multiLine)}
                label={t["com.myoxus.text-doc.control.multi-line"]()}
                data-testid="text-doc-control-multiline-checkbox"
                onChange={(e) =>
                  updateContentControlProps(session.ydoc, objId, {
                    multiLine: e.currentTarget.checked,
                    origin: session.localOrigin,
                  })
                }
              />
            ) : null}

            <Checkbox
              checked={control.temporary}
              label={t["com.myoxus.text-doc.control.temporary"]()}
              data-testid="text-doc-control-temporary-checkbox"
              onChange={(e) =>
                updateContentControlProps(session.ydoc, objId, {
                  temporary: e.currentTarget.checked,
                  origin: session.localOrigin,
                })
              }
            />

            {control.kind.type === "dropDown" ||
            control.kind.type === "comboBox" ? (
              <Stack gap="2xs">
                <MyoxusText typographySlot="caption" tone="secondary">
                  {t["com.myoxus.text-doc.control.items"]()}
                </MyoxusText>
                {control.kind.items.map((item, idx) => (
                  <Group
                    key={`${item.value}:${idx}`}
                    justify="space-between"
                    wrap="nowrap"
                  >
                    <MyoxusText typographySlot="caption" lineClamp={1}>
                      {item.display || item.value}
                    </MyoxusText>
                    <IconButton
                      size="small"
                      variant="plain"
                      aria-label={t["com.myoxus.common.remove"]()}
                      data-testid={`text-doc-control-remove-item-${idx}`}
                      onClick={() => handleRemoveListItem(idx)}
                    >
                      <DeleteIcon />
                    </IconButton>
                  </Group>
                ))}
                <Group gap="2xs" wrap="nowrap">
                  <Input
                    placeholder={t[
                      "com.myoxus.text-doc.control.add-item-placeholder"
                    ]()}
                    value={newItemDraft}
                    data-testid="text-doc-control-add-item-input"
                    onChange={(val) => setNewItemDraft(val)}
                    onEnter={handleAddListItem}
                  />
                  <IconButton
                    size="small"
                    variant="secondary"
                    aria-label={t["com.myoxus.common.add"]()}
                    data-testid="text-doc-control-add-item-btn"
                    onClick={handleAddListItem}
                  >
                    <PlusIcon />
                  </IconButton>
                </Group>
              </Stack>
            ) : null}

            <Divider />

            <Group justify="space-between" wrap="nowrap">
              <Button
                size="compact"
                variant="plain"
                disabled={!canDelete}
                data-testid="text-doc-control-unwrap-btn"
                onClick={handleUnwrapControl}
              >
                {t["com.myoxus.text-doc.control.unwrap"]()}
              </Button>
              <Button
                size="compact"
                variant="error"
                prefix={<DeleteIcon />}
                disabled={!canDelete || !canEdit}
                data-testid="text-doc-control-delete-btn"
                onClick={handleDeleteControl}
              >
                {t["com.myoxus.text-doc.control.delete"]()}
              </Button>
            </Group>
          </>
        ) : null}
      </Stack>
    </PopoverContent>
  );

  if (control.kind.type === "checkBox") {
    return (
      <span
        className="text-doc-control-start"
        contentEditable={false}
        data-word-obj-id={objId}
        data-word-obj-type="controlStart"
        data-control-kind="checkBox"
        data-control-lock={control.lock}
        data-selected={selected ? "true" : undefined}
      >
        <button
          type="button"
          className="text-doc-control-checkbox-btn"
          role="checkbox"
          aria-checked={control.kind.checked}
          aria-label={labelText}
          disabled={!canEdit}
          data-testid={`text-doc-control-checkbox-${objId}`}
          onMouseDown={(e) => {
            e.preventDefault();
            e.stopPropagation();
          }}
          onClick={(e) => {
            e.stopPropagation();
            handleToggleCheckbox();
          }}
        >
          {control.kind.checked ? (
            <CheckBoxCheckSolidIcon aria-hidden="true" />
          ) : (
            <CheckBoxUnIcon aria-hidden="true" />
          )}
          {control.title ? (
            <span className="text-doc-control-tag-label">{control.title}</span>
          ) : null}
          {isLocked ? <LockIcon aria-hidden="true" /> : null}
        </button>

        {!isReadonly ? (
          <Popover
            open={popoverOpen}
            onOpenChange={setPopoverOpen}
            returnFocus={false}
            position="bottom-start"
          >
            <PopoverTarget>
              <button
                type="button"
                className="text-doc-control-gear-btn"
                aria-label={t["com.myoxus.text-doc.control.properties"]()}
                data-testid={`text-doc-control-props-btn-${objId}`}
                onMouseDown={(e) => {
                  e.preventDefault();
                  e.stopPropagation();
                  onSelectObject?.(objId);
                }}
                onClick={(e) => {
                  e.stopPropagation();
                  setPopoverOpen((o) => !o);
                }}
              >
                <Settings2Icon aria-hidden="true" />
              </button>
            </PopoverTarget>
            {popoverBody}
          </Popover>
        ) : null}
      </span>
    );
  }

  return (
    <span
      className="text-doc-control-start"
      contentEditable={false}
      data-word-obj-id={objId}
      data-word-obj-type="controlStart"
      data-control-kind={control.kind.type}
      data-control-lock={control.lock}
      data-selected={selected ? "true" : undefined}
    >
      <Popover
        open={popoverOpen}
        onOpenChange={setPopoverOpen}
        returnFocus={false}
        position="bottom-start"
      >
        <PopoverTarget>
          <button
            type="button"
            className="text-doc-control-tag-btn"
            aria-label={labelText}
            data-testid={`text-doc-control-trigger-${objId}`}
            onMouseDown={(e) => {
              e.preventDefault();
              e.stopPropagation();
              onSelectObject?.(objId);
            }}
            onClick={(e) => {
              e.stopPropagation();
              setPopoverOpen((o) => !o);
            }}
          >
            {isLocked ? <LockIcon aria-hidden="true" /> : null}
            <span className="text-doc-control-tag-label">{labelText}</span>
            <ChevronDownIcon aria-hidden="true" />
          </button>
        </PopoverTarget>
        {popoverBody}
      </Popover>
    </span>
  );
}
