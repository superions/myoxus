// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

import { useGuard } from "@myoxus/core/components/guard";
import { useSystemOnline } from "@myoxus/core/components/hooks/use-system-online";
import { WorkspaceDialogService } from "@myoxus/core/modules/dialogs";
import { type DocRecord, DocsService } from "@myoxus/core/modules/doc";
import { DocumentMetadataCacheService } from "@myoxus/core/modules/document-metadata/services/document-metadata-cache";
import { CompatibleFavoriteItemsAdapter } from "@myoxus/core/modules/favorite";
import { GuardService } from "@myoxus/core/modules/permissions";
import { TemplateDocService } from "@myoxus/core/modules/template-doc";
import { WorkbenchService } from "@myoxus/core/modules/workbench";
import { WorkspaceService } from "@myoxus/core/modules/workspace";
import { UserFriendlyError } from "@myoxus/error";
import { WorkspaceContentResourceKindType } from "@myoxus/graphql";
import { type I18nString, useI18n } from "@myoxus/i18n";
import {
  ArchiveRestoreIcon,
  BookTemplateIcon,
  DeleteIcon,
  DuplicateIcon,
  InformationIcon,
  MoreVerticalIcon,
  OpenInNewIcon,
  SplitViewIcon,
} from "@myoxus/icons/react";
import {
  type LiveData,
  useLiveData,
  useService,
  useServiceOptional,
} from "@myoxus/infra";
import track from "@myoxus/track";
import * as UI from "@myoxus/ui-facade";
import {
  type FC,
  memo,
  type MouseEvent,
  useCallback,
  useContext,
  useMemo,
  useRef,
  useState,
} from "react";

import { useDocumentOperations } from "../../hooks/myoxus/use-document-operations";
import { IsFavoriteIcon } from "../../pure/icons";
import { WorkspaceContentOperationMenuItems } from "../../workspace-content-operation/menu-items";
import { AllDocsPublicStatusAction } from "../docs-view/public-status-action";
import {
  DocExplorerContext,
  type DocExplorerContextType,
  type QuickActionFlag,
} from "./explorer-model";

export interface QuickActionProps extends UI.IconButtonProps {
  doc: DocRecord;
}
export type QuickActionKey = QuickActionFlag;
export type QuickAction = {
  Component: FC<QuickActionProps>;
  disabled?: boolean;
  key: QuickActionKey;
  name: I18nString;
  /**
   * When true, the action component owns its own dynamic tooltip and trigger
   * menu so `QuickActionBar` does not wrap it in a duplicate outer `<Tooltip>`.
   */
  selfManagedTooltip?: boolean;
};

type Translator = ReturnType<typeof useI18n>;
type ConfirmFn = ReturnType<typeof UI.useConfirmModal>["openConfirmModal"];

function useGuardedRunner() {
  const t = useI18n();
  const guard = useService(GuardService);
  return async (
    cap: "Doc_Delete" | "Doc_Trash",
    docId: string,
    work: () => Promise<void>,
  ) => {
    if (!(await guard.can(cap, docId))) {
      UI.notify({ title: t["com.myoxus.no-permission"]() });
      return;
    }
    await work();
  };
}

const ERROR_CONFIRM_BTN = { variant: "error" } as const;

function askTrashModal(
  rec: DocRecord,
  t: Translator,
  open: ConfirmFn,
  onAccept: () => Promise<void>,
) {
  track.allDocs.list.docMenu.deleteDoc();
  open({
    cancelText: t["com.myoxus.confirmModal.button.cancel"](),
    confirmButtonOptions: ERROR_CONFIRM_BTN,
    confirmText: t.Delete(),
    description: t["com.myoxus.moveToTrash.confirmModal.description"]({
      title: rec.title$.value || t["Untitled"](),
    }),
    onConfirm: onAccept,
    title: t["com.myoxus.moveToTrash.confirmModal.title"](),
  });
}

function QuickTrigger({
  flag,
  onClick,
  perform,
  ...btn
}: UI.IconButtonProps & {
  flag: keyof DocExplorerContextType;
  perform: () => void;
}) {
  const ctx = useContext(DocExplorerContext);
  const visible = useLiveData(ctx[flag] as LiveData<boolean | undefined>);
  if (!visible) return null;
  return (
    <UI.IconButton
      {...btn}
      onClick={(ev: MouseEvent<HTMLButtonElement>) => {
        onClick?.(ev);
        ev.preventDefault();
        ev.stopPropagation();
        perform();
      }}
    />
  );
}

