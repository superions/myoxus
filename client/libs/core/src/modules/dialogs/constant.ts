import type {
  TaskReferenceSource,
  TaskReferenceTarget,
  TaskReferenceInsertionState,
} from "../database/tasks/task-reference-insertion";
import type { RefObject } from "react";
import type { FilterParams } from "../collection-rules";
import type { EdgelessSnapshotPreflightResult } from "@virgultum/editor/blocks/surface";
import type { DocMode } from "@virgultum/editor/model";

import type { ServerPdfExportResult } from "../pdf-export/run-server-export";
import type {
  PdfExportDialogBootstrap,
  PdfExportDialogFormValue,
} from "../pdf-export/types";
import type { WorkspaceMetadata } from "../workspace";
import type { WorkspaceContentOperationDialogProps } from "../workspace-content-operation";

export type UserSettingTab =
  | "shortcuts"
  | "notifications"
  | "appearance"
  | "language-region"
  | "about"
  | "backup" // electron only
  | "experimental-features"
  | "editor"
  | "journal"
  | "account"
  | "security"
  | "meetings";

export type WorkspaceSettingTab =
  `workspace:${"preference" | "properties" | "documents" | "members" | "storage" | "integrations" | "embedding" | "search" | "pdf-export" | "organization"}`;

export type SettingTab = UserSettingTab | WorkspaceSettingTab;

export type GLOBAL_DIALOG_SCHEMA = {
  "create-workspace": (props: {
    serverId?: string;
    /** Optional CreateWorkspace setup package ID (e.g. `myoxus.assistant.workspace.explore-myoxus`) pre-selected in Browser Web. */
    initialStarterPackageId?: string;
    returnFocusRef?: RefObject<HTMLElement | null>;
  }) => {
    metadata: WorkspaceMetadata;
    defaultDocId?: string;
  };
  "import-workspace": (props?: {
    returnFocusRef?: RefObject<HTMLElement | null>;
  }) => {
    workspace: WorkspaceMetadata;
  };
  "import-template": (props: {
    templateName: string;
    templateMode: DocMode;
    snapshotUrl: string;
  }) => void;
  "sign-in": (props: { server?: string; step?: string }) => void;
  "change-password": (props: { server?: string }) => void;
  "verify-email": (props: { server?: string; changeEmail?: boolean }) => void;
  "enable-cloud": (props: {
    workspaceId: string;
    openPageId?: string;
    serverId?: string;
  }) => boolean;
  "deleted-account": () => void;
};

