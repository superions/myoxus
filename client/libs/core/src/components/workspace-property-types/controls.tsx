// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

import { useGuard } from "@myoxus/core/components/guard/use-guard";
import { type DocRecord, DocService } from "@myoxus/core/modules/doc";
import { EditorSettingService } from "@myoxus/core/modules/editor-setting";
import { JournalService } from "@myoxus/core/modules/journal";
import { PublicUserLabel } from "@myoxus/core/modules/server/views/public-user";
import { type Tag, TagService } from "@myoxus/core/modules/tag";
import { WorkbenchService } from "@myoxus/core/modules/workbench";
import { ViewService } from "@myoxus/core/modules/workbench/services/view";
import { WorkspaceService } from "@myoxus/core/modules/workspace";
import type { WorkspacePropertyType as PT } from "@myoxus/core/modules/workspace-property";
import { i18nTime, useI18n } from "@myoxus/i18n";
import * as I from "@myoxus/icons/react";
import {
  type LiveData,
  useLiveData,
  useServiceOptional,
  useServices,
} from "@myoxus/infra";
import * as UI from "@myoxus/ui-facade";
import { DatePicker } from "@myoxus/ui-facade/dates";
import dayjs from "dayjs";
import type * as React from "react";
import {
  useContext,
  useEffect,
  useImperativeHandle,
  useMemo,
  useRef,
  useState,
} from "react";

import { PlainTextDocGroupHeader } from "../explorer/pages-view/explorer-doc-item";
import { StackProperty } from "../explorer/pages-view/explorer-doc-item";
import {
  DocExplorerContext,
  DocExplorerRowViewContext,
  type GroupHeaderProps as GH,
} from "../explorer/pages-view/explorer-model";
import { FilterOptionsGroup, FilterValueMenu } from "../filter";
import { useNavigateHelper } from "../hooks/use-navigate-helper";
import { MemberSelectorInline } from "../member-selector";
import {
  PropertyRadioGroup,
  type PropertyValueProps as PV,
} from "../properties";
import {
  TagEditMenu,
  useWorkspaceTagColorOptions,
  useWorkspaceTagCommands,
  WorkspaceTagsInlineEditor,
} from "../tags";
import * as D from "./definitions";

