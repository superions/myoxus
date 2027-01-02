// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

import { useI18n } from "@myoxus/i18n";
import { useLiveData, useService, useServiceOptional } from "@myoxus/infra";
import {
  Badge,
  Button,
  Group,
  MyoxusLoader,
  MyoxusText,
  Notice,
  Stack,
  Text,
  notify,
} from "@myoxus/ui-facade";
import { openFilesWith } from "@virgultum/editor/shared/utils";
import { useCallback, useEffect } from "react";

import { presentationFileFormatBadge } from "../../../editor/virgultum/doc-editor/office-block-insert";
import { useNavigateHelper } from "../../../components/hooks/use-navigate-helper";
import {
  DocsService,
  type PptxImportAttempt,
  type PptxImportErrorReason,
} from "../../../modules/doc/services/docs";
import { ConversionDiagnostics } from "../../../modules/file-export/conversion-diagnostics";
import { expandFolderBranchInSidebar } from "../../../modules/organize/folder-file-drop";
import { OrganizeService } from "../../../modules/organize/services/organize";
import { StructureTreeStateService } from "../../../modules/structure-tree";
import { WorkbenchService } from "../../../modules/workbench/services/workbench";

export function formatPptxImportErrorMessage(
  t: ReturnType<typeof useI18n>,
  reason: PptxImportErrorReason,
): string {
  switch (reason) {
    case "format":
      return t["com.myoxus.import.pptx.format"]();
    case "encrypted":
      return t["com.myoxus.import.pptx.encrypted"]();
    case "empty":
      return t["com.myoxus.import.pptx.empty"]();
    case "size":
      return t["com.myoxus.import.text-doc.size"]();
    case "permission":
      return t["com.myoxus.import.text-doc.permission"]();
    case "unavailable":
      return t["com.myoxus.import.pptx.unavailable"]();
    case "conversion":
      return t["com.myoxus.import.pptx.conversion"]();
    case "unknown":
      return t["com.myoxus.import.text-doc.unknown"]();
  }
}

export function PptxImportStatus({
  attempt,
  onOpen,
  onInspect,
  onSelect,
}: {
  attempt: PptxImportAttempt;
  onOpen: () => void;
  onInspect: () => void;
  onSelect?: () => void;
}) {
  const t = useI18n();
  const pending =
    attempt.status === "selecting" || attempt.status === "importing";
  const formatBadge = presentationFileFormatBadge(attempt.filename);

  return (
    <Stack data-testid="pptx-import-result" role="status" aria-live="polite">
      <Group justify="space-between" wrap="nowrap">
        <Text title={attempt.filename}>
          {attempt.status === "complete"
            ? attempt.title
            : (attempt.filename ?? t["com.myoxus.import.pptx"]())}
        </Text>
        {formatBadge ? <Badge>{formatBadge}</Badge> : null}
      </Group>
      <MyoxusText tone="secondary">{attempt.workspaceName}</MyoxusText>
      {pending ? (
        <>
          <Group>
            <MyoxusLoader />
            <Text>{t["com.myoxus.import.status.importing.title"]()}</Text>
          </Group>
          <Text>
            {attempt.status === "selecting"
              ? t["com.myoxus.import.pptx.selecting"]()
              : t["com.myoxus.import.text-doc.pending"]()}
          </Text>
        </>
      ) : attempt.status === "complete" ? (
        <>
          <Notice
            tone={attempt.warnings.length ? "warning" : "success"}
            title={
              attempt.warnings.length
                ? t["com.myoxus.conversion.limited"]()
                : t["com.myoxus.import.status.success.title"]()
            }
          >
            {attempt.slideCount > 0 ? (
              <Text>
                {t["com.myoxus.import.pptx.slides-count"]({
                  count: new Intl.NumberFormat(t.language).format(
                    attempt.slideCount,
                  ),
                })}
              </Text>
            ) : null}
            <ConversionDiagnostics
              warnings={attempt.warnings}
              bestEffort={attempt.bestEffort}
            />
          </Notice>
          {!attempt.ready && !attempt.detached && (
            <Text>{t["com.myoxus.import.text-doc.sync"]()}</Text>
          )}
          <Button
            variant="primary"
            onClick={attempt.ready || attempt.detached ? onOpen : onInspect}
          >
            {attempt.ready || attempt.detached
              ? t["com.myoxus.database.document_link.open"]()
              : t["All content"]()}
          </Button>
        </>
      ) : attempt.status === "error" ? (
        <>
          <Notice
            tone={attempt.reason === "unknown" ? "warning" : "error"}
            title={
              attempt.reason === "unknown"
                ? t["com.myoxus.import.text-doc.unknown-title"]()
                : t["com.myoxus.import.status.failed.title"]()
            }
          >
            {formatPptxImportErrorMessage(t, attempt.reason)}
          </Notice>
          {attempt.reason === "unknown" || !onSelect ? (
            <Button variant="primary" onClick={onInspect}>
              {t["All content"]()}
            </Button>
          ) : (
            <Button variant="primary" onClick={onSelect}>
              {t["com.myoxus.workspace-import.choose-file"]()}
            </Button>
          )}
        </>
      ) : null}
    </Stack>
  );
}