function openDocInWorkbench(
  wb: WorkbenchService["workbench"],
  docId: string,
  at: "new-tab" | "tail",
) {
  track.allDocs.list.doc.openDoc();
  if (at === "tail") track.allDocs.list.docMenu.openInSplitView();
  else track.allDocs.list.docMenu.openInNewTab();
  wb.openDoc(docId, { at });
}

const makePlacement = (at: "new-tab" | "tail") =>
  memo(({ doc, ...btn }: QuickActionProps) => {
    const wb = useService(WorkbenchService).workbench;
    const split = at === "tail";
    return (
      <QuickTrigger
        {...btn}
        flag={split ? "quickSplit$" : "quickTab$"}
        icon={split ? <SplitViewIcon /> : <OpenInNewIcon />}
        perform={() => openDocInWorkbench(wb, doc.id, at)}
      />
    );
  });

const QuickFavorite = memo(({ doc, ...btn }: QuickActionProps) => {
  const fav = useService(CompatibleFavoriteItemsAdapter);
  const active = useLiveData(fav.isFavorite$(doc.id, "doc"));
  return (
    <QuickTrigger
      {...btn}
      data-testid="doc-list-operation-favorite"
      flag="quickFavorite$"
      icon={<IsFavoriteIcon favorite={active} />}
      perform={() => {
        track.allDocs.list.docMenu.toggleFavorite();
        fav.toggle(doc.id, "doc");
      }}
    />
  );
});

const QuickPublicStatus = memo(({ doc }: QuickActionProps) => {
  const visible = useLiveData(
    useContext(DocExplorerContext).quickPublicStatus$,
  );
  if (!visible) return null;
  return <AllDocsPublicStatusAction docId={doc.id} />;
});

const QuickSelect = memo(({ doc, ...btn }: QuickActionProps) => {
  const t = useI18n();
  const ctx = useContext(DocExplorerContext);
  const chosen = useLiveData(ctx.selectedDocIds$);
  const checked = chosen.includes(doc.id);
  const label = t["com.myoxus.all-docs.quick-action.select"]();
  return (
    <QuickTrigger
      {...btn}
      aria-label={label}
      flag="quickSelect$"
      icon={
        <UI.Checkbox
          aria-label={label}
          checked={checked}
          data-myoxus-ui-role="quick-action-passive-checkbox"
          onChange={() => {}}
        />
      }
      perform={() => {
        ctx.selectMode$?.next(true);
        ctx.selectedDocIds$.next(
          checked ? chosen.filter((id) => id !== doc.id) : [...chosen, doc.id],
        );
      }}
    />
  );
});

function makeDocMutationQuick(mode: "delete-permanent" | "restore" | "trash") {
  return memo(({ doc, ...btn }: QuickActionProps) => {
    const t = useI18n();
    const guarded = useGuardedRunner();
    const { openConfirmModal } = UI.useConfirmModal();
    const ops = useDocumentOperations();
    if (mode === "restore") {
      return (
        <QuickTrigger
          {...btn}
          data-testid="restore-page-button"
          flag="quickRestore$"
          icon={<ArchiveRestoreIcon />}
          perform={() =>
            void guarded("Doc_Delete", doc.id, async () => {
              await ops.restoreFromTrash(doc.id);
              UI.notify({
                title: t["com.myoxus.toastMessage.restored"]({
                  title: doc.title$.value || t["Untitled"](),
                }),
              });
            }).catch(console.error)
          }
        />
      );
    }
    const isPerm = mode === "delete-permanent";
    return (
      <QuickTrigger
        {...btn}
        data-testid={isPerm ? "delete-page-button" : "doc-list-operation-trash"}
        flag={isPerm ? "quickDeletePermanently$" : "quickTrash$"}
        icon={<DeleteIcon />}
        variant="danger"
        perform={() => {
          if (isPerm) {
            return openConfirmModal({
              cancelText: t["Cancel"](),
              confirmButtonOptions: ERROR_CONFIRM_BTN,
              confirmText: t["com.myoxus.trashOperation.delete"](),
              description: t["com.myoxus.trashOperation.deleteDescription"](),
              onConfirm: () =>
                guarded("Doc_Delete", doc.id, async () => {
                  await ops.permanentlyDeletePage(doc.id);
                  UI.notify({
                    title: t["com.myoxus.toastMessage.permanentlyDeleted"](),
                  });
                }),
              title: `${t["com.myoxus.trashOperation.deletePermanently"]()}?`,
            });
          }
          if (!doc) return;
          askTrashModal(doc, t, openConfirmModal, async () => {
            try {
              await guarded("Doc_Trash", doc.id, () => ops.moveToTrash(doc));
            } catch (err) {
              console.error(err);
              const ufe = UserFriendlyError.fromAny(err);
              UI.notify({
                title: t.t(`error.${ufe.name}`, ufe.message, ufe.data),
              });
            }
          });
        }}
      />
    );
  });
}

