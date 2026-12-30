// SPDX-License-Identifier: AGPL-3.0-or-later
import { useExportWorkbook } from "@myoxus/core/components/hooks/myoxus/use-export-page";
import { useGuard } from "@myoxus/core/components/guard";
import { DocumentTagsSidecard } from "./context/document-tags-sidecard";
import { FavoriteButton } from "@myoxus/core/editor/virgultum/doc-header/favorite";
import { WorkbookView } from "@myoxus/core/editor/virgultum/workbook";
import { DocsService } from "@myoxus/core/modules/doc";
import { useHistoryNavigation } from "@myoxus/core/modules/doc-versioning/history-navigation";
import {
  ViewService,
  ViewBody,
  ViewContextSurface,
  ViewHeader,
  ViewIcon,
  ViewTitle,
  WorkbenchService,
  WorkbenchToolLayoutBinding,
} from "@myoxus/core/modules/workbench";
import { WorkspaceService } from "@myoxus/core/modules/workspace";
import { useI18n } from "@myoxus/i18n";
import {
  DownloadIcon,
  HistoryIcon,
  InfoIcon,
  SplitViewIcon,
  TagsIcon,
} from "@myoxus/icons/react";
import { useLiveData, useService } from "@myoxus/infra";
import {
  Badge,
  Button,
  Group,
  Loading,
  IconButton,
  Menu,
  MenuItem,
  SettingsNotice,
  WorkbenchHeaderContextPath,
  WorkbenchHeaderFrame,
} from "@myoxus/ui-facade";
import {
  parseAddress,
  type Rectangle,
  type WorkbookInfo,
} from "@virgultum/content/workbook";
import { lazy, Suspense, useMemo, useCallback, useState } from "react";
import {
  DocumentInfoToolBody,
  DocumentToolContentProvider,
} from "./context/document-context-overview";
import { useDocumentBreadcrumb } from "./detail-page-header";

const WorkbookHistory = lazy(async () => ({
  default: (await import("./history-view")).DocumentSnapshotHistoryView,
}));

type DownloadTarget = {
  pageId: string;
  historyId?: string;
  revisionId: string;
  pending: boolean;
  settle?: () => Promise<string | undefined>;
};

// Retain the close guard even when a failed read withdraws file actions.
type HeaderState = {
  pageId: string;
  pending: boolean;
  editable: boolean;
  file?: DownloadTarget;
};

function Reader({
  pageId,
  historyId,
  setTarget,
}: {
  pageId: string;
  historyId?: string;
  setTarget: (target?: HeaderState) => void;
}) {
  const docs = useService(DocsService);
  const t = useI18n();
  // Keep the draft and its input syntax together until commit or cancel.
  const [draftLanguage, pinLanguage] = useState<string>();
  const locale = draftLanguage ?? t.language;
  const reader = useMemo(
    () => docs.workbookReader(pageId, historyId, locale),
    [docs, pageId, historyId, locale],
  );
  const view = useService(ViewService).view;
  const guard = useCallback(
    (check: () => boolean) => view.registerCloseGuard(check),
    [view],
  );
  const { search } = useLiveData(view.location$);
  const target = useMemo(() => {
    if (historyId) return;
    const params = new URLSearchParams(search);
    const sheetId = params.get("sheet");
    const revisionId = params.get("revision");
    if (sheetId && revisionId) {
      let range: Rectangle | undefined;
      const rawRange = params.get("range");
      if (rawRange) {
        const [fromText, toText] = rawRange.split(":");
        const from = fromText ? parseAddress(fromText) : undefined;
        const to = toText ? parseAddress(toText) : from;
        if (from && to) {
          const row = Math.min(from.row, to.row);
          const column = Math.min(from.column, to.column);
          range = {
            row,
            column,
            rows: Math.abs(to.row - from.row) + 1,
            columns: Math.abs(to.column - from.column) + 1,
          };
        }
      }
      return {
        sheetId,
        revisionId,
        address: params.get("cell") ?? undefined,
        range,
      };
    }
    return undefined;
  }, [search, historyId]);
  const onInfo = useCallback(
    (
      info?: WorkbookInfo,
      pending = false,
      settle?: DownloadTarget["settle"],
    ) => {
      pinLanguage(pending ? locale : undefined);
      setTarget({
        pageId,
        pending,
        editable: !!info?.actions.includes("EDIT"),
        file: info?.actions.includes("DOWNLOAD")
          ? { pageId, historyId, revisionId: info.revisionId, pending, settle }
          : undefined,
      });
    },
    [setTarget, pageId, historyId, locale],
  );
  if (!reader)
    return (
      <SettingsNotice tone="error">
        {t["com.myoxus.workbook.unavailable"]()}
      </SettingsNotice>
    );
  return (
    <WorkbookView
      key={historyId ?? "head"}
      host={reader}
      guard={guard}
      target={target}
      onInfo={onInfo}
    />
  );
}

