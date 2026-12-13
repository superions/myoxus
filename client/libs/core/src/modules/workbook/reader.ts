// SPDX-License-Identifier: AGPL-3.0-or-later
import { createOperationUuid } from "@myoxus/core/utils/uuid";
import type { WorkbookWrite } from "@virgultum/content/workbook";
import {
  WorkbookCommandAction,
  executeWorkbookCommandMutation,
  getDocumentEditorKindQuery,
  getWorkbookFormulaQuery,
  getWorkbookClipboardQuery,
  getWorkbookAssistanceQuery,
  getWorkbookQuery,
  getWorkbookRangeQuery,
  type RecursiveMaybeFields,
  type ExecuteWorkbookCommandMutationVariables,
  type WorkbookPositionInput,
} from "@myoxus/graphql";

import type { Server } from "../server/entities/server";
import type { WorkspaceEngine } from "../workspace/entities/engine";

type Position = Omit<WorkbookPositionInput, "historyId" | "locale">;

/** One authorized document selection. This binding owns no grid, drafts or shared cell cache. */
export class WorkbookReader {
  constructor(
    private readonly server: Pick<Server, "gql">,
    private readonly workspaceId: string,
    private readonly docId: string,
    private readonly sync: WorkspaceEngine["doc"],
    private readonly historyId?: string,
    private readonly locale = "en",
  ) {}

  /** A signal can be lost while disconnected. Neither the signal nor the
   * local replica can authoritatively select a package. */
  watch(invalidate: () => void, signal: AbortSignal) {
    const { sync, docId } = this;
    const updated = sync.storage.subscribeDocUpdate((record) => {
      if (record.docId === docId) invalidate();
    });
    let pending = false;
    const connection = sync.docState$(docId).subscribe((state) => {
      const wasPending = pending;
      pending = !state.synced || state.syncRetrying;
      if (wasPending && !pending) invalidate();
    });
    window.addEventListener("online", invalidate, { signal });
    signal.addEventListener(
      "abort",
      () => {
        updated();
        connection.unsubscribe();
      },
      { once: true },
    );
  }

  /** The caller owns the operation ID across uncertain responses. Never
   * retarget a retry to a new document or infer its base from a later read. */
  readonly writer = {
    newId: createOperationUuid,
    execute: async (
      { command, ...operation }: WorkbookWrite,
      signal: AbortSignal,
    ) => {
      if (this.historyId !== undefined)
        throw new Error("MIX_WORKBOOK_HISTORY_READ_ONLY");
      const { workspaceId, docId } = this;
      const variables: ExecuteWorkbookCommandMutationVariables = {
        input: {
          ...operation,
          locale: this.locale,
          workspaceId,
          docId,
          command:
            "action" in command
              ? { action: WorkbookCommandAction[command.action] }
              : command,
        },
      };
      const { executeWorkbookCommand } = await this.server.gql({
        query: executeWorkbookCommandMutation,
        // The generated @oneOf union already excludes all unused alternatives.
        variables:
          variables as RecursiveMaybeFields<ExecuteWorkbookCommandMutationVariables>,
        context: { signal },
      });
      signal.throwIfAborted();
      return executeWorkbookCommand;
    },
  };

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
      variables: { workspaceId, docId, historyId, locale: this.locale },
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
        position: { ...position, historyId, locale: this.locale },
        rows,
        columns,
      },
      context: { signal },
    });
    return selected(workspace?.doc?.workbookRange, position, signal);
  }

  async clipboard(
    position: Position,
    rows: number,
    columns: number,
    signal: AbortSignal,
  ) {
    const { workspaceId, docId, historyId, locale } = this;
    const { workspace } = await this.server.gql({
      query: getWorkbookClipboardQuery,
      variables: {
        workspaceId,
        docId,
        position: { ...position, historyId, locale },
        rows,
        columns,
      },
      context: { signal },
    });
    signal.throwIfAborted();
    if (!workspace?.doc) throw new Error("MIX_WORKBOOK_UNAVAILABLE");
    return workspace.doc.workbookClipboard;
  }
  async assist(
    position: Position,
    text: string,
    caret: number,
    sumRows: number | undefined,
    signal: AbortSignal,
  ) {
    const { workspaceId, docId, historyId } = this;
    const { workspace } = await this.server.gql({
      query: getWorkbookAssistanceQuery,
      variables: {
        workspaceId,
        docId,
        position: { ...position, historyId, locale: this.locale },
        text,
        caret,
        sumRows,
      },
      context: { signal },
    });
    signal.throwIfAborted();
    if (!workspace?.doc) throw new Error("MIX_WORKBOOK_UNAVAILABLE");
    return workspace.doc.workbookAssistance;
  }

  async formula(position: Position, signal: AbortSignal) {
    const { workspaceId, docId, historyId } = this;
    const { workspace } = await this.server.gql({
      query: getWorkbookFormulaQuery,
      variables: {
        workspaceId,
        docId,
        position: { ...position, historyId, locale: this.locale },
      },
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
