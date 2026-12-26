import { DocumentHeaderMenuButton } from "@myoxus/core/components/document-header-menu";
import { useRegisterCopyLinkCommands } from "@myoxus/core/components/hooks/myoxus/use-register-copy-link-commands";
import { getDocumentHeaderActionVariant } from "@myoxus/core/editor/virgultum/doc-header/action-variant";
import { FavoriteButton } from "@myoxus/core/editor/virgultum/doc-header/favorite";
import { PublicStatusButton } from "@myoxus/core/editor/virgultum/doc-header/public-status";
import { EditorModeSwitch } from "@myoxus/core/editor/virgultum/mode-switch";
import { DocService } from "@myoxus/core/modules/doc";
import { DocDisplayMetaService } from "@myoxus/core/modules/doc-display-meta";
import { EditorService } from "@myoxus/core/modules/editor";
import {
  JOURNAL_DATE_FORMAT,
  JournalService,
} from "@myoxus/core/modules/journal";
import { OrganizeService } from "@myoxus/core/modules/organize";
import { TemplateDocService } from "@myoxus/core/modules/template-doc";
import {
  ViewIcon,
  ViewTitle,
  WorkbenchLink,
  WorkbenchService,
} from "@myoxus/core/modules/workbench";
import type { Workspace } from "@myoxus/core/modules/workspace";
import type { MyoxusDNDData } from "@myoxus/core/types/dnd";
import { useI18n } from "@myoxus/i18n";
import { EditIcon, EyeIcon, SplitViewIcon } from "@myoxus/icons/react";
import { useLiveData, useService } from "@myoxus/infra";
import { track } from "@myoxus/track";
import {
  Badge,
  Group,
  IconButton,
  Text,
  useDraggable,
  WorkbenchDocumentHeaderDragPreview,
  WorkbenchDocumentHeaderRoot,
  WorkbenchHeaderContextPath,
  WorkbenchHeaderFrame,
} from "@myoxus/ui-facade";
import type { Store } from "@virgultum/editor/store";
import dayjs from "dayjs";
import {
  type HTMLAttributes,
  type MouseEvent,
  memo,
  useCallback,
  useEffect,
  useMemo,
  useState,
} from "react";

import { JournalWorkbenchHeader } from "../journals/journal-workbench-header";

export interface PageHeaderProps {
  page: Store;
  workspace: Workspace;
  permissionReadonly?: boolean;
}

const TemplateBadge = memo(function TemplateBadge({
  className,
  ...props
}: HTMLAttributes<HTMLDivElement>) {
  const t = useI18n();
  const doc = useService(DocService).doc;
  const docKind = useLiveData(doc.record.docKind$);

  if (docKind === "guide") {
    return null;
  }

  return (
    <Badge
      {...props}
      tone="info"
      className={className}
      data-myoxus-ui-role="workbench-document-template-badge"
    >
      {t["Template"]()}
    </Badge>
  );
});

const TemplateMark = memo(function TemplateMark(
  props: HTMLAttributes<HTMLDivElement>,
) {
  const doc = useService(DocService).doc;
  const templateDocService = useService(TemplateDocService);
  const isTemplate = useLiveData(templateDocService.list.isTemplate$(doc.id));

  // Avoid subscribing ordinary non-template document headers to the full
  // workspace metadata index stream.
  if (!isTemplate) {
    return null;
  }

  return <TemplateBadge {...props} />;
});

export function JournalPageHeader({ page }: PageHeaderProps) {
  const journalService = useService(JournalService);
  const docDisplayMetaService = useService(DocDisplayMetaService);
  const workbench = useService(WorkbenchService).workbench;
  const i18n = useI18n();

  const title = i18n.t(useLiveData(docDisplayMetaService.title$(page.id)));
  const journalDate = useLiveData(journalService.journalDate$(page.id));
  const dateString = (journalDate ? dayjs(journalDate) : dayjs()).format(
    JOURNAL_DATE_FORMAT,
  );

  const openJournal = useCallback(
    (date: string) => {
      const docs = journalService.getJournalsByDate(date);
      if (docs.length > 0) {
        workbench.openDoc(docs[0].id, { at: "active" });
        return;
      }
      workbench.open(`/journals?date=${date}`, { at: "active" });
    },
    [journalService, workbench],
  );

  return (
    <JournalWorkbenchHeader
      dateString={dateString}
      title={title}
      onDateChange={openJournal}
    />
  );
}

export function useDocumentBreadcrumb(pageId: string) {
  const docDisplayMetaService = useService(DocDisplayMetaService);
  const organizeService = useService(OrganizeService);
  const i18n = useI18n();

  const title = i18n.t(useLiveData(docDisplayMetaService.title$(pageId)));
  const folderPath$ = useMemo(
    () => organizeService.folderTree.folderPathNamesForLinkedDoc$(pageId),
    [organizeService, pageId],
  );
  const folderPath = useLiveData(folderPath$);
  const folderIds = useMemo(
    () =>
      folderPath.length > 0
        ? organizeService.folderTree.folderPathForLinkedDoc(pageId)
        : [],
    [folderPath, organizeService, pageId],
  );
  const breadcrumbParents = useMemo(
    () => [
      <Text
        key="all-content"
        component={WorkbenchLink}
        inherit
        to="/all"
        data-testid="header-breadcrumb-all"
      >
        {i18n["All content"]()}
      </Text>,
      ...folderPath.map((folderName, index) => {
        const folderId = folderIds[index];
        return folderId ? (
          <Text
            key={folderId}
            component={WorkbenchLink}
            inherit
            to={`/overview?${new URLSearchParams({ folder: folderId })}`}
            data-testid={`header-breadcrumb-folder-${folderId}`}
          >
            {folderName}
          </Text>
        ) : (
          folderName
        );
      }),
    ],
    [folderIds, folderPath, i18n],
  );

  return { title, breadcrumbParents };
}