export const QuickDeletePermanently = makeDocMutationQuick("delete-permanent");

const REGISTRY: ReadonlyArray<
  [QuickActionKey, string, FC<QuickActionProps>, boolean?, boolean?]
> = [
  ["quickFavorite", "favorite", QuickFavorite],
  ["quickPublicStatus", "public-status", QuickPublicStatus, undefined, true],
  ["quickTrash", "trash", makeDocMutationQuick("trash")],
  ["quickSplit", "split", makePlacement("tail")],
  ["quickTab", "tab", makePlacement("new-tab")],
  ["quickSelect", "select", QuickSelect],
  [
    "quickDeletePermanently",
    "delete-permanently",
    QuickDeletePermanently,
    true,
  ],
  ["quickRestore", "restore", makeDocMutationQuick("restore"), true],
];

export const quickActions: QuickAction[] = REGISTRY.map(
  ([key, slug, Component, disabled, selfManagedTooltip]) => ({
    Component,
    disabled,
    key,
    name: `com.myoxus.all-docs.quick-action.${slug}` as I18nString,
    selfManagedTooltip,
  }),
);
export const listQuickActions = quickActions.filter(
  (entry) => entry.key !== "quickSelect",
);

const DocInfo = ({ docId }: { docId: string }) => {
  const i18n = useI18n();
  const workspaceDialogService = useService(WorkspaceDialogService);
  return (
    <UI.MenuItem
      data-testid="doc-list-operation-info"
      onClick={() => {
        if (!docId) return;
        track.allDocs.list.docMenu.openDocInfo();
        workspaceDialogService.open("doc-info", { docId });
      }}
      prefixIcon={<InformationIcon />}
    >
      {i18n["com.myoxus.page-properties.page-info.view"]()}
    </UI.MenuItem>
  );
};

