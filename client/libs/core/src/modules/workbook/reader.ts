// SPDX-License-Identifier: AGPL-3.0-or-later
import { createOperationUuid } from "@myoxus/core/utils/uuid";
import type { FindQuery, WorkbookWrite } from "@virgultum/content/workbook";
import {
  type CalcLinkInput,
  type BindCalcRangeInput,
  getWorkbookChoicesQuery,
  getWorkbookCalcRangesQuery,
  bindCalcRangeMutation,
  WorkbookAxis,
  WorkbookBorderPreset,
  WorkbookCfColorScalePreset,
  WorkbookCfHighlightOp,
  WorkbookCfHighlightPreset,
  WorkbookDecimalStep,
  WorkbookMergeMode,
  WorkbookNumberPreset,
  WorkbookHorizontal,
  WorkbookVertical,
  WorkbookCommandAction,
  executeWorkbookCommandMutation,
  getDocumentEditorKindQuery,
  getWorkbookFormulaQuery,
  getWorkbookClipboardQuery,
  getWorkbookAssistanceQuery,
  getWorkbookFindQuery,
  getWorkbookFilterChoicesQuery,
  getWorkbookQuery,
  getWorkbookRangeQuery,
  type RecursiveMaybeFields,
  type ExecuteWorkbookCommandMutationVariables,
  type WorkbookPositionInput,
} from "@myoxus/graphql";

import type { Server } from "../server/entities/server";
import type { WorkspaceEngine } from "../workspace/entities/engine";

type Position = Omit<
  WorkbookPositionInput,
  "historyId" | "locale" | "calcTable"
>;

function encodeOperation(
  command: WorkbookWrite["command"],
): ExecuteWorkbookCommandMutationVariables["input"]["command"] {
  if ("action" in command)
    return { action: WorkbookCommandAction[command.action] };
  if ("resize" in command)
    return {
      resize: { ...command.resize, axis: WorkbookAxis[command.resize.axis] },
    };
  if ("format" in command) {
    const { target, change } = command.format;
    if ("number" in change)
      return {
        format: {
          target,
          change: { number: WorkbookNumberPreset[change.number] },
        },
      };
    if ("decimals" in change)
      return {
        format: {
          target,
          change: { decimals: WorkbookDecimalStep[change.decimals] },
        },
      };
    if ("horizontal" in change)
      return {
        format: {
          target,
          change: { horizontal: WorkbookHorizontal[change.horizontal] },
        },
      };
    if ("vertical" in change)
      return {
        format: {
          target,
          change: { vertical: WorkbookVertical[change.vertical] },
        },
      };
    if ("border" in change)
      return {
        format: {
          target,
          change: { border: WorkbookBorderPreset[change.border] },
        },
      };
    return { format: { target, change } };
  }
  if ("merge" in command) {
    return {
      merge: {
        target: command.merge.target,
        mode: WorkbookMergeMode[command.merge.mode],
      },
    };
  }
  if ("conditionalFormat" in command) {
    const cf = command.conditionalFormat;
    if ("highlight" in cf) {
      return {
        conditionalFormat: {
          highlight: {
            ...cf.highlight,
            op: WorkbookCfHighlightOp[cf.highlight.op],
            preset: WorkbookCfHighlightPreset[cf.highlight.preset],
          },
        },
      };
    }
    if ("colorScale" in cf) {
      return {
        conditionalFormat: {
          colorScale: {
            ...cf.colorScale,
            preset: WorkbookCfColorScalePreset[cf.colorScale.preset],
          },
        },
      };
    }
    return { conditionalFormat: cf };
  }
  if ("structure" in command) {
    const { change, confirmation } = command.structure;
    if ("insert" in change)
      return {
        structure: {
          confirmation,
          change: {
            insert: {
              ...change.insert,
              axis: WorkbookAxis[change.insert.axis],
            },
          },
        },
      };
    if ("delete" in change)
      return {
        structure: {
          confirmation,
          change: {
            delete: {
              ...change.delete,
              axis: WorkbookAxis[change.delete.axis],
            },
          },
        },
      };
    return { structure: { confirmation, change } };
  }
  return command;
}

/** One authorized document selection. This binding owns no grid, drafts or shared cell cache. */
export class WorkbookReader {
  constructor(
    private readonly server: Pick<Server, "gql">,
    private readonly workspaceId: string,
    private readonly docId: string,
    private readonly sync: WorkspaceEngine["doc"],
    private readonly historyId?: string,
    private readonly locale = "en",
    private readonly calcTable?: CalcLinkInput,
  ) {}