const ISO = /^\d{4}-\d{2}-\d{2}$/;
const PH = "com.myoxus.page-properties.property-value-placeholder" as const;
const DAY = { absolute: { accuracy: "day" } } as const;
const RDAY = {
  relative: { max: [1, "day"] as [number, "day"], accuracy: "day" as const },
  ...DAY,
};
const B_OPTS = [
  ["true", "True"],
  ["false", "False"],
] as const;
const stop = (e: React.MouseEvent) => e.stopPropagation();
const cap = (s: string) => (s ? s[0].toLocaleUpperCase() + s.slice(1) : s);
const dFmt = (v: string | number) => i18nTime(v, DAY);
const rDay = (v: string | number) => i18nTime(v, RDAY);
type LP = { doc: DocRecord; value?: any; propertyInfo?: any };
const FVal = ({ v }: { v?: string }) => {
  const e = useI18n()["com.myoxus.filter.empty"]();
  return v ? <span>{v}</span> : <UI.PlaceholderText>{e}</UI.PlaceholderText>;
};
function docSrc(t: PT, d: any, tl?: any, j?: any): LiveData<any> | null {
  if (!d) return null;
  if (t === "tags") return tl?.tagsByPageId$(d.id) ?? null;
  if (t === "journal") return j?.journalDate$(d.id) ?? null;
  if (t === "createdAt" || t === "updatedAt") return d.meta$;
  if (t === "docPrimaryMode") return d.primaryMode$;
  if (t === "edgelessTheme") return d.edgelessColorTheme$;
  return t === "pageWidth"
    ? d.pageWidth$
    : t === "template"
      ? d.isTemplate$
      : null;
}
function Author({ doc, updated, inline, hideEmpty }: any) {
  const t = useI18n();
  const uid = useLiveData(updated ? doc?.updatedBy$ : doc?.createdBy$);
  const k =
    `com.myoxus.page-properties.property.${updated ? "updatedBy" : "createdBy"}.tip` as const;
  if (uid)
    return (
      <PublicUserLabel
        id={String(uid)}
        showName={!inline}
        align="center"
        tooltip={({ userName }) => t.t(k, { userName })}
      />
    );
  return inline || hideEmpty ? null : (
    <span>
      {t["com.myoxus.page-properties.property-user-avatar-no-record"]()}
    </span>
  );
}
function InputField({ numeric, value, onChange, readonly }: any) {
  const ph = useI18n()[PH]();
  const norm = numeric
    ? Number.isNaN(Number(value))
      ? ""
      : String(value ?? "")
    : String(value ?? "");
  const [draft, setDraft] = useState(norm);
  const textareaRef = useRef<HTMLTextAreaElement>(null);
  useEffect(() => setDraft(norm), [norm]);
  const ro = !numeric && readonly;

  useEffect(() => {
    if (numeric || ro) return;
    const textarea = textareaRef.current;
    if (!textarea) return;
    const handleBlur = (event: FocusEvent) => {
      onChange((event.currentTarget as HTMLTextAreaElement).value.trim());
    };
    textarea.addEventListener("blur", handleBlur);
    return () => textarea.removeEventListener("blur", handleBlur);
  }, [numeric, onChange, ro]);

  const base = {
    "aria-label": ph,
    placeholder: ph,
    value: draft,
  };
  return (
    <UI.PropertyValue
      onClick={numeric || ro ? undefined : stop}
      isEmpty={!norm}
      readonly={readonly}
    >
      {ro ? (
        <UI.MyoxusText component="span" preserveWhitespace>
          {draft || ph}
        </UI.MyoxusText>
      ) : numeric ? (
        <UI.Input
          {...base}
          data-empty={!draft}
          inputMode="decimal"
          type="number"
          onBlur={(e) => onChange(e.target.value.trim())}
          onChange={(v) => setDraft(v.trim())}
          disabled={readonly}
          block
          noBorder
        />
      ) : (
        <UI.Textarea
          {...base}
          ref={textareaRef}
          onChange={setDraft}
          onClick={stop}
          autosize
          minRows={1}
        />
      )}
    </UI.PropertyValue>
  );
}
function JournalField({ readonly }: any) {
  const t = useI18n();
  const {
    journalService: j,
    docService,
    workbenchService: wb,
  } = useServices({ JournalService, DocService, WorkbenchService });
  const id = docService.doc.id;
  const active = useLiveData(wb.workbench.activeView$);
  const view = useServiceOptional(ViewService)?.view ?? active;
  const jDate = useLiveData(j.journalDate$(id));
  const [selectedDate, setSelectedDate] = useState(
    jDate ?? dayjs().format("YYYY-MM-DD"),
  );
  const [showDatePicker, setShowDatePicker] = useState(false);
  const propertyRef = useRef<HTMLDivElement>(null);

  useEffect(() => {
    if (jDate) {
      setSelectedDate(jDate);
    }
  }, [jDate]);

  const same = useLiveData(
    useMemo(() => j.journalsByDate$(selectedDate), [j, selectedDate]),
  );
  const pick = (d: string) => {
    const formatted = dayjs(d).format("YYYY-MM-DD");
    setSelectedDate(formatted);
    j.setJournalDate(id, formatted);
  };
  const toggle = (event: React.MouseEvent) => {
    if (readonly) return;
    if (!propertyRef.current?.contains(event.target as Node)) return;
    if (jDate) {
      j.removeJournalDate(id);
      setShowDatePicker(false);
    } else {
      pick(selectedDate);
    }
  };
  const picker = (
    <DatePicker
      monthNames={t["com.myoxus.common.calendar.month-names"]()}
      todayLabel={t["com.myoxus.common.calendar.today"]()}
      value={selectedDate}
      weekDays={t["com.myoxus.common.calendar.week-days"]()}
      onChange={pick}
    />
  );
  return (
    <UI.PropertyValue ref={propertyRef} readonly={readonly} onClick={toggle}>
      <UI.BadgeList>
        <UI.BadgeListItem>
          <UI.Checkbox
            checked={Boolean(jDate)}
            disabled={readonly}
            onChange={() => {}}
          />
        </UI.BadgeListItem>
        {jDate && (
          <UI.Menu
            contentOptions={{ onClick: stop }}
            items={picker}
            rootOptions={{
              modal: true,
              open: !readonly && showDatePicker,
              onOpenChange: setShowDatePicker,
            }}
          >
            <UI.Button
              data-testid="date-selector"
              variant="plain"
              onClick={stop}
              disabled={readonly}
            >
              {dFmt(selectedDate)}
            </UI.Button>
          </UI.Menu>
        )}
        {jDate && same.length > 1 && (
          <UI.Badge
            data-testid="conflict-tag"
            tone="error"
            onClick={(e) => {
              stop(e);
              view.showTool("calendar");
            }}
          >
            {t["com.myoxus.page-properties.property.journal-duplicated"]()}
          </UI.Badge>
        )}
      </UI.BadgeList>
    </UI.PropertyValue>
  );
}
function applyRadio(type: PT, next: string, doc: any, t: any, onChange: any) {
  if (type === "docPrimaryMode") {
    doc.setPrimaryMode(next);
    const toastMessage =
      next === "presentation"
        ? t["com.myoxus.toastMessage.defaultMode.presentation.message"]()
        : next === "edgeless"
          ? t["com.myoxus.toastMessage.defaultMode.edgeless.message"]()
          : t["com.myoxus.toastMessage.defaultMode.page.message"]();
    const toastTitle =
      next === "edgeless"
        ? t["com.myoxus.toastMessage.defaultMode.edgeless.title"]()
        : t["com.myoxus.toastMessage.defaultMode.page.title"]();
    UI.notify.success({
      title: toastTitle,
      message: toastMessage,
    });
    onChange?.(next, true);
  } else if (type === "edgelessTheme") {
    void doc.record.setEdgelessColorTheme(next);
    onChange?.(next, true);
  } else void doc.record.setPageWidth(next);
}