/** Overflow menu items for document rows and cards in the unified explorer. */
export const MoreMenuContent = (props: { docId: string }) => {
  const { docId } = props;
  const i18n = useI18n();
  const fav = useService(CompatibleFavoriteItemsAdapter);
  const wb = useService(WorkbenchService).workbench;
  const workspace = useServiceOptional(WorkspaceService)?.workspace;
  const doc = useLiveData(useService(DocsService).list.doc$(docId));
  const templateDocService = useServiceOptional(TemplateDocService);
  const metadataCache = useServiceOptional(DocumentMetadataCacheService);
  const online = useSystemOnline();
  const starred = useLiveData(fav.isFavorite$(docId, "doc"));
  const isTemplate = Boolean(useLiveData(doc?.isTemplate$ ?? null));
  const docKind = useLiveData(doc?.docKind$ ?? null);
  const confirmedEditorKind = useLiveData(doc?.confirmedEditorKind$ ?? null);
  const templateAttribution = useLiveData(doc?.templateAttribution$ ?? null);
  const templateOrigins = useLiveData(
    templateDocService?.list.templateOrigins$ ?? null,
  );
  useLiveData(
    useMemo(() => metadataCache?.watchIndexRows() ?? null, [metadataCache]),
  );
  const indexRow = metadataCache?.getIndexRowByExternalId(docId);
  const canUpdate = useGuard("Doc_Update", docId);
  const canTrash = useGuard("Doc_Trash", docId);
  const { duplicate, moveToTrash } = useDocumentOperations();
  const { openConfirmModal } = UI.useConfirmModal();
  const [templateBusy, setTemplateBusy] = useState(false);
  const templateBusyRef = useRef(false);
  const openAt = (at: "new-tab" | "tail") => openDocInWorkbench(wb, docId, at);
  const isCloudOffline = workspace?.flavour !== "local" && !online;
  const isGuide = indexRow?.templateState === "guide";
  const resolvedOrigin =
    templateAttribution?.origin ??
    templateOrigins?.get(docId) ??
    indexRow?.templateOrigin ??
    undefined;
  const isManagedTemplate =
    isTemplate &&
    (Boolean(resolvedOrigin && resolvedOrigin !== "custom") ||
      indexRow?.templateState === "seeded" ||
      isGuide);
  const hideTemplateAction =
    confirmedEditorKind === "workbook" || docKind === "overview" || isGuide;
  const templateActionDisabled =
    !doc ||
    !canUpdate ||
    confirmedEditorKind === null ||
    isManagedTemplate ||
    isCloudOffline ||
    templateBusy;
  const toggleTemplateMark = useCallback(async () => {
    if (templateActionDisabled || templateBusyRef.current) return;
    templateBusyRef.current = true;
    setTemplateBusy(true);
    try {
      await doc.setTemplateState(!isTemplate);
      templateDocService?.invalidateTemplateSuggestions();
    } catch {
      UI.notify.error({
        title: i18n["com.myoxus.common.operation-failed"](),
      });
    } finally {
      templateBusyRef.current = false;
      setTemplateBusy(false);
    }
  }, [doc, i18n, isTemplate, templateActionDisabled, templateDocService]);
  return (
    <>
      <UI.MenuItem
        data-testid="doc-list-operation-favorite"
        onClick={() => {
          fav.toggle(docId, "doc");
          track.allDocs.list.docMenu.toggleFavorite();
        }}
        prefixIcon={<IsFavoriteIcon favorite={starred} />}
      >
        {i18n[
          starred
            ? "com.myoxus.favoritePageOperation.remove"
            : "com.myoxus.favoritePageOperation.add"
        ]()}
      </UI.MenuItem>
      <DocInfo {...props} />
      <UI.MenuItem
        onClick={() => openAt("new-tab")}
        prefixIcon={<OpenInNewIcon />}
      >
        {i18n["com.myoxus.workbench.tab.page-menu-open"]()}
      </UI.MenuItem>
      <UI.MenuItem
        onClick={() => openAt("tail")}
        prefixIcon={<SplitViewIcon />}
      >
        {i18n["com.myoxus.workbench.split-view.page-menu-open"]()}
      </UI.MenuItem>
      <UI.MenuItem
        onSelect={() => {
          duplicate(docId, false);
          track.allDocs.list.docMenu.createDoc({ control: "duplicate" });
        }}
        prefixIcon={<DuplicateIcon />}
      >
        {i18n["com.myoxus.header.option.duplicate"]()}
      </UI.MenuItem>
      {!hideTemplateAction ? (
        <UI.MenuItem
          data-testid="doc-list-operation-template"
          disabled={templateActionDisabled}
          prefixIcon={<BookTemplateIcon />}
          onSelect={() => void toggleTemplateMark()}
        >
          {i18n[
            isTemplate
              ? "com.myoxus.text-doc.menu.unmark-template"
              : "com.myoxus.text-doc.menu.mark-template"
          ]()}
        </UI.MenuItem>
      ) : null}
      <WorkspaceContentOperationMenuItems
        selection={{
          resources: [
            { id: docId, kind: WorkspaceContentResourceKindType.Document },
          ],
          type: "resources",
        }}
      />
      <UI.MenuItem
        data-testid="doc-list-operation-trash"
        disabled={!canTrash}
        onClick={() =>
          doc &&
          askTrashModal(doc, i18n, openConfirmModal, async () => {
            await moveToTrash(doc);
          })
        }
        prefixIcon={<DeleteIcon />}
      >
        {i18n["com.myoxus.moveToTrash.title"]()}
      </UI.MenuItem>
    </>
  );
};

export const MoreMenu = ({
  children,
  contentOptions,
  docId,
  ...rest
}: Omit<UI.MenuProps, "items"> & { docId: string }) => (
  <UI.Menu
    {...rest}
    contentOptions={{
      ...contentOptions,
      onClick: (ev) => {
        ev.stopPropagation();
        contentOptions?.onClick?.(ev);
      },
    }}
    items={<MoreMenuContent docId={docId} />}
  >
    {children}
  </UI.Menu>
);

export const MoreMenuButton = ({
  docId,
  iconProps,
  ...menuProps
}: Omit<UI.MenuProps, "children" | "items"> & {
  docId: string;
  iconProps?: UI.IconButtonProps;
}) => {
  const t = useI18n();
  const showMore = useLiveData(
    useContext(DocExplorerContext).showMoreOperation$,
  );
  const { onClick: iconOnClick, ...safeIconProps } = iconProps ?? {};
  const handleTriggerClick: NonNullable<UI.IconButtonProps["onClick"]> = (
    event,
  ) => {
    event.preventDefault();
    event.stopPropagation();
    iconOnClick?.(event);
  };
  if (!showMore) return null;
  return (
    <MoreMenu {...menuProps} docId={docId}>
      <UI.IconButton
        {...safeIconProps}
        aria-label={
          safeIconProps["aria-label"] ?? t["com.myoxus.common.more-actions"]()
        }
        data-testid="doc-list-operation-button"
        icon={<MoreVerticalIcon />}
        onClick={handleTriggerClick}
      />
    </MoreMenu>
  );
};