  get documentKey() {
    return this.docId;
  }
  async choices(signal: AbortSignal) {
    const { workspace } = await this.server.gql({
      query: getWorkbookChoicesQuery,
      variables: { workspaceId: this.workspaceId },
      context: { signal },
    });
    signal.throwIfAborted();
    if (!workspace) throw new Error("MIX_WORKBOOK_UNAVAILABLE");
    return workspace.workbooks;
  }
  async ranges(revisionId: string, signal: AbortSignal) {
    const { workspaceId, docId } = this;
    const { workspace } = await this.server.gql({
      query: getWorkbookCalcRangesQuery,
      variables: { workspaceId, docId, revisionId },
      context: { signal },
    });
    signal.throwIfAborted();
    if (!workspace?.doc) throw new Error("MIX_WORKBOOK_UNAVAILABLE");
    return workspace.doc.workbookCalcRanges;
  }
  async bind(
    selection: Omit<BindCalcRangeInput, "workspaceId" | "workbookId">,
    signal: AbortSignal,
  ) {
    const { bindCalcRange } = await this.server.gql({
      query: bindCalcRangeMutation,
      variables: {
        input: {
          ...selection,
          workspaceId: this.workspaceId,
          workbookId: this.docId,
        },
      },
      context: { signal },
    });
    signal.throwIfAborted();
    return bindCalcRange;
  }
  /** A signal can be lost while disconnected. Neither the signal nor the
   * local replica can authoritatively select a package. */
  watch(invalidate: () => void, signal: AbortSignal, offline: () => void) {
    const { sync, docId, calcTable } = this;
    const updated = sync.storage.subscribeDocUpdate((record) => {
      if (record.docId === docId || record.docId === calcTable?.workbookId)
        invalidate();
    });
    let pending = false;
    const connection = sync.docState$(docId).subscribe((state) => {
      const wasPending = pending;
      pending = !state.synced || state.syncRetrying;
      if (wasPending && !pending) invalidate();
    });
    // Connectivity only invalidates a projection. Only a fresh authorized
    // metadata response can clear the offline notice.
    window.addEventListener("offline", offline, { signal });
    window.addEventListener("online", invalidate, { signal });
    if (!navigator.onLine) offline();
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
          calcTable: this.calcTable,
          locale: this.locale,
          workspaceId,
          docId,
          command: encodeOperation(command),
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
      variables: {
        workspaceId,
        docId,
        historyId,
        locale: this.locale,
        calcTable: this.calcTable,
      },
      context: { signal },
    });
    signal.throwIfAborted();
    if (!workspace?.doc) throw new Error("MIX_WORKBOOK_UNAVAILABLE");
    const book = workspace.doc.workbook;
    if (this.calcTable && !book.calcTable)
      throw new Error("MIX_CALC_TABLE_UNAVAILABLE");
    if (this.historyId === undefined && book.revisionId !== book.headId)
      throw new Error("MIX_WORKBOOK_HEAD_CHANGED");
    return book;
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
        position: {
          ...position,
          historyId,
          calcTable: this.calcTable,
          locale: this.locale,
        },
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
        position: { ...position, historyId, calcTable: this.calcTable, locale },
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
        position: {
          ...position,
          historyId,
          calcTable: this.calcTable,
          locale: this.locale,
        },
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
        position: {
          ...position,
          historyId,
          calcTable: this.calcTable,
          locale: this.locale,
        },
      },
      context: { signal },
    });
    return selected(workspace?.doc?.workbookFormula, position, signal);
  }

  async find(revisionId: string, query: FindQuery, signal: AbortSignal) {
    const { workspaceId, docId, historyId, locale } = this;
    const { workspace } = await this.server.gql({
      query: getWorkbookFindQuery,
      variables: {
        workspaceId,
        docId,
        input: {
          revisionId,
          historyId,
          locale,
          sheetId: query.sheetId ?? null,
          query: query.query,
          matchCase: query.matchCase,
          wholeCell: query.wholeCell,
          lookInFormulas: query.lookInFormulas,
          limit: query.limit,
        },
      },
      context: { signal },
    });
    signal.throwIfAborted();
    if (!workspace?.doc) throw new Error("MIX_WORKBOOK_UNAVAILABLE");
    return workspace.doc.workbookFind;
  }

  async filterChoices(
    revisionId: string,
    sheetId: string,
    column: number,
    signal: AbortSignal,
  ) {
    const { workspaceId, docId, historyId } = this;
    const { workspace } = await this.server.gql({
      query: getWorkbookFilterChoicesQuery,
      variables: {
        workspaceId,
        docId,
        revisionId,
        historyId,
        sheetId,
        column,
      },
      context: { signal },
    });
    signal.throwIfAborted();
    if (!workspace?.doc) throw new Error("MIX_WORKBOOK_UNAVAILABLE");
    return workspace.doc.workbookFilterChoices;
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