export type WORKSPACE_DIALOG_SCHEMA = {
  "task-card-create": (props: {
    openingOwnerIdentity: string;
    source: TaskReferenceSource;
    anchor: HTMLElement;
    isCurrent: () => boolean;
    onInsertReference: (
      requestId: string,
      target: TaskReferenceTarget,
      source: TaskReferenceSource,
    ) => Promise<TaskReferenceInsertionState>;
    onInserted: (requestId: string) => void;
  }) => void;
  "bpmn-editor": (props: {
    session: import("../bpmn-editor/session").BpmnEditorSession;
  }) => import("@virgultum/core/services").MyoxusBpmnEditorCloseResult;
  "template-inputs": (props: {
    prompt: import("../template-doc/services/template-input-prompt").TemplateInputPrompt;
  }) => void;
  "task-reference-insert": (props: {
    openingOwnerIdentity: string;
    source: TaskReferenceSource;
    returnFocusRef?: RefObject<HTMLElement | null>;
    onInsertReference: (
      intentId: string,
      target: TaskReferenceTarget,
      source: TaskReferenceSource,
    ) => Promise<TaskReferenceInsertionState>;
  }) => void;
  "task-capture": (props: {
    sourceDocumentId: string;
    sourceExternalId: string;
    openingOwnerIdentity: string;
    /** Live source-scope refresh only; never persisted with a capture attempt. */
    onConfirmed?: () => void;
    onCaptureReleased?: (requestId: string) => void;
    onInsertReference?: (
      requestId: string,
      target: TaskReferenceTarget,
      source: TaskReferenceSource,
    ) => Promise<TaskReferenceInsertionState>;
    blockId: string;
    selectionAnchor?: string;
    excerpt: string;
    returnFocusRef?: RefObject<HTMLElement | null>;
  }) => void;
  "user-settings": (props: {
    activeTab?: UserSettingTab;
    scrollAnchor?: string;
  }) => void;
  "workspace-settings": (props: {
    activeTab?: WorkspaceSettingTab;
    scrollAnchor?: string;
  }) => void;
  "office-file-insert": (props: {
    file: File;
    targetDocId: string;
    onInsertBlocks: (
      payload: import("../../editor/virgultum/doc-editor/office-block-insert").OfficeBlocksPayload,
    ) => void;
    onInsertLinkedSubPage: (pageId: string) => void;
    onKeepAttachment: () => Promise<void>;
  }) => void;
  "doc-info": (props: {
    docId: string;
    returnFocusRef?: RefObject<HTMLElement | null>;
    /** Narrow the existing permission checks for read-only editor contexts. */
    readonly?: boolean;
    /** Optional initial tab when opening directly into review & planning details. */
    initialTab?: "edit" | "information" | "review" | "system";
  }) => void;
  "doc-selector": (props: {
    init: string[];
    multiple?: boolean;
    extraFilters?: readonly FilterParams[];
    returnFocusRef?: RefObject<HTMLElement | null>;
    onBeforeConfirm?: (ids: string[], cb: () => void) => void;
  }) => string[];
  "collection-selector": (props: {
    init: string[];
    returnFocusRef?: RefObject<HTMLElement | null>;
    onBeforeConfirm?: (ids: string[], cb: () => void) => void;
  }) => string[];
  "database-selector": (props: {
    init?: string[];
    returnFocusRef?: RefObject<HTMLElement | null>;
  }) => { databaseId: string; viewId?: string | null } | undefined;
  "collection-editor": (props: {
    collectionId: string;
    mode?: "page" | "rule";
    returnFocusRef?: RefObject<HTMLElement | null>;
  }) => void;
  "tag-selector": (props: {
    init: string[];
    returnFocusRef?: RefObject<HTMLElement | null>;
    onBeforeConfirm?: (ids: string[], cb: () => void) => void;
  }) => string[];
  "date-selector": (props: {
    position?: [number, number, number, number]; // [x, y, width, height]
    onSelect?: (date?: string) => void;
  }) => string;
  import: (props?: {
    xlsxId?: string;
    targetFolderId?: string;
    returnFocusRef?: RefObject<HTMLElement | null>;
    bpmnImport?: import("../mermaid-diagrams/services/bpmn-import").BpmnImportResult;
  }) => {
    docIds: string[];
    entryId?: string;
    isWorkspaceFile?: boolean;
    opened?: boolean;
  };
  "event-edit": (props: {
    /** Undefined = create mode; defined = edit mode. */
    eventId?: string;
    /** The clicked original key stays separate from a moved display range. */
    occurrence?: {
      instanceStart: string;
      startsAt: string;
      endsAt: string;
      title: string;
      protocolExternalId?: string | null;
    };
    intent?: "delete";
    /** Pre-fill the start date in create mode (ISO date string). */
    defaultDate?: string;
    /** Link the created event to a journal or other doc. */
    sourceDocId?: string;
  }) => string | null;
  "event-block-remove": (props: { eventId: string }) => boolean;
  "meeting-scheduling": (props?: {
    /** Pre-fill the start date (ISO date `YYYY-MM-DD`). */
    defaultDate?: string;
    /** Optional initial title (e.g. from editor slash command context). */
    initialTitle?: string;
    /** Optional launching document key (e.g. `/meeting` slash command). */
    sourceDocId?: string;
    returnFocusRef?: RefObject<HTMLElement | null>;
  }) => {
    eventId: string;
    protocolExternalId?: string | null;
    folderId?: string | null;
  } | null;
  "pdf-export": (props: {
    workspaceId: string;
    docId: string;
    docTitle: string;
    bootstrap: PdfExportDialogBootstrap;
    onBeforeStart?: () => Promise<boolean | void>;
    returnFocusRef?: RefObject<HTMLElement | null>;
    initialTemplateId?: string | null;
    initialFormValue?: PdfExportDialogFormValue;
  }) => ServerPdfExportResult | null;
  "pdf-export-edgeless-preflight": (props: {
    result: EdgelessSnapshotPreflightResult;
  }) => boolean;
  "workspace-content-operation": (
    props: WorkspaceContentOperationDialogProps,
  ) => void;
  "okf-bundle-export": (props?: {
    folderId?: string | null;
    allowScopeSelection?: boolean;
    returnFocusRef?: RefObject<HTMLElement | null>;
  }) => void;
  "okf-bundle-import": (props?: {
    targetFolderId?: string | null;
    returnFocusRef?: RefObject<HTMLElement | null>;
  }) => {
    imported?: boolean;
    targetFolderId?: string | null;
  };
};