function TagsField({ docId, hideEmpty, readonly }: any) {
  const t = useI18n();
  const ws = useServiceOptional(WorkspaceService)?.workspace;
  const tl = useServiceOptional(TagService)?.tagList;
  const nav = useNavigateHelper();
  const ids = useLiveData(tl ? tl.tagIdsByPageId$(docId) : null);
  const st = useLiveData(tl ? tl.assignmentState$(docId) : null);
  if (hideEmpty && !ids?.length) return null;
  const title = (
    <>
      <I.TagsIcon />
      {t["Tags"]()}
    </>
  );
  return (
    <UI.PropertyValue
      isEmpty={!ids?.length}
      data-testid="property-tags-value"
      readonly={readonly}
    >
      <WorkspaceTagsInlineEditor
        tagMode="inline-tag"
        block
        placeholder={t[PH]()}
        readonly={readonly}
        selectedTags={ids ?? []}
        assignmentState={st ?? undefined}
        commit={(n) => tl?.setPageTags(docId, n)}
        jumpToTag={(id) => ws && nav.jumpToTag(ws.id, id)}
        title={title}
      />
    </UI.PropertyValue>
  );
}

/** Generic schema-driven editor/display cell for all workspace property types. */
export function PropertyValueField(p: { type: PT; hideEmpty?: boolean } & PV) {
  const { type, hideEmpty, value, onChange, readonly } = p;
  const t = useI18n();
  const spec = D.PROPERTY_SPECS[type];
  const doc = useServiceOptional(DocService)?.doc;
  const ws = useServiceOptional(WorkspaceService)?.workspace;
  const editor = useServiceOptional(EditorSettingService)?.editorSetting;
  const live = useLiveData(docSrc(type, doc));
  const full = useLiveData(
    type === "pageWidth" && editor ? editor.settings$ : null,
  )?.fullWidthLayout;
  if (type === "text" || type === "number")
    return <InputField {...p} numeric={type === "number"} />;
  if (type === "journal") return <JournalField readonly={readonly} />;
  if (type === "checkbox") {
    const on = value === "true";
    return (
      <UI.PropertyValue
        onClick={(e) => {
          stop(e);
          if (!readonly) onChange(on ? "false" : "true");
        }}
      >
        <UI.Checkbox checked={on} disabled={readonly} onChange={() => {}} />
      </UI.PropertyValue>
    );
  }
  if (type === "date") {
    const iso =
      typeof value === "string" && ISO.test(value) ? value : undefined;
    const cell = (
      <UI.PropertyValue isEmpty={!iso} readonly={readonly}>
        {iso ? dFmt(iso) : <UI.PlaceholderText>{t[PH]()}</UI.PlaceholderText>}
      </UI.PropertyValue>
    );
    return readonly ? (
      cell
    ) : (
      <UI.Menu items={<DatePicker value={iso} onChange={onChange} />}>
        {cell}
      </UI.Menu>
    );
  }
  if (!doc) return null;
  if (type === "tags")
    return (
      <TagsField docId={doc.id} hideEmpty={hideEmpty} readonly={readonly} />
    );
  if (type === "template") {
    const set = (v: boolean) =>
      !readonly && void doc.record.setTemplateState(v);
    return (
      <UI.PropertyValue onClick={() => set(!live)} readonly>
        <UI.Checkbox
          data-testid="toggle-template-checkbox"
          checked={Boolean(live)}
          onChange={(e) => set(e.target.checked)}
          onClick={stop}
          disabled={readonly}
        />
      </UI.PropertyValue>
    );
  }
  if (type === "createdAt" || type === "updatedAt") {
    const ts = live?.[type === "updatedAt" ? "updatedDate" : "createDate"];
    return (
      <UI.Tooltip content={ts ? i18nTime(ts) : null} side="top" align="end">
        <UI.PropertyValue isEmpty={!ts}>
          {ts ? rDay(ts) : null}
        </UI.PropertyValue>
      </UI.Tooltip>
    );
  }
  if (type === "createdBy" || type === "updatedBy") {
    return (
      <UI.PropertyValue readonly>
        {ws?.flavour !== "local" ? (
          <Author doc={doc.record} updated={type === "updatedBy"} />
        ) : (
          <span>{t["com.myoxus.page-properties.local-user"]()}</span>
        )}
      </UI.PropertyValue>
    );
  }
  if (!spec.options) return null;
  const items: UI.RadioItem[] = spec.options.map(([v, k, testId]) => ({
    value: v,
    label: t.t(k),
    testId,
  }));
  const val =
    type === "edgelessTheme"
      ? live || "system"
      : type === "pageWidth"
        ? (live ?? (full ? "fullWidth" : "standard"))
        : live;
  return (
    <UI.PropertyValue hoverable={false} readonly={readonly}>
      <PropertyRadioGroup
        value={val}
        onChange={(n) => applyRadio(type, n, doc, t, onChange)}
        items={items}
        disabled={readonly}
      />
    </UI.PropertyValue>
  );
}

