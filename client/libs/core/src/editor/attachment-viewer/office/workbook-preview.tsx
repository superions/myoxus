// SPDX-License-Identifier: AGPL-3.0-or-later
import { useSystemOnline } from "@myoxus/core/components/hooks/use-system-online";
import { WorkspaceDialogService } from "@myoxus/core/modules/dialogs";
import { DocsService } from "@myoxus/core/modules/doc/services/docs";
import {
  PeekViewService,
  useInsidePeekView,
} from "@myoxus/core/modules/peek-view";
import { GuardService } from "@myoxus/core/modules/permissions";
import {
  FetchService,
  WorkspaceServerService,
} from "@myoxus/core/modules/server";
import { readWorkbookPreview } from "@myoxus/core/modules/workbook/preview";
import { WorkspaceService } from "@myoxus/core/modules/workspace";
import { useI18n } from "@myoxus/i18n";
import { CenterPeekIcon, FileIconXlsxIcon } from "@myoxus/icons/react";
import { LiveData, useLiveData, useServiceOptional } from "@myoxus/infra";
import * as UI from "@myoxus/ui-facade";
import { useEffect, useMemo, useRef, useState, type ReactNode } from "react";
import { WorkbookView } from "../../virgultum/workbook";
import type { AttachmentViewerProps } from "../contracts";

/** Gate the entire viewer, including the normal attachment download controls.
 * The server independently admits the blob for each preview and import. */
export function WorkbookAttachmentAccess({
  model,
  children,
}: AttachmentViewerProps & { children: ReactNode }) {
  const guard = useServiceOptional(GuardService);
  const workspace = useServiceOptional(WorkspaceService)?.workspace;
  const t = useI18n();
  const docId = model.store.id;
  const canRead = useLiveData(
    useMemo(() => guard?.can$("Doc_Read", docId), [guard, docId]),
  );
  const canReadBlobs = useLiveData(
    useMemo(() => guard?.can$("Workspace_Blobs_Read"), [guard]),
  );
  useEffect(() => {
    if (!guard) return;
    if (canRead === undefined) guard.revalidateCan("Doc_Read", docId);
    guard.revalidateWorkspacePermissionIfMissing("Workspace_Blobs_Read");
  }, [guard, canRead, docId]);
  if (
    !workspace ||
    !guard ||
    workspace.id !== model.store.workspace.id ||
    canRead === false ||
    canReadBlobs === false
  )
    return (
      <UI.Center flex={1}>
        <UI.MyoxusText role="alert">
          {t["com.myoxus.workbook.unavailable"]()}
        </UI.MyoxusText>
      </UI.Center>
    );
  if (!canRead || !canReadBlobs)
    return (
      <UI.Center flex={1}>
        <UI.Loading aria-label={t["Loading"]()} />
      </UI.Center>
    );
  return children;
}

type Preview = Awaited<ReturnType<typeof readWorkbookPreview>>;
type Props = AttachmentViewerProps & {
  embedded?: boolean;
  onOpenPeek?: () => void;
};

function Snapshot({
  model,
  blobKey,
  name,
  transport,
  workspaceId,
}: AttachmentViewerProps & {
  blobKey: string;
  name: string;
  transport: FetchService;
  workspaceId: string;
}) {
  const t = useI18n();
  const docs = useServiceOptional(DocsService);
  const dialogs = useServiceOptional(WorkspaceDialogService);
  const peek = useServiceOptional(PeekViewService)?.peekView;
  const insidePeek = useInsidePeekView();
  const guard = useServiceOptional(GuardService);
  const canCreate = useLiveData(
    useMemo(() => guard?.can$("Workspace_CreateDoc"), [guard]),
  );
  const [preview, setPreview] = useState<Preview | null>();
  const [generation, retry] = useState(0);
  const trigger = useRef<HTMLButtonElement>(null);
  useEffect(() => {
    const controller = new AbortController();
    const { signal } = controller;
    void readWorkbookPreview(
      transport,
      workspaceId,
      { name, blobKey },
      signal,
    ).then(
      (result) => {
        if (!signal.aborted) setPreview(result);
      },
      () => {
        if (!signal.aborted) setPreview(null);
      },
    );
    return () => controller.abort();
  }, [transport, workspaceId, name, blobKey, generation]);
  if (preview === undefined)
    return (
      <UI.Center flex={1}>
        <UI.Loading aria-label={t["Loading"]()} />
      </UI.Center>
    );
  if (!preview)
    return (
      <UI.Center flex={1}>
        <UI.Stack align="center">
          <UI.MyoxusText role="alert">
            {t["com.myoxus.office.preview.unreadable"]()}
          </UI.MyoxusText>
          <UI.Button
            onClick={() => {
              setPreview(undefined);
              retry((n) => n + 1);
            }}
          >
            {t["Retry"]()}
          </UI.Button>
        </UI.Stack>
      </UI.Center>
    );
  const start = () => {
    if (
      !canCreate ||
      !docs ||
      !dialogs ||
      model.props.sourceId !== blobKey ||
      model.store.getModelById(model.id) !== model
    )
      return;
    const xlsxId = docs.xlsxImport.begin(async () => ({ name, blobKey }));
    const owner = insidePeek ? peek?.active$.value : null;
    if (xlsxId)
      dialogs.open("import", { xlsxId, returnFocusRef: trigger }, (result) => {
        // Cancelling leaves the preview open. A replacement belongs to someone else.
        if (result?.opened && owner && peek?.active$.value === owner)
          peek.close(false);
      });
  };
  return (
    <>
      <UI.Group gap="sm" p="sm" justify="space-between">
        <UI.MyoxusText flex={1} typographySlot="body-small" tone="secondary">
          {preview.empty
            ? t["com.myoxus.office.preview.empty"]()
            : preview.truncated
              ? t["com.myoxus.workbook.preview-truncated"]()
              : t["com.myoxus.workbook.preview-saved"]()}
        </UI.MyoxusText>
        {canCreate && docs && dialogs && (
          <UI.Button
            ref={trigger}
            onClick={start}
            variant="primary"
            prefix={<FileIconXlsxIcon />}
          >
            {t["com.myoxus.workbook.import-attachment"]()}
          </UI.Button>
        )}
      </UI.Group>
      {!preview.empty && <WorkbookView host={preview.host} />}
    </>
  );
}

