// SPDX-License-Identifier: AGPL-3.0-or-later
import {
  getDocumentEditorKindQuery,
  getWorkbookFormulaQuery,
  getWorkbookQuery,
  getWorkbookRangeQuery,
  type WorkbookPositionInput,
} from "@myoxus/graphql";

import type { Server } from "../server/entities/server";

type Position = Omit<WorkbookPositionInput, "historyId">;

/** One authorized document selection. This binding owns no grid, drafts or shared cell cache. */
export class WorkbookReader {
  constructor(
    private readonly server: Pick<Server, "gql">,
    private readonly workspaceId: string,
    private readonly docId: string,
    private readonly historyId?: string,
  ) {}

  async editorKind(signal: AbortSignal) {
    const { workspaceId, docId } = this;
    const { workspace } = await this.server.gql({
      query: getDocumentEditorKindQuery,
      variables: { workspaceId, docId },
      context: { signal },
    });
    signal.throwIfAborted();
    return workspace?.doc?.editorKind;
  }

  async info(signal: AbortSignal) {
    const { workspaceId, docId, historyId } = this;
    const { workspace } = await this.server.gql({
      query: getWorkbookQuery,
      variables: { workspaceId, docId, historyId },
      context: { signal },
    });
    signal.throwIfAborted();
    if (!workspace?.doc) throw new Error("MIX_WORKBOOK_UNAVAILABLE");
    return workspace.doc.workbook;
  }

  async range(
    position: Position,
    rows: number,
    columns: number,
    signal: AbortSignal,
  ) {
    const { workspaceId, docId, historyId } = this;
    const { workspace } = await this.server.gql({
      query: getWorkbookRangeQuery,
      variables: {
        workspaceId,
        docId,
        position: { ...position, historyId },
        rows,
        columns,
      },
      context: { signal },
    });
    return selected(workspace?.doc?.workbookRange, position, signal);
  }

  async formula(position: Position, signal: AbortSignal) {
    const { workspaceId, docId, historyId } = this;
    const { workspace } = await this.server.gql({
      query: getWorkbookFormulaQuery,
      variables: { workspaceId, docId, position: { ...position, historyId } },
      context: { signal },
    });
    return selected(workspace?.doc?.workbookFormula, position, signal);
  }
}

function selected<T extends Pick<Position, "sheetId" | "revisionId">>(
  response: T | undefined,
  position: Position,
  signal: AbortSignal,
): T {
  signal.throwIfAborted();
  if (!response) throw new Error("MIX_WORKBOOK_UNAVAILABLE");
  if (
    response.sheetId !== position.sheetId ||
    response.revisionId !== position.revisionId
  ) {
    throw new Error("MIX_WORKBOOK_HEAD_CHANGED");
  }
  return response;
}