const TagChip = ({ tag }: { tag: Tag }) => (
  <StackProperty
    icon={<UI.ColorSwatch tagColorRole={useLiveData(tag.color$)} />}
  >
    {useLiveData(tag.value$)}
  </StackProperty>
);

const ListTagChip = ({ tag }: { tag: Tag }) => {
  const color = useLiveData(tag.color$);
  const label = useLiveData(tag.value$);
  return (
    <UI.BadgeListItem maxWidth="10.5rem" shrinkable>
      <UI.Badge
        prefix={<UI.ColorSwatch tagColorRole={color} />}
        title={label}
        truncate
      >
        {label}
      </UI.Badge>
    </UI.BadgeListItem>
  );
};

const TagOverflowName = ({ tag }: { tag: Tag }) => (
  <span>{useLiveData(tag.value$)}</span>
);

const ListTagsOverflowChip = ({ tags }: { tags: readonly Tag[] }) => (
  <UI.BadgeListItem fixed>
    <UI.Tooltip
      content={
        <UI.Stack gap={0}>
          {tags.map((tag) => (
            <TagOverflowName key={tag.id} tag={tag} />
          ))}
        </UI.Stack>
      }
    >
      <UI.Badge fixed>{`+${tags.length}`}</UI.Badge>
    </UI.Tooltip>
  </UI.BadgeListItem>
);