function PptxImportNotification({
  docs,
  onOpen,
  onInspect,
  id,
  attemptId,
}: {
  docs: DocsService;
  onOpen: (attempt: Extract<PptxImportAttempt, { status: "complete" }>) => void;
  onInspect: (workspace: string) => void;
  id: string;
  attemptId: string;
}) {
  const attempt = useLiveData(docs.pptxImport$);
  useEffect(() => {
    if (!attempt || attempt.attemptId !== attemptId) notify.dismiss(id);
  }, [attempt, attemptId, id]);
  if (!attempt || attempt.attemptId !== attemptId) return null;
  return (
    <PptxImportStatus
      attempt={attempt}
      onOpen={() => {
        if (attempt.status === "complete") onOpen(attempt);
      }}
      onInspect={() => onInspect(attempt.workspaceId)}
    />
  );
}

const notifications = new WeakMap<DocsService, string>();

export function showPptxImportNotification(
  docs: DocsService,
  navigate: (workspace: string, document: string) => void,
) {
  const attempt = docs.pptxImport$.value;
  if (!attempt) return;
  const id = `pptx-import-${attempt.attemptId}`;
  const previous = notifications.get(docs);
  notifications.set(docs, id);
  if (previous && previous !== id) notify.dismiss(previous);
  notify(
    {
      message: (
        <PptxImportNotification
          docs={docs}
          id={id}
          attemptId={attempt.attemptId}
          onOpen={(result) => navigate(result.workspaceId, result.id)}
          onInspect={(workspace) => navigate(workspace, "all")}
        />
      ),
      onDismiss: () => {
        if (notifications.get(docs) === id) notifications.delete(docs);
        docs.dismissPptxImportResult(attempt.attemptId);
      },
    },
    { id, duration: 0 },
  );
}

export function useOwnedPptxImport({
  onComplete,
  presentation,
  targetFolderId,
}: {
  onComplete?: (result: {
    docIds: string[];
    pptx: Extract<PptxImportAttempt, { status: "complete" }>;
  }) => void;
  presentation: "dialog" | "notification";
  targetFolderId?: string;
}) {
  const docs = useService(DocsService);
  const { jumpToPage } = useNavigateHelper();
  const workbench = useService(WorkbenchService).workbench;
  const organizeService = useServiceOptional(OrganizeService);
  const structureTreeStateService = useServiceOptional(
    StructureTreeStateService,
  );
  return useCallback(
    async (droppedFile?: File) => {
      const state = docs.pptxImport$.value;
      if (
        state?.status === "selecting" ||
        state?.status === "importing" ||
        (state?.status === "error" && state.reason === "unknown")
      ) {
        if (presentation === "notification")
          showPptxImportNotification(docs, jumpToPage);
        return;
      }
      const originView = workbench.activeView$.value;
      const originPath = workbench.location$.value.pathname;
      const selectPptx = droppedFile
        ? async () => droppedFile
        : async () => (await openFilesWith("PowerPoint", false))?.[0];
      const request = targetFolderId
        ? docs.importPptx(selectPptx, originPath, { folderId: targetFolderId })
        : docs.importPptx(selectPptx, originPath);
      if (presentation === "notification")
        showPptxImportNotification(docs, jumpToPage);
      const result = await request;
      if (
        result?.status === "complete" &&
        !result.detached &&
        targetFolderId &&
        organizeService
      ) {
        expandFolderBranchInSidebar(
          organizeService,
          structureTreeStateService,
          targetFolderId,
        );
        organizeService.markRecentlyImportedDocs([result.id]);
        organizeService.notifyFolderImportCompleted();
      }
      if (
        presentation === "notification" &&
        result?.status === "complete" &&
        result.ready &&
        !result.detached &&
        workbench.activeView$.value === originView &&
        workbench.location$.value.pathname === result.origin
      ) {
        onComplete?.({ docIds: [result.id], pptx: result });
      }
    },
    [
      docs,
      jumpToPage,
      onComplete,
      organizeService,
      presentation,
      structureTreeStateService,
      targetFolderId,
      workbench,
    ],
  );
}