function Content({
  model,
  name,
  blobKey,
}: AttachmentViewerProps & { name: string; blobKey: string }) {
  const t = useI18n();
  const online = useSystemOnline();
  const workspace = useServiceOptional(WorkspaceService)?.workspace;
  const server = useLiveData(
    useServiceOptional(WorkspaceServerService)?.server$,
  );
  const [upload, setUpload] = useState<"waiting" | "ready" | "failed">(
    "waiting",
  );
  useEffect(() => {
    if (!blobKey) return;
    const states = model.store.blobSync.blobState$(blobKey);
    // Without a local transfer observer the preview request itself proves readiness.
    if (!states) {
      setUpload("ready");
      return;
    }
    const subscription = states.subscribe({
      next: (state) =>
        setUpload(
          state.overSize || state.errorMessage
            ? "failed"
            : state.needUpload || state.uploading
              ? "waiting"
              : "ready",
        ),
      error: () => setUpload("failed"),
    });
    return () => subscription.unsubscribe();
  }, [model, blobKey]);
  if (
    !online ||
    !workspace ||
    workspace.flavour === "local" ||
    !server ||
    upload !== "ready"
  ) {
    return (
      <UI.Center flex={1}>
        <UI.MyoxusText>
          {upload === "failed"
            ? t["com.myoxus.workbook.unavailable"]()
            : !online || !server || workspace?.flavour === "local"
              ? t["com.myoxus.office.preview.offline"]()
              : t["com.myoxus.office.preview.uploading"]()}
        </UI.MyoxusText>
      </UI.Center>
    );
  }
  return (
    <Snapshot
      key={server.id}
      model={model}
      name={name}
      blobKey={blobKey}
      workspaceId={workspace.id}
      transport={server.scope.get(FetchService)}
    />
  );
}

export function WorkbookAttachmentPreview({
  model,
  embedded,
  onOpenPeek,
}: Props) {
  const t = useI18n();
  const blobKey =
    useLiveData(
      useMemo(() => LiveData.fromSignal(model.props.sourceId$), [model]),
    ) ?? "";
  const name =
    useLiveData(
      useMemo(() => LiveData.fromSignal(model.props.name$), [model]),
    )?.trim() || "Spreadsheet";
  const inSurface = model.parent?.flavour === "myoxus:surface";
  const preview = (
    <UI.Stack
      gap={0}
      flex={embedded && !inSurface ? "0 0 auto" : "1 1 0"}
      mih={0}
      miw={0}
      h={embedded && !inSurface ? "24em" : "100%"}
      contentEditable={false}
      data-range-sync-exclude="true"
      onMouseDown={(e) => e.stopPropagation()}
      onClick={(e) => e.stopPropagation()}
      onDoubleClick={(e) => e.stopPropagation()}
      onKeyDown={(e) => {
        if (e.key !== "Escape") e.stopPropagation();
      }}
      onCopy={(e) => e.stopPropagation()}
      onCut={(e) => e.stopPropagation()}
      onPaste={(e) => e.stopPropagation()}
    >
      <Content
        key={JSON.stringify([model.id, blobKey, name])}
        model={model}
        blobKey={blobKey}
        name={/\.xlsx$/i.test(name) ? name : name + ".xlsx"}
      />
    </UI.Stack>
  );
  if (!embedded)
    return (
      <UI.AttachmentViewerRoot data-testid="workbook-attachment-preview">
        {preview}
      </UI.AttachmentViewerRoot>
    );
  const open = t["com.myoxus.office.preview.open"]();
  return (
    <WorkbookAttachmentAccess model={model}>
      <UI.ReferenceCard
        size="preview"
        title={name}
        icon={<FileIconXlsxIcon />}
        contained={inSurface}
        fullHeight={inSurface}
        data-testid="workbook-attachment-embedded"
        actions={
          onOpenPeek && (
            <UI.IconButton
              icon={<CenterPeekIcon />}
              aria-label={open}
              tooltip={open}
              onClick={(e) => {
                e.stopPropagation();
                onOpenPeek();
              }}
            />
          )
        }
      >
        {preview}
      </UI.ReferenceCard>
    </WorkbookAttachmentAccess>
  );
}