/** Generic schema-driven explorer list/card cell renderer. */
export function PropertyListCell({
  type,
  doc,
  value,
  propertyInfo: info,
}: { type: PT } & LP) {
  const t = useI18n();
  const spec = D.PROPERTY_SPECS[type];
  const scopeTagId = useContext(DocExplorerContext)?.scopeTagId;
  const rowView = useContext(DocExplorerRowViewContext);
  const live = useLiveData(
    docSrc(
      type,
      doc,
      useServiceOptional(TagService)?.tagList,
      useServiceOptional(JournalService),
    ),
  );
  if (type === "tags") {
    const tags: Tag[] = ((live ?? []) as Tag[]).filter(
      (tag) => tag.id !== scopeTagId,
    );
    if (tags.length === 0) return null;
    if (rowView.view === "list") {
      const maxVisible = rowView.density === "medium" ? 1 : 2;
      const visibleTags = tags.slice(0, maxVisible);
      const remainingTags = tags.slice(maxVisible);
      return (
        <UI.BadgeList data-myoxus-ui-role="doc-list-tags" wrap="nowrap">
          {visibleTags.map((tag) => (
            <ListTagChip key={tag.id} tag={tag} />
          ))}
          {remainingTags.length > 0 ? (
            <ListTagsOverflowChip tags={remainingTags} />
          ) : null}
        </UI.BadgeList>
      );
    }
    const over = tags.length > 4;
    return (
      <>
        {tags.slice(0, over ? 3 : 4).map((tag) => (
          <TagChip key={tag.id} tag={tag} />
        ))}
        {over && (
          <StackProperty icon={null}>
            <span>+{tags.length - 3}</span>
            <span> {t["Tags"]()}</span>
          </StackProperty>
        )}
      </>
    );
  }
  if (type === "createdBy" || type === "updatedBy")
    return (
      <Author
        doc={doc}
        updated={type === "updatedBy"}
        inline={rowView.view !== "card"}
        hideEmpty={rowView.view === "card"}
      />
    );
  if (type === "createdAt" || type === "updatedAt") {
    const ts = live?.[type === "updatedAt" ? "updatedDate" : "createDate"];
    if (ts == null) return null;
    const lbl = t.t(spec.name),
      rel = i18nTime(ts, { relative: true }),
      abs = i18nTime(ts);
    const tip = cap(
      t.t(type === "updatedAt" ? "updated at" : "created at", { time: abs }),
    );
    return (
      <UI.Tooltip content={tip}>
        <UI.SurfaceListMeta
          aria-label={`${lbl}: ${rel}`}
          title={`${lbl}: ${abs}`}
          layout="inline"
        >
          <UI.MyoxusText component="span" typographySlot="body-small" truncate>
            {rel}
          </UI.MyoxusText>
        </UI.SurfaceListMeta>
      </UI.Tooltip>
    );
  }
  let text: any = null;
  if (type === "checkbox") text = value ? info?.name || t["unnamed"]() : null;
  else if (type === "text") text = value ? String(value) : null;
  else if (type === "number")
    text = value === 0 || Boolean(value) ? value : null;
  else if (type === "date") text = value ? dFmt(value) : null;
  else if (type === "journal") text = live ? dFmt(live) : null;
  else if (type === "docPrimaryMode")
    text = t[live === "edgeless" ? "Edgeless" : "Page"]();
  else if (type === "template") text = live ? t["Template"]() : null;
  else {
    const opt = spec.options?.find((o) => o[0] === live) ?? spec.options?.[0];
    text = opt ? t.t(opt[1]) : null;
  }
  if (text === null) return null;
  const Icon =
    type === "text"
      ? I.TextTypeIcon
      : type === "docPrimaryMode"
        ? live === "edgeless"
          ? I.EdgelessIcon
          : I.PageIcon
        : spec.icon;
  return <StackProperty icon={<Icon />}>{text}</StackProperty>;
}