function Download({
  pageId,
  historyId,
  revisionId,
  settle,
  pending,
}: DownloadTarget) {
  const { busy, download } = useExportWorkbook(pageId);
  const [menuOpen, setMenuOpen] = useState(false);
  const t = useI18n();
  const label = historyId
    ? t["com.myoxus.workbook.download-version"]()
    : t["com.myoxus.workbook.download"]();
  const trigger = (
    <IconButton
      variant="plain"
      aria-label={label}
      tooltip={label}
      tooltipOptions={{ opened: menuOpen ? false : undefined }}
      disabled={busy}
      aria-busy={busy}
      onClick={
        historyId
          ? () => void download({ selection: "history", historyId, revisionId })
          : undefined
      }
    >
      <DownloadIcon />
    </IconButton>
  );
  if (historyId) return trigger;
  return (
    <Menu
      rootOptions={{ onOpenChange: setMenuOpen }}
      items={
        <>
          <MenuItem
            disabled={!settle}
            onSelect={() =>
              void download({
                selection: "current",
                revisionId,
                acknowledgement: settle?.(),
              })
            }
          >
            {pending && settle
              ? t["com.myoxus.workbook.save-download"]()
              : t["com.myoxus.workbook.download-current"]()}
          </MenuItem>
          <MenuItem onSelect={() => void download({ selection: "original" })}>
            {t["com.myoxus.workbook.download-original"]()}
          </MenuItem>
        </>
      }
    >
      {trigger}
    </Menu>
  );
}

/** Document chrome stays in the workbench. Neither current nor history reads need Page scopes. */
export default function WorkbookDetail({ pageId }: { pageId: string }) {
  const t = useI18n();
  const { title, breadcrumbParents } = useDocumentBreadcrumb(pageId);
  const workspace = useService(WorkspaceService).workspace;
  const workbench = useService(WorkbenchService).workbench;
  const history = useHistoryNavigation();
  const [header, setTarget] = useState<HeaderState>();
  const target = header?.pageId === pageId ? header : undefined;
  const fileAction = target?.file &&
    !!target.file.historyId === history.state.open && (
      <Download {...target.file} />
    );
  const canEdit = useGuard("Doc_Update", pageId);
  const historyLabel = t["com.myoxus.history.version-history"]();
  const split = t["com.myoxus.workbench.split-view.page-menu-open"]();
  const info = t["com.myoxus.document-metadata.tab.information"]();
  return (
    <>
      <ViewTitle title={title} />
      <ViewIcon icon="workbook" />
      <WorkbenchToolLayoutBinding
        workspaceId={workspace.id}
        viewFamily="document-page"
      />
      <ViewHeader>
        <WorkbenchHeaderFrame
          data-myoxus-ui-role="workbench-document-header-frame"
          left={
            !history.state.open && target?.editable ? null : (
              <Badge>
                {history.state.open
                  ? t["com.myoxus.history.mode.preview"]()
                  : t["com.myoxus.workbook.read-only"]()}
              </Badge>
            )
          }
          title={
            <WorkbenchHeaderContextPath
              parents={breadcrumbParents}
              current={title}
            />
          }
          right={
            <Group gap="xs" wrap="nowrap">
              {fileAction}
              {history.state.open ? (
                <Button
                  data-testid="history-back-to-document"
                  onClick={history.close}
                >
                  {t["com.myoxus.history.back-to-page"]()}
                </Button>
              ) : (
                <>
                  <IconButton
                    variant="plain"
                    aria-label={historyLabel}
                    disabled={target?.pending}
                    tooltip={historyLabel}
                    onClick={(event) =>
                      history.open(undefined, event.currentTarget)
                    }
                  >
                    <HistoryIcon />
                  </IconButton>
                  <IconButton
                    variant="plain"
                    aria-label={split}
                    tooltip={split}
                    data-testid="header-open-split-view"
                    onClick={() => workbench.openDoc(pageId, { at: "beside" })}
                  >
                    <SplitViewIcon />
                  </IconButton>
                  <FavoriteButton pageId={pageId} />
                </>
              )}
            </Group>
          }
        />
      </ViewHeader>
      <ViewBody viewportBounded>
        {history.state.open ? (
          <Suspense fallback={<Loading />}>
            <WorkbookHistory pageId={pageId}>
              {(id) => (
                <Reader setTarget={setTarget} pageId={pageId} historyId={id} />
              )}
            </WorkbookHistory>
          </Suspense>
        ) : (
          <Reader setTarget={setTarget} pageId={pageId} />
        )}
      </ViewBody>
      {!history.state.open && (
        <DocumentToolContentProvider
          docId={pageId}
          docTitle={title}
          editor={null}
          workspaceId={workspace.id}
        >
          <ViewContextSurface
            surfaceId="tags"
            label={t["Tags"]()}
            tooltip={t["Tags"]()}
            icon={<TagsIcon />}
            order={15}
          >
            <DocumentTagsSidecard docId={pageId} readonly={!canEdit} />
          </ViewContextSurface>
          <ViewContextSurface
            surfaceId="document-info"
            label={info}
            tooltip={info}
            icon={<InfoIcon />}
            order={20}
          >
            <DocumentInfoToolBody />
          </ViewContextSurface>
        </DocumentToolContentProvider>
      )}
    </>
  );
}
