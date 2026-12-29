// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

import { useGuard } from "@myoxus/core/components/guard";
import { DocumentVersionsSidebar } from "@myoxus/core/modules/doc-versioning/versions-sidebar";
import { waitForDocumentVersionSync } from "@myoxus/core/modules/doc-versioning/document-sync";
import { WorkspaceService } from "@myoxus/core/modules/workspace";
import { useIsActiveView } from "@myoxus/core/modules/workbench";
import { DocumentPropertiesPanel } from "@myoxus/core/modules/document-custom-properties";
import {
  DocumentMetadataCacheService,
  DocumentMetadataEditorView,
  DocumentReviewSidebarCard,
} from "@myoxus/core/modules/document-metadata";
import { GraphQLService } from "@myoxus/core/modules/server";
import { useService } from "@myoxus/infra";
import { Divider, Stack } from "@myoxus/ui-facade";
import type { EditorHost } from "@virgultum/editor/std";
import {
  createContext,
  lazy,
  Suspense,
  type PropsWithChildren,
  useContext,
  useMemo,
} from "react";

const EditorOutlinePanel = lazy(async () => ({
  default: (await import("../sidecards/outline")).EditorOutlinePanel,
}));
const PdfExportHistoryPanel = lazy(async () => ({
  default: (await import("@myoxus/core/modules/pdf-export/history-panel"))
    .PdfExportHistoryPanel,
}));
import { DocumentOrganizationContext } from "./document-organization-context";

interface DocumentToolContentModel {
  canEdit: boolean;
  docId: string;
  docTitle: string;
  editor: EditorHost | null;
  graphQLService: GraphQLService;
  metadataCache: DocumentMetadataCacheService;
  workspaceId: string;
}

const DocumentToolContentContext =
  createContext<DocumentToolContentModel | null>(null);

export function DocumentToolContentProvider({
  children,
  docId,
  docTitle,
  editor,
  workspaceId,
}: PropsWithChildren<{
  docId: string;
  docTitle: string;
  editor: EditorHost | null;
  workspaceId: string;
}>) {
  const canEdit = useGuard("Doc_Update", docId);
  const metadataCache = useService(DocumentMetadataCacheService);
  const graphQLService = useService(GraphQLService);
  const model = useMemo<DocumentToolContentModel>(
    () => ({
      canEdit,
      docId,
      docTitle,
      editor,
      graphQLService,
      metadataCache,
      workspaceId,
    }),
    [
      canEdit,
      docId,
      docTitle,
      editor,
      graphQLService,
      metadataCache,
      workspaceId,
    ],
  );

  return (
    <DocumentToolContentContext.Provider value={model}>
      {children}
    </DocumentToolContentContext.Provider>
  );
}

function useDocumentToolContent(): DocumentToolContentModel {
  const model = useContext(DocumentToolContentContext);
  if (!model) {
    throw new Error(
      "Document tool bodies must be rendered inside DocumentToolContentProvider",
    );
  }
  return model;
}

export function DocumentOutlineToolBody() {
  const { editor } = useDocumentToolContent();

  return (
    <Stack
      data-myoxus-ui-role="document-outline-tool"
      data-testid="document-outline-tool"
    >
      <Suspense>
        <EditorOutlinePanel editor={editor} />
      </Suspense>
    </Stack>
  );
}

export function DocumentInfoToolBody() {
  const { canEdit, docId, docTitle, graphQLService, metadataCache } =
    useDocumentToolContent();

  return (
    <Stack
      data-myoxus-ui-role="document-info-tool"
      data-testid="document-info-tool"
    >
      <DocumentOrganizationContext docId={docId} />
      <Divider />
      <DocumentReviewSidebarCard
        docId={docId}
        docTitle={docTitle}
        readonly={!canEdit}
      />
      <Divider />
      <DocumentMetadataEditorView
        detailsLayout="context"
        docId={docId}
        graphqlService={graphQLService}
        metadataCache={metadataCache}
        readonly={!canEdit}
        showSummary={false}
      />
      <DocumentPropertiesPanel docId={docId} readonly={!canEdit} />
    </Stack>
  );
}

export function DocumentVersionsToolBody() {
  const visible = useIsActiveView();
  const { workspace } = useService(WorkspaceService);
  const { canEdit, docId, graphQLService, metadataCache, workspaceId } =
    useDocumentToolContent();
  return (
    <DocumentVersionsSidebar
      beforeCapture={() => waitForDocumentVersionSync(workspace, docId)}
      refreshMetadata={() =>
        metadataCache.hydrateMetadata(docId, undefined, { refresh: true })
      }
      workspaceId={workspaceId}
      docId={docId}
      graphqlService={graphQLService}
      readonly={!canEdit}
      visible={visible}
    />
  );
}

export function DocumentPdfExportsToolBody() {
  const { docId, docTitle, graphQLService, workspaceId } =
    useDocumentToolContent();

  return (
    <Suspense>
      <PdfExportHistoryPanel
        workspaceId={workspaceId}
        docId={docId}
        docTitle={docTitle}
        graphqlService={graphQLService}
      />
    </Suspense>
  );
}