/** Tag-group header action menu for editing, archiving, or deleting a tag group. */
export function TagsGroupActions({ groupId }: { groupId: string }) {
  const t = useI18n();
  const svcs = useServices({ TagService, WorkbenchService });
  const cmds = useWorkspaceTagCommands();
  const colors = useWorkspaceTagColorOptions();
  const canEdit = useGuard("Workspace_CreateDoc", undefined, {
    revalidate: "if-missing",
  });
  const canDel = useGuard("Workspace_Properties_Delete", undefined, {
    revalidate: "if-missing",
  });
  const tag$ = useMemo(
    () => svcs.tagService.tagList.tagByTagId$(groupId),
    [groupId, svcs.tagService],
  );
  const tag = useLiveData(tag$);
  const ready =
    useLiveData(svcs.tagService.tagList.catalogState$).status === "ready";
  const data = {
    id: groupId,
    name: useLiveData(tag?.value$) ?? "",
    color: useLiveData(tag?.color$) ?? "tag.grey",
    description: useLiveData(tag?.description$) ?? "",
    archived: useLiveData(tag?.archived$) ?? false,
  };
  if (!tag || !ready) return null;
  const aria = `${data.name || t["Untitled"]()}: ${t["com.myoxus.common.open-menu"]()}`;
  const more = <I.MoreHorizontalIcon />;
  return (
    <TagEditMenu
      colors={colors}
      canEdit={canEdit}
      canDeletePermanently={canDel}
      jumpToTag={(id = tag.id) =>
        id && svcs.workbenchService.workbench.openTag(id)
      }
      onTagUpdate={(_id, m) => cmds.updateTag(tag.id, m)}
      onTagArchive={(id) => void cmds.archiveTags([id])}
      onTagDeletePermanently={(id) => cmds.deleteTagPermanently(id)}
      onTagRestore={(id) => void cmds.restoreTag(id)}
      tag={data}
    >
      <UI.IconButton aria-label={aria} icon={more} size="small" />
    </TagEditMenu>
  );
}

/** Generic schema-driven group header for explorer grouping. */
export function PropertyGroupHeader(p: { type: PT } & GH) {
  const { type, groupId, docCount, interactive = true } = p;
  const t = useI18n();
  const isTag = type === "tags";
  const tl = useServiceOptional(TagService)?.tagList;
  const tag$ = useMemo(
    () => (isTag && tl ? tl.tagByTagId$(groupId) : null),
    [groupId, isTag, tl],
  );
  const tag = useLiveData(tag$);
  const name = useLiveData(tag?.value$);
  const tagRole = useLiveData(tag?.color$) ?? "tag.grey";
  const arch = useLiveData(tag?.archived$);
  let body: React.ReactNode = isTag
    ? tag
      ? name
      : t["com.myoxus.page.display.grouping.group-by-tag.untagged"]()
    : D.formatGroupLabel(type, groupId, t);
  if (type === "createdBy" || type === "updatedBy")
    body = <PublicUserLabel id={groupId} showName={false} align="center" />;
  else if (type === "createdAt" || type === "updatedAt")
    body = groupId
      ? cap(rDay(groupId))
      : type === "updatedAt"
        ? t["com.myoxus.all-docs.group.updated-at.never-updated"]()
        : "No Date";
  const role = tag ? tagRole : "tag.grey";
  const icon = isTag ? <UI.ColorSwatch tagColorRole={role} /> : undefined;
  const actions =
    isTag && tag && interactive ? <TagsGroupActions groupId={groupId} /> : null;
  const status =
    isTag && tag && arch ? (
      <UI.Badge prefix={<I.ArchiveIcon />}>
        {t["com.myoxus.tags.status.archived"]()}
      </UI.Badge>
    ) : undefined;
  return (
    <PlainTextDocGroupHeader
      groupId={groupId}
      docCount={docCount}
      icon={icon}
      actions={actions ?? undefined}
      status={status}
    >
      {body}
    </PlainTextDocGroupHeader>
  );
}