export function NormalPageHeader({
  page,
  permissionReadonly = false,
}: PageHeaderProps) {
  const editor = useService(EditorService).editor;
  const currentMode = useLiveData(editor.mode$);
  const primaryMode = useLiveData(editor.doc.primaryMode$);
  const readingMode = useLiveData(editor.readingMode$);
  const workbench = useService(WorkbenchService).workbench;
  const i18n = useI18n();
  const { title, breadcrumbParents } = useDocumentBreadcrumb(page.id);
  const handleOpenSplit = useCallback(() => {
    workbench.openDoc(page.id, { at: "beside" });
  }, [page.id, workbench]);

  const [readingTooltipSuppressed, setReadingTooltipSuppressed] =
    useState(false);

  const handleToggleReadingMode = useCallback(
    (event: MouseEvent<HTMLButtonElement>) => {
      // Pointer clicks leave the cursor over the button while its label flips
      // between Reading and Editing; suppress the tooltip until pointer leave
      // or blur so it never stays stuck open after toggling. Keyboard clicks
      // (event.detail === 0) keep :focus-visible tooltips intact.
      if (event.detail > 0) {
        setReadingTooltipSuppressed(true);
      }
      editor.toggleReadingMode();
    },
    [editor],
  );

  const clearReadingTooltipSuppression = useCallback(() => {
    setReadingTooltipSuppressed(false);
  }, []);

  return (
    <>
      <ViewTitle title={title} />
      <ViewIcon
        icon={
          primaryMode === "presentation"
            ? "presentation"
            : (currentMode ?? "page")
        }
      />
      <WorkbenchHeaderFrame
        data-myoxus-ui-role="workbench-document-header-frame"
        left={<EditorModeSwitch />}
        title={
          <WorkbenchHeaderContextPath
            current={title}
            parents={breadcrumbParents}
          />
        }
        right={
          <Group gap="xs" wrap="nowrap">
            {currentMode === "page" && !permissionReadonly ? (
              <IconButton
                variant={getDocumentHeaderActionVariant(readingMode)}
                aria-pressed={readingMode}
                aria-label={
                  readingMode
                    ? i18n["com.myoxus.editor.reading-mode.toggle-to-editing"]()
                    : i18n["com.myoxus.editor.reading-mode.toggle-to-reading"]()
                }
                tooltip={
                  readingMode
                    ? i18n["com.myoxus.editor.reading-mode.toggle-to-editing"]()
                    : i18n["com.myoxus.editor.reading-mode.toggle-to-reading"]()
                }
                tooltipShortcut={["$mod", "Shift", "E"]}
                tooltipOptions={{
                  disabled: readingTooltipSuppressed,
                }}
                data-testid="header-toggle-reading-mode"
                onClick={handleToggleReadingMode}
                onPointerLeave={clearReadingTooltipSuppression}
                onBlur={clearReadingTooltipSuppression}
              >
                {readingMode ? <EditIcon /> : <EyeIcon />}
              </IconButton>
            ) : null}
            <IconButton
              variant="plain"
              aria-label={i18n[
                "com.myoxus.workbench.split-view.page-menu-open"
              ]()}
              tooltip={i18n["com.myoxus.workbench.split-view.page-menu-open"]()}
              data-testid="header-open-split-view"
              onClick={handleOpenSplit}
            >
              <SplitViewIcon />
            </IconButton>
            <FavoriteButton pageId={page.id} />
            <PublicStatusButton pageId={page.id} />
            <TemplateMark />
            <DocumentHeaderMenuButton page={page} />
          </Group>
        }
      />
    </>
  );
}

export function DetailPageHeader(
  props: PageHeaderProps & {
    onDragging?: (dragging: boolean) => void;
  },
) {
  const { page, workspace, onDragging } = props;
  const journalService = useService(JournalService);
  const isJournal = Boolean(useLiveData(journalService.journalDate$(page.id)));
  const isInTrash = page.meta?.trash;

  useRegisterCopyLinkCommands({
    workspaceMeta: workspace.meta,
    docId: page.id,
  });

  const { dragRef, dragging, CustomDragPreview } = useDraggable<MyoxusDNDData>(
    () => ({
      data: {
        from: { at: "doc-detail:header", docId: page.id },
        entity: { type: "doc", id: page.id },
      },
      canDrag: (args) =>
        !(
          args.element.contains(document.activeElement) &&
          document.activeElement?.tagName === "INPUT"
        ),
      onDragStart: () => {
        track.$.header.$.dragStart();
      },
      dragPreviewPosition: "pointer-outside",
    }),
    [page.id],
  );

  useEffect(() => {
    onDragging?.(dragging);
  }, [dragging, onDragging]);

  const header =
    isJournal && !isInTrash ? (
      <JournalPageHeader {...props} />
    ) : (
      <NormalPageHeader {...props} />
    );

  return (
    <>
      <WorkbenchDocumentHeaderRoot ref={dragRef} dragging={dragging}>
        {header}
      </WorkbenchDocumentHeaderRoot>
      <CustomDragPreview>
        <WorkbenchDocumentHeaderDragPreview>
          {header}
        </WorkbenchDocumentHeaderDragPreview>
      </CustomDragPreview>
    </>
  );
}
