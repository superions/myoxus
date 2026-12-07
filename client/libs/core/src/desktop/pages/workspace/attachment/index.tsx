import { useGuard } from "@myoxus/core/components/guard";
import { AttachmentViewerView } from "@myoxus/core/editor/attachment-viewer";
import { type Doc, DocsService } from "@myoxus/core/modules/doc";
import { useI18n } from "@myoxus/i18n";
import { AlertTriangleIcon } from "@myoxus/icons/react";
import { FrameworkScope, useLiveData, useService } from "@myoxus/infra";
import { Button, DialogFooterActions } from "@myoxus/ui-facade";
import type { AttachmentBlockModel } from "@virgultum/editor/model";
import {
  type ReactElement,
  useCallback,
  useLayoutEffect,
  useState,
} from "react";
import { useParams } from "react-router";

import { ViewIcon, ViewTitle } from "../../../../modules/workbench";
import {
  WorkbenchRouteLoading,
  WorkbenchRouteNotFound,
  WorkbenchRouteStatus,
} from "../../404";

type AttachmentLoadStatus = "loading" | "ready" | "not-found" | "error";

function useLoadAttachment(
  pageId: string,
  attachmentId: string,
  enabled: boolean,
) {
  const [status, setStatus] = useState<AttachmentLoadStatus>("loading");
  const [attempt, setAttempt] = useState(0);
  const [doc, setDoc] = useState<Doc | null>(null);
  const [model, setModel] = useState<AttachmentBlockModel | null>(null);

  const docsService = useService(DocsService);
  const docListReady = useLiveData(docsService.list.isReady$);
  const docRecord = useLiveData(docsService.list.doc$(pageId));

  useLayoutEffect(() => {
    setStatus("loading");
    setDoc(null);
    setModel(null);

    if (!enabled || !docListReady) {
      return;
    }
    if (!docRecord) {
      setStatus("not-found");
      return;
    }

    const opened = docsService.open(pageId, { readonly: true });
    if (!opened) {
      setStatus("not-found");
      return;
    }

    const { doc: loadedDoc, release } = opened;
    let disposed = false;
    setDoc(loadedDoc);

    if (!loadedDoc.virgultumDoc.ready) {
      loadedDoc.virgultumDoc.load();
    }
    const disposePriority = loadedDoc.addPriorityLoad(10);

    const abortController = new AbortController();
    loadedDoc
      .waitForSyncReady(abortController.signal)
      .then(() => {
        if (disposed) {
          return;
        }
        const candidate = loadedDoc.virgultumDoc.getModelById(attachmentId);
        const block =
          candidate && candidate.flavour === "myoxus:attachment"
            ? (candidate as AttachmentBlockModel)
            : null;
        setModel(block);
        setStatus(block ? "ready" : "not-found");
      })
      .catch(() => {
        if (!disposed) {
          setStatus("error");
        }
      });

    return () => {
      disposed = true;
      abortController.abort();
      release();
      disposePriority();
    };
  }, [
    attempt,
    attachmentId,
    docListReady,
    docRecord,
    docsService,
    enabled,
    pageId,
  ]);

  const retry = useCallback(() => setAttempt((count) => count + 1), []);
  return { doc, model, retry, status };
}

export function AttachmentPage({
  pageId,
  attachmentId,
}: {
  pageId: string;
  attachmentId: string;
}): ReactElement {
  const t = useI18n();
  const canRead = useGuard("Doc_Read", pageId);
  const { doc, model, retry, status } = useLoadAttachment(
    pageId,
    attachmentId,
    canRead === true,
  );

  if (canRead === undefined) {
    return <WorkbenchRouteLoading />;
  }

  if (canRead !== true) {
    return <WorkbenchRouteNotFound />;
  }

  if (status === "loading") {
    return <WorkbenchRouteLoading />;
  }

  if (status === "ready" && doc && model) {
    return (
      <FrameworkScope scope={doc.scope}>
        <ViewTitle title={model.props.name ?? ""} />
        <ViewIcon
          icon={(model.props.type ?? "").endsWith("pdf") ? "pdf" : "attachment"}
        />
        <AttachmentViewerView model={model} />
      </FrameworkScope>
    );
  }

  if (status === "error") {
    return (
      <WorkbenchRouteStatus
        title={t["com.myoxus.workbench.route.error.title"]()}
        description={t["com.myoxus.workbench.route.error.description"]()}
        icon={<AlertTriangleIcon />}
        viewIcon="attachment"
        status="error"
        actions={
          <DialogFooterActions>
            <Button onClick={retry}>{t["Retry"]()}</Button>
          </DialogFooterActions>
        }
      />
    );
  }

  return <WorkbenchRouteNotFound />;
}

export function Component() {
  const { pageId, attachmentId } = useParams();
  if (!pageId || !attachmentId) {
    return <WorkbenchRouteNotFound />;
  }
  return <AttachmentPage pageId={pageId} attachmentId={attachmentId} />;
}