function DateBtn({ ref, value, onPick, onClose, isDraft }: any) {
  const [open, setOpen] = useState(false);
  const set = (v: boolean) => {
    setOpen(v);
    if (!v) onClose?.();
  };
  useImperativeHandle(ref, () => ({ changeOpen: set }));
  const pick = (d: string) => {
    onPick(d);
    set(false);
  };
  const dp = <DatePicker value={value || undefined} onChange={pick} />;
  return (
    <FilterValueMenu
      isDraft={isDraft}
      onDraftCompleted={onClose}
      rootOptions={{ open, onOpenChange: set }}
      items={dp}
    >
      <FVal v={value} />
    </FilterValueMenu>
  );
}

/** Generic schema-driven filter value control for all workspace property types. */
export function PropertyFilterControl(
  p: { type: PT } & D.PropertyFilterControlProps,
) {
  const { type, filter, isDraft, onDraftCompleted: done, onChange } = p;
  const t = useI18n();
  const ref = useRef<UI.MenuRef>(null);
  const [draft, setDraft] = useState(filter.value || "");
  const [menuOpen, setMenuOpen] = useState(false);
  const spec = D.PROPERTY_SPECS[type];
  const fk = spec.filterKind;
  const isIn = fk === "text" || fk === "number";
  const single = filter.method === "after" || filter.method === "before";
  const [a, b] = filter.value?.split(",") ?? [];
  const sel = filter.value?.split(",").filter(Boolean) ?? [];
  const skip =
    isIn || fk === "tags"
      ? filter.method === "is-not-empty" || filter.method === "is-empty"
      : fk === "date" && !single && filter.method !== "between";
  const emit = (value: string) => onChange?.({ ...filter, value });
  useEffect(() => setDraft(filter.value || ""), [filter.value]);
  useEffect(() => {
    if (isDraft && skip) done?.();
    else if (isDraft && isIn) setMenuOpen(true);
    else if (isDraft && (fk === "tags" || fk === "member"))
      ref.current?.changeOpen(true);
  }, [done, fk, isDraft, isIn, skip]);
  if (fk === "date") {
    if (single)
      return (
        <DateBtn isDraft={isDraft} value={a} onPick={emit} onClose={done} />
      );
    if (filter.method !== "between") return null;
    const mk =
      (i: 0 | 1) =>
      ({ onDraftCompleted: d, menuRef: r }: any) => {
        const pick = (v: string) =>
          emit(i ? `${a || ""},${v}` : `${v},${b || ""}`);
        return <DateBtn ref={r} value={i ? b : a} onPick={pick} onClose={d} />;
      };
    const sep = <UI.PlaceholderText key="s">&nbsp;-&nbsp;</UI.PlaceholderText>;
    return (
      <FilterOptionsGroup
        isDraft={isDraft}
        onDraftCompleted={done}
        items={[mk(0), sep, mk(1)]}
      />
    );
  }
  if (fk === "tags" || fk === "member") {
    if (skip) return null;
    const upd = (ids: string[]) => emit(ids.join(","));
    const sh = { placeholder: <FVal />, ref, onEditorClose: done };
    if (fk === "member")
      return <MemberSelectorInline {...sh} selected={sel} onChange={upd} />;
    return (
      <WorkspaceTagsInlineEditor
        {...sh}
        selectedTags={sel}
        commit={upd}
        tagMode="inline-tag"
      />
    );
  }
  if ((!isIn && fk !== "boolean" && fk !== "options") || (isIn && skip))
    return null;
  const save = () => draft !== (filter.value || "") && emit(draft);
  const opts =
    fk === "boolean"
      ? B_OPTS
      : (spec.options ?? []).map(([v, k]) => [v, t.t(k)] as const);
  const cur =
    opts.find((o) => o[0] === filter.value) ?? opts[fk === "boolean" ? 1 : 0];
  const onEnter = () => {
    save();
    setMenuOpen(false);
    done?.();
  };
  const onInputKeyDown = (event: React.KeyboardEvent<HTMLInputElement>) => {
    if (event.key === "Escape") {
      event.preventDefault();
      event.stopPropagation();
      setDraft(filter.value || "");
      setMenuOpen(false);
      done?.();
    }
  };
  const iType = fk === "number" ? "number" : undefined;
  const items = isIn ? (
    <UI.Input
      autoFocus
      autoSelect
      inputMode={fk === "number" ? "decimal" : undefined}
      type={iType}
      value={draft}
      onChange={setDraft}
      onEnter={onEnter}
      onKeyDown={onInputKeyDown}
    />
  ) : (
    opts.map(([v, l]) => (
      <UI.MenuItem key={v} selected={v === cur?.[0]} onClick={() => emit(v)}>
        {l}
      </UI.MenuItem>
    ))
  );
  return (
    <FilterValueMenu
      isDraft={isDraft}
      onDraftCompleted={done}
      contentOptions={isIn ? { onPointerDownOutside: save } : undefined}
      rootOptions={
        isIn
          ? { open: menuOpen, onOpenChange: setMenuOpen, onClose: done }
          : undefined
      }
      items={items}
    >
      {isIn ? <FVal v={filter.value} /> : <span>{cur?.[1] ?? ""}</span>}
    </FilterValueMenu>
  );
}

const bv = (t: PT) => (p: PV) => <PropertyValueField type={t} {...p} />;
const bc = (t: PT) => (p: LP) => <PropertyListCell type={t} {...p} />;
const bg = (t: PT) => (p: GH) => <PropertyGroupHeader type={t} {...p} />;
const bf = (t: PT) => (p: D.PropertyFilterControlProps) => (
  <PropertyFilterControl type={t} {...p} />
);

/** Public property descriptor registry consumed by document headers, filters, and explorers. */
export const WorkspacePropertyTypes = Object.fromEntries(
  Object.entries(D.PROPERTY_SPECS).map(([k, s]) => {
    const t = k as PT;
    return [
      t,
      {
        ...s,
        value: t === "unknown" ? undefined : bv(t),
        docListProperty: s.showInDocList ? bc(t) : undefined,
        groupHeader: s.allowInGroupBy ? bg(t) : undefined,
        filterValue: s.filterKind === "none" ? undefined : bf(t),
        groupActions: t === "tags" ? TagsGroupActions : undefined,
      },
    ];
  }),
) as unknown as { [K in PT]: D.WorkspacePropertyTypeDescriptor<K> };
export const isSupportedWorkspacePropertyType = (t?: string): t is PT =>
  Boolean(t && t !== "unknown" && t in WorkspacePropertyTypes);
export const TextFilterValue = bf("text");
export const TagsDocListProperty = bc("tags");
export const TagsFilterValue = bf("tags");
export const TagsGroupHeader = bg("tags");
export const CreateAtDocListProperty = bc("createdAt");
export const CreatedAtFilterValue = bf("createdAt");
export const CreatedAtGroupHeader = bg("createdAt");
export const UpdatedAtDocListProperty = bc("updatedAt");
export const UpdatedAtFilterValue = bf("updatedAt");
export const UpdatedAtGroupHeader = bg("updatedAt");
export const CreatedByDocListInlineProperty = bc("createdBy");
export const UpdatedByDocListInlineProperty = bc("updatedBy");
export const CreatedByUpdatedByFilterValue = bf("createdBy");
export const ModifiedByGroupHeader = bg("createdBy");
export const EdgelessThemeDocListProperty = bc("edgelessTheme");
export const EdgelessThemeFilterValue = bf("edgelessTheme");
export const EdgelessThemeGroupHeader = bg("edgelessTheme");
export const PageWidthDocListProperty = bc("pageWidth");
export const PageWidthFilterValue = bf("pageWidth");
export const PageWidthGroupHeader = bg("pageWidth");
export const TemplateValue = bv("template");
export const TemplateDocListProperty = bc("template");
export const TemplateFilterValue = bf("template");
export const TemplateGroupHeader = bg("template");
export const JournalValue = bv("journal");
