/** @vitest-environment happy-dom */
import { Framework, LiveData } from "@myoxus/infra";
import { afterEach, expect, test, vi } from "vitest";
import { DocsService } from "../../modules/doc/services/docs";
import { DocsStore } from "../../modules/doc/stores/docs";
import { DocPropertiesStore } from "../../modules/doc/stores/doc-properties";
import { DocCreateMiddleware } from "../../modules/doc/providers/doc-create-middleware";
import { DocRecordList } from "../../modules/doc/entities/record-list";
import type { DocRecord } from "../../modules/doc/entities/record";
import { WorkspaceService } from "../../modules/workspace/services/workspace";
import { WorkspaceServerService } from "../../modules/server/services/workspace-server";
import { FetchService } from "../../modules/server/services/fetch";
import { GuardService } from "../../modules/permissions/services/guard";
import { openFilesWith } from "@virgultum/editor/shared/utils";
import { StoreExtensionManager } from "@virgultum/editor/ext-loader";
import { getInternalStoreExtensions } from "@virgultum/editor/extensions/store";
import { TestWorkspace } from "@virgultum/core/store/test";
import { imageDownloadFilename } from "./doc-editor/page-image";
import {
  insertOfficeBlocksIntoPage,
  type OfficeBlocksPayload,
} from "./doc-editor/office-block-insert";
import { officeAttachmentConvertState } from "./doc-editor/page-attachment";

const cleanups: (() => void)[] = [];
afterEach(() => {
  cleanups
    .splice(0)
    .reverse()
    .forEach((cleanup) => cleanup());
  vi.restoreAllMocks();
  vi.unstubAllGlobals();
});

function setup(options?: { canCreate?: () => Promise<boolean> }) {
  const fetch = vi.fn(
    async (_input?: string | URL | Request, _init?: RequestInit) =>
      new Response(
        JSON.stringify({
          id: "server-page",
          title: "Word title",
          warnings: [],
          bestEffort: true,
        }),
        { status: 201 },
      ),
  );
  const waitForCreateAcknowledgement = vi.fn(
    async (_id: string, _signal?: AbortSignal, canonicalRoot = false) => {
      if (canonicalRoot)
        throw new Error(
          "Server-created membership has no local registration-owner marker",
        );
    },
  );
  const waitForDocSynced = vi.fn(async () => {});
  const markLocalEditorKindCreated = vi.fn();
  const release = vi.fn();
  const createDoc = vi.fn(() => {
    throw new Error("DOCX must never create a client page");
  });
  const workspace = {
    id: "origin-workspace",
    flavour: "myoxus",
    name$: new LiveData("Origin workspace"),
    docCollection: { createDoc },
  };
  const framework = new Framework();
  framework
    .service(DocsService, [
      DocsStore,
      DocPropertiesStore,
      [DocCreateMiddleware],
    ])
    .store(DocsStore, {
      addPriorityLoad: vi.fn(() => release),
      markLocalEditorKindCreated,
      waitForCreateAcknowledgement,
      waitForDocSynced,
      watchDocIds: () => new LiveData<string[]>([]),
      watchTrashDocIds: () => new LiveData<string[]>([]),
      watchNonTrashDocIds: () => new LiveData<string[]>([]),
      watchDocListReady: () => new LiveData(true),
    } as unknown as DocsStore)
    .store(DocPropertiesStore, {} as DocPropertiesStore)
    .entity(DocRecordList, [DocsStore])
    .service(WorkspaceService, { workspace } as unknown as WorkspaceService)
    .service(WorkspaceServerService, {
      server: {
        scope: {
          get: (type: unknown) => {
            if (type !== FetchService) throw new Error("Unexpected service");
            return { fetch };
          },
        },
      },
    } as unknown as WorkspaceServerService)
    .service(GuardService, {
      can: vi.fn(async () => (options?.canCreate ? options.canCreate() : true)),
    } as unknown as GuardService);
  const provider = framework.provider();
  cleanups.push(() => provider.dispose());
  const docs = provider.get(DocsService);
  vi.spyOn(docs.list, "doc$").mockReturnValue(
    new LiveData<DocRecord | undefined>({} as DocRecord),
  );
  const waitForSyncReady = vi.fn(async () => {});
  const open = vi
    .spyOn(docs, "open")
    .mockReturnValue({ doc: { waitForSyncReady }, release: vi.fn() } as never);
  return {
    docs,
    fetch,
    createDoc,
    release,
    markLocalEditorKindCreated,
    waitForCreateAcknowledgement,
    waitForDocSynced,
    waitForSyncReady,
    open,
  };
}

test.each(["file", "attachment"])(
  "XLSX %s retries an uncertain commit with the original operation and ignores a late acknowledgement",
  async (source) => {
    const { docs, fetch, open } = setup();
    const operation = docs.xlsxImport;
    const first = Promise.withResolvers<Response>();
    fetch
      .mockReturnValueOnce(first.promise)
      .mockResolvedValueOnce(
        Response.json({ id: "committed", title: "Budget" }, { status: 200 }),
      );
    const pick = vi.fn(async () =>
      source === "file"
        ? new File(["book"], "Budget.xlsx")
        : { name: "Budget.xlsx", blobKey: "stored-key" },
    );
    const id = operation.begin(pick)!;
    await vi.waitFor(() => expect(fetch).toHaveBeenCalledTimes(1));
    operation.cancel(id);
    expect(operation.begin(pick)).toBe(id);
    operation.retry(id);
    await vi.waitFor(() =>
      expect(operation.state$.value).toMatchObject({
        status: "complete",
        id: "committed",
      }),
    );
    expect(pick).toHaveBeenCalledTimes(1);
    expect(fetch).toHaveBeenCalledTimes(2);
    for (const [url, init] of fetch.mock.calls) {
      const endpoint = "/api/workspaces/origin-workspace/docs/import/xlsx";
      if (source === "attachment") {
        expect(url).toBe(endpoint + "/from-blob");
        expect(JSON.parse(String(init?.body))).toEqual({
          operationId: id,
          filename: "Budget.xlsx",
          blobKey: "stored-key",
        });
        continue;
      }
      expect(url).toBe(endpoint);
      const form = init!.body as FormData;
      expect(form.get("operationId")).toBe(id);
      expect(await (form.get("file") as File).text()).toBe("book");
    }
    const newer = operation.begin(async () => new File(["invalid"], "bad.xls"));
    first.resolve(
      Response.json({ id: "committed", title: "Budget" }, { status: 201 }),
    );
    await new Promise((resolve) => setTimeout(resolve, 0));
    expect(operation.state$.value).toMatchObject({
      operationId: newer,
      status: "error",
      reason: "format",
    });
    expect(open).not.toHaveBeenCalled();
  },
);

test("DOCX shares one owned request, defaults to native Textdokument without mounting Virgultum, and preserves secondary Page conversion", async () => {
  const {
    docs,
    fetch,
    createDoc,
    release,
    markLocalEditorKindCreated,
    waitForCreateAcknowledgement,
    waitForDocSynced,
    waitForSyncReady,
    open,
  } = setup();
  const file = new File(["Word upload bytes"], "Überblick.docx");
  let choose!: (file: File) => void;
  const select = vi.fn(
    () =>
      new Promise<File>((resolve) => {
        choose = resolve;
      }),
  );
  const first = docs.importDocx(select, "/workspace/origin-workspace/source");
  const duplicate = docs.importDocx(
    select,
    "/workspace/origin-workspace/other",
  );
  expect(duplicate).toBe(first);
  expect(select).toHaveBeenCalledTimes(1);
  choose(file);
  const result = await first;
  expect(result).toMatchObject({
    status: "complete",
    mode: "word_doc",
    id: "server-page",
    filename: "Überblick.docx",
    workspaceId: "origin-workspace",
    origin: "/workspace/origin-workspace/source",
    ready: true,
  });
  expect(fetch).toHaveBeenCalledTimes(1);
  const [url, options] = fetch.mock.calls[0] as unknown as [
    string,
    RequestInit,
  ];
  expect(url).toBe("/api/workspaces/origin-workspace/docs/import/word-doc");
  expect(options.credentials).toBe("include");
  expect((options.body as FormData).get("file")).toBeInstanceOf(File);
  expect(markLocalEditorKindCreated).toHaveBeenCalledWith(
    "server-page",
    "word_document",
  );
  expect(open).not.toHaveBeenCalled();
  expect(waitForCreateAcknowledgement).not.toHaveBeenCalled();
  expect(waitForSyncReady).not.toHaveBeenCalled();
  expect(waitForDocSynced).not.toHaveBeenCalled();
  expect(release).toHaveBeenCalledTimes(1);
  expect(createDoc).not.toHaveBeenCalled();
  const next = await docs.importDocx(async () => file, "/next-origin", {
    mode: "page",
  });
  expect(next?.status).toBe("complete");
  expect(next?.mode).toBe("page");
  expect(next?.attemptId).not.toBe(result?.attemptId);
  expect(fetch.mock.calls[1]?.[0]).toBe(
    "/api/workspaces/origin-workspace/docs/import/office",
  );
  expect(open).toHaveBeenCalledWith("server-page", { readonly: true });
  expect(waitForCreateAcknowledgement).toHaveBeenCalledWith(
    "server-page",
    expect.any(AbortSignal),
  );
  expect(waitForSyncReady).toHaveBeenCalledWith(expect.any(AbortSignal));
  docs.dismissDocxImportResult(result!.attemptId);
  expect(docs.docxImport$.value).toBe(next);
  docs.dismissDocxImportResult(next!.attemptId);
  expect(docs.docxImport$.value).toBeNull();
});

test("picker cancellation is neutral; a lost response is not a safe creation retry", async () => {
  const { docs, fetch, createDoc } = setup();
  const pickerError = vi.spyOn(console, "error").mockImplementation(() => {});
  vi.stubGlobal(
    "showOpenFilePicker",
    vi.fn(async () => {
      throw new DOMException("Cancelled", "AbortError");
    }),
  );
  expect(
    await docs.importDocx(
      async () => (await openFilesWith("Office", false))?.[0],
      "/origin",
    ),
  ).toBeNull();
  expect(docs.docxImport$.value).toBeNull();
  expect(fetch).not.toHaveBeenCalled();
  expect(pickerError).not.toHaveBeenCalled();
  fetch.mockRejectedValueOnce(new TypeError("Network connection lost"));
  const select = vi.fn(async () => new File(["bytes"], "source.docx"));
  expect(await docs.importDocx(select, "/origin")).toMatchObject({
    status: "error",
    reason: "unknown",
  });
  await docs.importDocx(select, "/other");
  expect(select).toHaveBeenCalledTimes(1);
  expect(fetch).toHaveBeenCalledTimes(1);
  expect(createDoc).not.toHaveBeenCalled();
});

test("imageDownloadFilename derives extension from actual MIME type or key for uncaptioned images", () => {
  expect(imageDownloadFilename("b1", undefined, "image/svg+xml")).toBe(
    "image-b1.svg",
  );
  expect(imageDownloadFilename("b2", undefined, "image/webp")).toBe(
    "image-b2.webp",
  );
  expect(imageDownloadFilename("b3", undefined, "image/jpeg")).toBe(
    "image-b3.jpg",
  );
  expect(imageDownloadFilename("b4", undefined, "image/gif")).toBe(
    "image-b4.gif",
  );
  expect(
    imageDownloadFilename("b5", undefined, undefined, "docx-import/abc.svg"),
  ).toBe("image-b5.svg");
  expect(imageDownloadFilename("b6", "Diagram.svg", "image/png")).toBe(
    "Diagram.svg",
  );
});

test("insertOfficeBlocksIntoPage remaps IDs, anchors footnotes on owning note, rewrites local links, and undoes in one step", () => {
  const extensions = new StoreExtensionManager(
    getInternalStoreExtensions(),
  ).get("store");
  const collection = new TestWorkspace();
  collection.storeExtensions = extensions;
  collection.meta.initialize();
  cleanups.push(() => {
    collection.forceStop();
    collection.dispose();
  });
  const doc = collection.createDoc("target-page");
  doc.load();
  const store = doc.getStore();
  const pageId = store.addBlock("myoxus:page", {});
  const noteId = store.addBlock("myoxus:note", {}, pageId);
  const existingListId = store.addBlock("myoxus:list", {}, noteId);
  store.resetHistory();

  const payload: OfficeBlocksPayload = {
    title: "Imported Section",
    contentRootIds: ["src-p1", "src-p2", "src-callout"],
    footnoteDefinitionIds: ["src-fn1"],
    warnings: [],
    bestEffort: true,
    blocks: [
      {
        id: "src-p1",
        flavour: "myoxus:paragraph",
        children: ["src-p1-child"],
        props: {
          type: "text",
          text: {
            "$virgultum:internal:text$": true,
            delta: [
              { insert: "See target " },
              {
                insert: "here",
                attributes: { link: "?blockIds=src-p2" },
              },
              {
                insert: " ",
                attributes: {
                  footnote: { label: "1", definitionId: "src-fn1" },
                },
              },
            ],
          },
        },
      },
      {
        id: "src-p1-child",
        flavour: "myoxus:paragraph",
        children: [],
        props: {
          type: "text",
          text: {
            "$virgultum:internal:text$": true,
            delta: [{ insert: "Nested paragraph child" }],
          },
        },
      },
      {
        id: "src-p2",
        flavour: "myoxus:paragraph",
        children: [],
        props: {
          type: "text",
          text: {
            "$virgultum:internal:text$": true,
            delta: [
              {
                insert: "Back to top",
                attributes: { link: "#src-p1" },
              },
            ],
          },
        },
      },
      {
        id: "src-callout",
        flavour: "myoxus:callout",
        children: ["src-callout-body"],
        props: {},
      },
      {
        id: "src-callout-body",
        flavour: "myoxus:paragraph",
        children: [],
        props: {
          type: "text",
          text: {
            "$virgultum:internal:text$": true,
            delta: [{ insert: "Callout child body" }],
          },
        },
      },
      {
        id: "src-fn1",
        flavour: "myoxus:footnote-definition",
        children: ["src-fn1-body"],
        props: {
          label: "1",
          placement: "footnote",
        },
      },
      {
        id: "src-fn1-body",
        flavour: "myoxus:paragraph",
        children: [],
        props: {
          type: "text",
          text: {
            "$virgultum:internal:text$": true,
            delta: [{ insert: "Footnote explanation" }],
          },
        },
      },
    ],
  };

  // Insert inside a list item; footnote definition must still attach to owning myoxus:note.
  const first = insertOfficeBlocksIntoPage(store, existingListId, 0, payload);
  expect(first.insertedContentIds).toHaveLength(3);
  expect(first.insertedFootnoteIds).toHaveLength(1);
  expect(first.insertedContentIds).not.toContain("src-p1");
  expect(first.insertedFootnoteIds[0]).not.toBe("src-fn1");

  const listModel = store.getModelById(existingListId)!;
  const noteModel = store.getModelById(noteId)!;
  expect(listModel.children.map((c) => c.id)).toEqual(first.insertedContentIds);
  expect(noteModel.children.map((c) => c.id)).toContain(
    first.insertedFootnoteIds[0],
  );
  expect(listModel.children.map((c) => c.id)).not.toContain(
    first.insertedFootnoteIds[0],
  );

  // Depth >= 1 child subtrees (nested paragraphs, callout bodies, footnote bodies)
  // must all materialize inside the single transaction rather than being dropped.
  const p1Model = store.getModelById(first.insertedContentIds[0])!;
  expect(p1Model.children).toHaveLength(1);
  expect(p1Model.children[0]!.id).not.toBe("src-p1-child");
  expect(p1Model.children[0]!.text?.toString()).toBe("Nested paragraph child");

  const calloutModel = store.getModelById(first.insertedContentIds[2])!;
  expect(calloutModel.children).toHaveLength(1);
  expect(calloutModel.children[0]!.id).not.toBe("src-callout-body");
  expect(calloutModel.children[0]!.text?.toString()).toBe("Callout child body");

  const footnoteModel = store.getModelById(first.insertedFootnoteIds[0])!;
  expect(footnoteModel.children).toHaveLength(1);
  expect(footnoteModel.children[0]!.id).not.toBe("src-fn1-body");
  expect(footnoteModel.children[0]!.text?.toString()).toBe(
    "Footnote explanation",
  );

  const p1Delta = (
    store.getModelById(first.insertedContentIds[0]) as unknown as {
      props: {
        text: {
          toDelta: () => Array<{ attributes?: Record<string, unknown> }>;
        };
      };
    }
  ).props.text.toDelta();
  expect(p1Delta[1]?.attributes?.link).toBe(
    `?blockIds=${encodeURIComponent(first.insertedContentIds[1])}`,
  );
  expect(
    (p1Delta[2]?.attributes?.footnote as { definitionId?: string })
      ?.definitionId,
  ).toBe(first.insertedFootnoteIds[0]);

  const p2Delta = (
    store.getModelById(first.insertedContentIds[1]) as unknown as {
      props: {
        text: {
          toDelta: () => Array<{ attributes?: Record<string, unknown> }>;
        };
      };
    }
  ).props.text.toDelta();
  expect(p2Delta[0]?.attributes?.link).toBe(`#${first.insertedContentIds[0]}`);

  // Repeated insertion creates distinct IDs without colliding.
  const second = insertOfficeBlocksIntoPage(store, existingListId, 2, payload);
  expect(second.insertedContentIds[0]).not.toBe(first.insertedContentIds[0]);
  expect(second.insertedFootnoteIds[0]).not.toBe(first.insertedFootnoteIds[0]);

  // Single-step Undo removes the entire second insertion atomically.
  store.undo();
  expect(store.getModelById(second.insertedContentIds[0])).toBeNull();
  expect(store.getModelById(second.insertedContentIds[1])).toBeNull();
  expect(store.getModelById(second.insertedFootnoteIds[0])).toBeNull();
  expect(store.getModelById(first.insertedContentIds[0])).not.toBeNull();
  expect(store.getModelById(first.insertedFootnoteIds[0])).not.toBeNull();
});

test("DocsService.importOfficeBlocks and convertBlobToDoc call dedicated endpoints and gate attachment conversion", async () => {
  const { docs, fetch } = setup();
  fetch.mockResolvedValueOnce(
    new Response(
      JSON.stringify({
        title: "Blocks Title",
        contentRootIds: ["b1"],
        footnoteDefinitionIds: [],
        blocks: [
          { id: "b1", flavour: "myoxus:paragraph", props: {}, children: [] },
        ],
        warnings: [],
        bestEffort: true,
      }),
      { status: 200 },
    ),
  );
  const blocksRes = await docs.importOfficeBlocks({
    file: new File(["bytes"], "notes.docx"),
    targetDocId: "page-1",
  });
  expect(blocksRes.ok).toBe(true);
  expect(fetch.mock.calls[0]?.[0]).toBe(
    "/api/workspaces/origin-workspace/docs/import/office/blocks",
  );

  const blobRes = await docs.convertBlobToDoc({
    blobKey: "attachments/doc.docx",
    filename: "doc.docx",
    origin: "/page-1",
  });
  expect(blobRes?.status).toBe("complete");
  expect(fetch.mock.calls[1]?.[0]).toBe(
    "/api/workspaces/origin-workspace/docs/import/word-doc/from-blob",
  );

  const pageBlobRes = await docs.convertBlobToDoc({
    blobKey: "attachments/doc.docx",
    filename: "doc.docx",
    origin: "/page-1",
    mode: "page",
  });
  expect(pageBlobRes?.status).toBe("complete");
  expect(fetch.mock.calls[2]?.[0]).toBe(
    "/api/workspaces/origin-workspace/docs/import/office/from-blob",
  );

  // Attachment toolbar convert gating: synced vs uploading vs readonly vs local.
  expect(
    officeAttachmentConvertState({
      name: "report.docx",
      type: "application/vnd.openxmlformats-officedocument.wordprocessingml.document",
      readonly: false,
      storeReadonly: false,
      workspaceFlavour: "myoxus",
      hasServer: true,
      online: true,
      canCreateDoc: true,
      hasDocsService: true,
      sourceId: "blob-123",
      needUpload: false,
      loading: false,
    }),
  ).toEqual({ visible: true, uploading: false, enabled: true });

  expect(
    officeAttachmentConvertState({
      name: "report.docx",
      type: "",
      readonly: false,
      storeReadonly: false,
      workspaceFlavour: "myoxus",
      hasServer: true,
      online: true,
      canCreateDoc: true,
      hasDocsService: true,
      sourceId: "blob-123",
      needUpload: true,
      loading: false,
    }),
  ).toEqual({ visible: true, uploading: true, enabled: false });

  expect(
    officeAttachmentConvertState({
      name: "report.docx",
      type: "",
      readonly: true,
      storeReadonly: true,
      workspaceFlavour: "myoxus",
      hasServer: true,
      online: true,
      canCreateDoc: true,
      hasDocsService: true,
      sourceId: "blob-123",
      needUpload: false,
      loading: false,
    }),
  ).toEqual({ visible: false, uploading: false, enabled: false });

  expect(
    officeAttachmentConvertState({
      name: "report.docx",
      type: "",
      readonly: false,
      storeReadonly: false,
      workspaceFlavour: "local",
      hasServer: false,
      online: true,
      canCreateDoc: true,
      hasDocsService: true,
      sourceId: "blob-123",
      needUpload: false,
      loading: false,
    }),
  ).toEqual({ visible: true, uploading: false, enabled: false });

  expect(
    officeAttachmentConvertState({
      name: "legacy.odt",
      type: "application/vnd.oasis.opendocument.text",
      readonly: false,
      storeReadonly: false,
      workspaceFlavour: "myoxus",
      hasServer: true,
      online: true,
      canCreateDoc: true,
      hasDocsService: true,
      sourceId: "blob-odt",
      needUpload: false,
      loading: false,
    }),
  ).toEqual({ visible: true, uploading: false, enabled: true });
});

test("DocsService.importDocx handles .odt/.doc/.rtf and ephemeral password unlock retry cleanly", async () => {
  const { docs, fetch } = setup();
  const odt = new File(["odt-bytes"], "budget.odt", {
    type: "application/vnd.oasis.opendocument.text",
  });
  fetch.mockResolvedValueOnce(
    new Response(JSON.stringify({ code: "password_required" }), {
      status: 422,
    }),
  );
  fetch.mockResolvedValueOnce(
    new Response(JSON.stringify({ code: "invalid_password" }), { status: 422 }),
  );
  fetch.mockResolvedValueOnce(
    new Response(
      JSON.stringify({
        id: "unlocked-odt-page",
        title: "Budget ODT",
        warnings: [],
        bestEffort: true,
      }),
      { status: 201 },
    ),
  );

  const first = await docs.importDocx(async () => odt, "/all");
  expect(first).toMatchObject({
    status: "error",
    reason: "password_required",
    canRetryWithPassword: true,
  });

  const second = await docs.retryOfficeImportWithPassword(
    first!.attemptId,
    "wrong-pw",
  );
  expect(second).toMatchObject({
    status: "error",
    reason: "invalid_password",
    canRetryWithPassword: true,
  });
  const secondBody = (fetch.mock.calls[1]?.[1] as RequestInit | undefined)
    ?.body as FormData;
  expect(secondBody.get("password")).toBe("wrong-pw");

  const third = await docs.retryOfficeImportWithPassword(
    second!.attemptId,
    "correct-pw",
  );
  expect(third).toMatchObject({
    status: "complete",
    id: "unlocked-odt-page",
    title: "Budget ODT",
  });

  const callsAfterUnlock = fetch.mock.calls.length;
  await docs.retryOfficeImportWithPassword(second!.attemptId, "correct-pw");
  expect(fetch.mock.calls.length).toBe(callsAfterUnlock);

  // `.docm`/`.dotx`/`.dotm` are accepted in native `word_doc` mode (honoring MIME policy)
  // and rejected client-side in `page` mode without hitting `/docs/import/office`.
  const dotm = new File(["macro-template"], "letter.dotm", {
    type: "application/vnd.ms-word.template.macroEnabled.12",
  });
  const rejectedPage = await docs.importDocx(async () => dotm, "/all", {
    mode: "page",
  });
  expect(rejectedPage).toMatchObject({ status: "error", reason: "format" });
  expect(fetch.mock.calls.length).toBe(callsAfterUnlock);

  fetch.mockResolvedValueOnce(
    new Response(JSON.stringify({ code: "mime_policy_blocked" }), {
      status: 422,
    }),
  );
  const blocked = await docs.importDocx(async () => dotm, "/all");
  expect(blocked).toMatchObject({ status: "error", reason: "policy" });

  // Encrypted blob promotion retry preserves mode, declaredMime, and sourceDocId.
  fetch.mockResolvedValueOnce(
    new Response(JSON.stringify({ code: "password_required" }), {
      status: 422,
    }),
  );
  fetch.mockResolvedValueOnce(
    new Response(JSON.stringify({ id: "promoted-doc", title: "Promoted" }), {
      status: 201,
    }),
  );
  const lockedBlob = await docs.convertBlobToDoc({
    blobKey: "blob-secret",
    filename: "memo.dotx",
    origin: "/doc-1",
    mode: "word_doc",
    declaredMime:
      "application/vnd.openxmlformats-officedocument.wordprocessingml.template",
    sourceDocId: "page-origin",
  });
  expect(lockedBlob).toMatchObject({
    status: "error",
    reason: "password_required",
    canRetryWithPassword: true,
  });
  const unlockedBlob = await docs.retryOfficeImportWithPassword(
    lockedBlob!.attemptId,
    "unlock-123",
  );
  expect(unlockedBlob).toMatchObject({
    status: "complete",
    mode: "word_doc",
    id: "promoted-doc",
  });
  const retryReq = fetch.mock.calls.at(-1) as unknown as [string, RequestInit];
  expect(retryReq[0]).toBe(
    "/api/workspaces/origin-workspace/docs/import/word-doc/from-blob",
  );
  expect(JSON.parse(String(retryReq[1].body))).toEqual({
    blobKey: "blob-secret",
    filename: "memo.dotx",
    declaredMime:
      "application/vnd.openxmlformats-officedocument.wordprocessingml.template",
    password: "unlock-123",
    sourceDocId: "page-origin",
  });
});

test("convertBlobToDoc publishes importing state synchronously and importOfficeBlocks orders targetDocId before file", async () => {
  let resolveGuard!: (allowed: boolean) => void;
  const guardPromise = new Promise<boolean>((resolve) => {
    resolveGuard = resolve;
  });
  const { docs, fetch } = setup({
    canCreate: () => guardPromise,
  });
  fetch.mockResolvedValueOnce(
    new Response(
      JSON.stringify({
        id: "blob-converted-doc",
        title: "Converted",
        warnings: [],
        bestEffort: true,
      }),
      { status: 201 },
    ),
  );

  // `docxImport$` must be populated synchronously before GuardService resolves
  // so immediate toast callers attach to this attempt on initial and retry flows.
  const pending = docs.convertBlobToDoc({
    blobKey: "blob-sync-1",
    filename: "report.odt",
    origin: "/doc-1",
  });
  expect(docs.docxImport$.value).toMatchObject({
    status: "importing",
    filename: "report.odt",
  });
  resolveGuard(true);
  const done = await pending;
  expect(done).toMatchObject({ status: "complete", id: "blob-converted-doc" });

  // `importOfficeBlocks` must place `targetDocId` ahead of `file` in FormData.
  fetch.mockResolvedValueOnce(
    new Response(
      JSON.stringify({
        title: "Blocks",
        contentRootIds: [],
        footnoteDefinitionIds: [],
        blocks: [],
        warnings: [],
        bestEffort: true,
      }),
      { status: 200 },
    ),
  );
  const file = new File(["bytes"], "notes", {
    type: "application/vnd.oasis.opendocument.text",
  });
  await docs.importOfficeBlocks({ file, targetDocId: "page-target" });
  const form = (fetch.mock.calls.at(-1)?.[1] as RequestInit | undefined)
    ?.body as FormData;
  const keys = Array.from(form.keys());
  expect(keys.indexOf("targetDocId")).toBe(0);
  expect(keys.indexOf("file")).toBe(1);
  expect((form.get("file") as File).name).toBe("notes.odt");
});

test("insertOfficeBlocksIntoPage hoists schema-disallowed root blocks cleanly to owning note", () => {
  const added: Array<{ flavour: string; parentId: string; index?: number }> =
    [];
  const note = {
    id: "note-1",
    flavour: "myoxus:note",
    children: [{ id: "callout-1" }],
  };
  const callout = {
    id: "callout-1",
    flavour: "myoxus:callout",
    children: [],
  };
  const models = new Map<string, any>([
    ["note-1", note],
    ["callout-1", callout],
  ]);
  let seq = 1;
  const store = {
    readonly: false,
    workspace: { idGenerator: () => `gen-${seq++}` },
    schema: {
      flavourSchemaMap: new Map([
        ["myoxus:paragraph", {}],
        ["myoxus:table", {}],
      ]),
      safeValidate: (child: string, parent: string) =>
        !(child === "myoxus:table" && parent === "myoxus:callout"),
    },
    getModelById: (id: string) => models.get(id),
    getParent: (m: { id: string }) => (m.id === "callout-1" ? note : null),
    getBlocksByFlavour: (flavour: string) =>
      flavour === "myoxus:note" ? [note] : [],
    captureSync: vi.fn(),
    transact: (fn: () => void) => fn(),
    addBlock: (
      flavour: string,
      props: { id: string },
      parentId: string,
      index?: number,
    ) => {
      added.push({ flavour, parentId, index });
      models.set(props.id, { id: props.id, flavour, children: [] });
    },
  };

  const res = insertOfficeBlocksIntoPage(store as never, "callout-1", 0, {
    title: "Mixed",
    contentRootIds: ["p1", "t1"],
    footnoteDefinitionIds: [],
    blocks: [
      { id: "p1", flavour: "myoxus:paragraph", props: {}, children: [] },
      { id: "t1", flavour: "myoxus:table", props: {}, children: [] },
    ],
    warnings: [],
    bestEffort: true,
  });

  expect(res.insertedContentIds).toHaveLength(2);
  expect(added).toEqual([
    { flavour: "myoxus:paragraph", parentId: "callout-1", index: 0 },
    { flavour: "myoxus:table", parentId: "note-1", index: 1 },
  ]);
});

test("insertOfficeBlocksIntoPage hoists schema-disallowed nested children in order and keeps footnote tables inside footnote definitions", () => {
  const extensions = new StoreExtensionManager(
    getInternalStoreExtensions(),
  ).get("store");
  const collection = new TestWorkspace();
  collection.storeExtensions = extensions;
  collection.meta.initialize();
  cleanups.push(() => {
    collection.forceStop();
    collection.dispose();
  });
  const doc = collection.createDoc("nested-hoist-page");
  doc.load();
  const store = doc.getStore();
  const pageId = store.addBlock("myoxus:page", {});
  const noteId = store.addBlock("myoxus:note", {}, pageId);
  store.resetHistory();

  const res = insertOfficeBlocksIntoPage(store, noteId, 0, {
    title: "Nested Tables",
    contentRootIds: ["c1", "p-after"],
    footnoteDefinitionIds: ["fn1"],
    warnings: [],
    bestEffort: true,
    blocks: [
      {
        id: "c1",
        flavour: "myoxus:callout",
        props: {},
        children: ["c1-p", "c1-table"],
      },
      {
        id: "c1-p",
        flavour: "myoxus:paragraph",
        props: {
          type: "text",
          text: {
            "$virgultum:internal:text$": true,
            delta: [{ insert: "Callout text" }],
          },
        },
        children: [],
      },
      {
        id: "c1-table",
        flavour: "myoxus:table",
        props: {},
        children: [],
      },
      {
        id: "p-after",
        flavour: "myoxus:paragraph",
        props: {
          type: "text",
          text: {
            "$virgultum:internal:text$": true,
            delta: [{ insert: "After callout" }],
          },
        },
        children: [],
      },
      {
        id: "fn1",
        flavour: "myoxus:footnote-definition",
        props: { label: "1", placement: "footnote" },
        children: ["fn1-callout"],
      },
      {
        id: "fn1-callout",
        flavour: "myoxus:callout",
        props: {},
        children: ["fn1-table", "fn1-bookmark"],
      },
      {
        id: "fn1-table",
        flavour: "myoxus:table",
        props: {},
        children: [],
      },
      {
        id: "fn1-bookmark",
        flavour: "myoxus:bookmark",
        props: { url: "https://example.test" },
        children: [],
      },
    ],
  });

  const noteModel = store.getModelById(noteId)!;
  // Document order: [callout(c1-p), hoisted c1-table, p-after, fn1(fn1-callout, fn1-table)]
  // Disallowed bookmark inside footnote must NOT escape into the page body (`noteModel`).
  expect(noteModel.children.map((c) => c.flavour)).toEqual([
    "myoxus:callout",
    "myoxus:table",
    "myoxus:paragraph",
    "myoxus:footnote-definition",
  ]);
  const calloutModel = store.getModelById(res.insertedContentIds[0]!)!;
  expect(calloutModel.children.map((c) => c.flavour)).toEqual([
    "myoxus:paragraph",
  ]);
  const fnModel = store.getModelById(res.insertedFootnoteIds[0]!)!;
  expect(fnModel.children.map((c) => c.flavour)).toEqual([
    "myoxus:callout",
    "myoxus:table",
  ]);

  // Single-step Undo removes all inserted and hoisted blocks atomically.
  store.undo();
  expect(store.getModelById(noteId)!.children).toHaveLength(0);
});

test("insertFilesAfterPageBlock hoists disallowed attachments out of footnotes without aborting mixed batches", async () => {
  const { insertFilesAfterPageBlock } =
    await import("./doc-editor/page-block-actions");
  const extensions = new StoreExtensionManager(
    getInternalStoreExtensions(),
  ).get("store");
  const collection = new TestWorkspace();
  collection.storeExtensions = extensions;
  collection.meta.initialize();
  cleanups.push(() => {
    collection.forceStop();
    collection.dispose();
  });
  const doc = collection.createDoc("mixed-batch-footnote");
  doc.load();
  const store = doc.getStore();
  const pageId = store.addBlock("myoxus:page", {});
  const noteId = store.addBlock("myoxus:note", {}, pageId);
  const fnId = store.addBlock(
    "myoxus:footnote-definition",
    { label: "1", placement: "footnote" },
    noteId,
  );
  const fnParaId = store.addBlock("myoxus:paragraph", {}, fnId);
  const fnPara = store.getModelById(fnParaId)!;

  const imgFile = new File([new Uint8Array([1, 2, 3])], "diagram.png", {
    type: "image/png",
  });
  const docxFile = new File([new Uint8Array([4, 5, 6])], "report.docx", {
    type: "application/vnd.openxmlformats-officedocument.wordprocessingml.document",
  });
  vi.stubGlobal(
    "Image",
    class MockImage {
      width = 32;
      height = 24;
      onload: (() => void) | null = null;
      onerror: (() => void) | null = null;
      set src(_value: string) {
        queueMicrotask(() => this.onload?.());
      }
    },
  );
  let seq = 0;
  const origSet = store.blobSync.set.bind(store.blobSync);
  store.blobSync.set = (async () => `blob-${++seq}`) as typeof origSet;

  const ok = await insertFilesAfterPageBlock(fnPara, [imgFile, docxFile]);
  expect(ok).toBe(true);

  const fnModel = store.getModelById(fnId)!;
  const noteModel = store.getModelById(noteId)!;
  expect(fnModel.children.map((c) => c.flavour)).toEqual([
    "myoxus:paragraph",
    "myoxus:image",
  ]);
  expect(noteModel.children.map((c) => c.flavour)).toEqual([
    "myoxus:footnote-definition",
    "myoxus:attachment",
  ]);
});

test("isPairedSpreadsheetPreviewPaste distinguishes Excel/Calc preview bitmaps from real image and Office pastes", async () => {
  const { isPairedSpreadsheetPreviewPaste } =
    await import("./doc-editor/page-block-actions");
  const makeClipboard = (
    files: File[],
    html: string,
    plain: string,
  ): DataTransfer =>
    ({
      files,
      getData: (type: string) =>
        type === "text/html" ? html : type === "text/plain" ? plain : "",
    }) as unknown as DataTransfer;

  const png = new File([new Uint8Array([1])], "image.png", {
    type: "image/png",
  });
  const docx = new File([new Uint8Array([2])], "spec.docx", {
    type: "application/vnd.openxmlformats-officedocument.wordprocessingml.document",
  });

  // Single-cell Excel/Calc copy carries <table> HTML + preview image.png -> let table paste handle it.
  expect(
    isPairedSpreadsheetPreviewPaste(
      makeClipboard([png], "<table><tr><td>42</td></tr></table>", "42"),
    ),
  ).toBe(true);
  // Multi-cell TSV copy + preview image.png -> let table paste handle it.
  expect(
    isPairedSpreadsheetPreviewPaste(makeClipboard([png], "", "A\tB\n1\t2")),
  ).toBe(true);
  // Standalone screenshot / image paste -> still inserts image block.
  expect(isPairedSpreadsheetPreviewPaste(makeClipboard([png], "", ""))).toBe(
    false,
  );
  // Office file or mixed [image, office] batch -> still inserts Office/attachments.
  expect(
    isPairedSpreadsheetPreviewPaste(
      makeClipboard([png, docx], "<table><tr><td>x</td></tr></table>", "x\ty"),
    ),
  ).toBe(false);
});

test("patchOfficeAttachmentPreview registers Edgeless Office embed config and surface sizing", async () => {
  const { patchOfficeAttachmentPreview } =
    await import("../view-extensions/editor-view/office-attachment");
  const { AttachmentEmbedConfigIdentifier } =
    await import("@virgultum/editor/blocks/attachment");
  const { EMBED_CARD_HEIGHT, EMBED_CARD_WIDTH } =
    await import("@virgultum/editor/shared/consts");

  let registered: Record<string, unknown> | undefined;
  const expectedId = AttachmentEmbedConfigIdentifier("office");
  const ext = patchOfficeAttachmentPreview(vi.fn(() => () => {}));
  ext.setup({
    addImpl: (
      id: { identifierName?: string; variant?: string },
      factory: () => Record<string, unknown>,
    ) => {
      if (
        id?.identifierName === expectedId.identifierName &&
        id?.variant === expectedId.variant
      ) {
        registered = factory();
      }
    },
  } as never);

  expect(registered).toBeDefined();
  const check = registered!.check as (model: unknown, max: number) => boolean;
  const action = registered!.action as (model: unknown) => void;

  const updateBlock = vi.fn();
  const captureSync = vi.fn();
  const surfaceModel = {
    parent: { flavour: "myoxus:surface" },
    props: {
      name: "report.odt",
      type: "application/vnd.oasis.opendocument.text",
      size: 1024,
      xywh: "[10,20,300,92]",
    },
    store: { captureSync, updateBlock },
  };
  expect(check(surfaceModel, 10_000)).toBe(true);
  expect(check(surfaceModel, 512)).toBe(false);
  expect(
    check(
      {
        ...surfaceModel,
        props: {
          ...surfaceModel.props,
          name: "archive.zip",
          type: "application/zip",
        },
      },
      10_000,
    ),
  ).toBe(false);

  action(surfaceModel);
  expect(captureSync).toHaveBeenCalledTimes(2);
  expect(updateBlock).toHaveBeenCalledWith(surfaceModel, {
    embed: true,
    style: "pdf",
    xywh: `[10,20,${EMBED_CARD_WIDTH.pdf},${EMBED_CARD_HEIGHT.pdf}]`,
  });

  updateBlock.mockClear();
  const noteModel = {
    ...surfaceModel,
    parent: { flavour: "myoxus:note" },
  };
  action(noteModel);
  expect(updateBlock).toHaveBeenCalledWith(noteModel, {
    embed: true,
    style: "pdf",
    xywh: `[10,20,${EMBED_CARD_WIDTH.pdf},${EMBED_CARD_HEIGHT.pdf}]`,
  });
});

test("pasteAfterPageBlock ignores paired Excel/Calc preview PNG and falls through cleanly", async () => {
  const { pasteAfterPageBlock } =
    await import("./doc-editor/page-block-actions");

  const addBlock = vi.fn();
  const blobSet = vi.fn();
  const parent = {
    id: "note-1",
    flavour: "myoxus:note",
    children: [] as unknown[],
  };
  const model = {
    id: "p-1",
    flavour: "myoxus:paragraph",
    parent,
    store: {
      readonly: false,
      getModelById: (id: string) => (id === "p-1" ? model : null),
      getParent: () => parent,
      blobSync: { set: blobSet },
      schema: {
        flavourSchemaMap: new Map(),
        safeValidate: () => true,
      },
      captureSync: vi.fn(),
      transact: (fn: () => void) => fn(),
      addBlock,
    },
  };
  parent.children.push(model);

  const png = new File([new Uint8Array([1, 2, 3])], "image.png", {
    type: "image/png",
  });
  const clipboard = {
    files: [png],
    getData: (type: string) =>
      type === "text/html"
        ? "<table><tr><td>A</td><td>B</td></tr></table>"
        : type === "text/plain"
          ? "A\tB"
          : "",
  } as unknown as DataTransfer;

  await pasteAfterPageBlock(model as never, clipboard);
  expect(blobSet).not.toHaveBeenCalled();
  expect(
    addBlock.mock.calls.some(([flavour]) => flavour === "myoxus:image"),
  ).toBe(false);
});

test("AttachmentPage aborts waitForSyncReady when unmounted before sync resolves", async () => {
  const prevActEnv = (globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean })
    .IS_REACT_ACT_ENVIRONMENT;
  (
    globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }
  ).IS_REACT_ACT_ENVIRONMENT = true;
  cleanups.push(() => {
    (
      globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }
    ).IS_REACT_ACT_ENVIRONMENT = prevActEnv;
  });
  const React = await import("react");
  const { createRoot } = await import("react-dom/client");
  const { act } = await import("react");
  const { FrameworkRoot } = await import("@myoxus/infra");
  const { MyoxusUIProvider } = await import("@myoxus/ui-facade/provider");
  const { AttachmentPage } =
    await import("../../desktop/pages/workspace/attachment/index");

  let capturedSignal: AbortSignal | undefined;
  const release = vi.fn();
  const disposePriority = vi.fn();
  const pending = new Promise<void>(() => {});
  const loadedDoc = {
    virgultumDoc: { ready: true, load: vi.fn(), getModelById: vi.fn() },
    addPriorityLoad: vi.fn(() => disposePriority),
    waitForSyncReady: vi.fn((signal?: AbortSignal) => {
      capturedSignal = signal;
      return pending;
    }),
  };

  const docRecord = {
    id: "page-1",
    trash$: new LiveData(false),
  } as unknown as DocRecord;
  const framework = new Framework();
  framework
    .service(GuardService, {
      can$: () => new LiveData(true),
      revalidateCan: vi.fn(),
    } as unknown as GuardService)
    .service(DocsService, {
      list: {
        isReady$: new LiveData(true),
        doc$: () => new LiveData(docRecord),
      },
      open: vi.fn(() => ({ doc: loadedDoc, release })),
    } as unknown as DocsService);
  const provider = framework.provider();

  const container = document.createElement("div");
  document.body.append(container);
  const root = createRoot(container);
  await act(async () => {
    root.render(
      React.createElement(
        MyoxusUIProvider,
        { env: "test" },
        React.createElement(
          FrameworkRoot,
          { framework: provider },
          React.createElement(AttachmentPage, {
            pageId: "page-1",
            attachmentId: "att-1",
          }),
        ),
      ),
    );
  });
  expect(capturedSignal).toBeDefined();
  expect(capturedSignal?.aborted).toBe(false);

  await act(async () => {
    root.unmount();
  });
  container.remove();
  expect(capturedSignal?.aborted).toBe(true);
  expect(release).toHaveBeenCalledTimes(1);
  expect(disposePriority).toHaveBeenCalledTimes(1);
});

test("insertOfficeBlocksIntoPage deduplicates colliding footnote labels and hoists out of footnote definitions", () => {
  const extensions = new StoreExtensionManager(
    getInternalStoreExtensions(),
  ).get("store");
  const collection = new TestWorkspace();
  collection.storeExtensions = extensions;
  collection.meta.initialize();
  cleanups.push(() => {
    collection.forceStop();
    collection.dispose();
  });
  const doc = collection.createDoc("footnote-dedup-page");
  doc.load();
  const store = doc.getStore();
  const pageId = store.addBlock("myoxus:page", {});
  const noteId = store.addBlock("myoxus:note", {}, pageId);
  const existingParaId = store.addBlock("myoxus:paragraph", {}, noteId);
  const existingFnId = store.addBlock(
    "myoxus:footnote-definition",
    { label: "1", placement: "footnote" },
    noteId,
  );
  const existingFnBodyId = store.addBlock("myoxus:paragraph", {}, existingFnId);
  store.resetHistory();

  const payload: OfficeBlocksPayload = {
    title: "Footnote Dedup",
    warnings: [],
    bestEffort: true,
    contentRootIds: ["src-para"],
    footnoteDefinitionIds: ["src-fn-def"],
    blocks: [
      {
        id: "src-para",
        flavour: "myoxus:paragraph",
        props: {
          type: "text",
          text: {
            "$virgultum:internal:text$": true,
            delta: [
              { insert: "Body" },
              {
                insert: " ",
                attributes: {
                  footnote: { label: "1", definitionId: "src-fn-def" },
                },
              },
            ],
          },
        },
        children: [],
      },
      {
        id: "src-fn-def",
        flavour: "myoxus:footnote-definition",
        props: { label: "1", placement: "footnote" },
        children: ["src-fn-body"],
      },
      {
        id: "src-fn-body",
        flavour: "myoxus:paragraph",
        props: {
          type: "text",
          text: {
            "$virgultum:internal:text$": true,
            delta: [{ insert: "Second footnote body" }],
          },
        },
        children: [],
      },
    ],
  };

  // Target is inside `existingFnId` (`existingFnBodyId`): incoming blocks have
  // footnotes, so content must hoist to `noteId` right before `existingFnId`
  // and deduplicate colliding label "1" -> "2" on both definition & inline delta.
  const res = insertOfficeBlocksIntoPage(store, existingFnBodyId, 0, payload);
  expect(res.insertedContentIds).toHaveLength(1);
  expect(res.insertedFootnoteIds).toHaveLength(1);

  const noteModel = store.getModelById(noteId)!;
  const noteChildIds = noteModel.children.map((c) => c.id);
  expect(noteChildIds).toEqual([
    existingParaId,
    res.insertedContentIds[0],
    existingFnId,
    res.insertedFootnoteIds[0],
  ]);

  const insertedFnDef = store.getModelById(
    res.insertedFootnoteIds[0]!,
  ) as unknown as { props: { label: string } } | undefined;
  expect(insertedFnDef?.props.label).toBe("2");

  const insertedPara = store.getModelById(
    res.insertedContentIds[0]!,
  ) as unknown as
    | {
        props: {
          text: {
            toDelta: () => Array<{
              attributes?: {
                footnote?: { label: string; definitionId: string };
              };
            }>;
          };
        };
      }
    | undefined;
  const delta = insertedPara!.props.text.toDelta();
  expect(delta[1]?.attributes?.footnote?.label).toBe("2");
  expect(delta[1]?.attributes?.footnote?.definitionId).toBe(
    res.insertedFootnoteIds[0],
  );
});

test("turnIntoImageBlock aborts if attachment is deleted or replaced during async size lookup", async () => {
  const { turnIntoImageBlock } = await import("@virgultum/embeds/blocks");
  let resolveBlob!: (blob: Blob | null) => void;
  const blobPromise = new Promise<Blob | null>((resolve) => {
    resolveBlob = resolve;
  });
  let currentModel: unknown = null;
  const addBlock = vi.fn();
  const deleteBlock = vi.fn();
  const model = {
    id: "att-1",
    flavour: "myoxus:attachment",
    xywh: "[0,0,100,100]",
    deserializedXYWH: [0, 0, 100, 100],
    props: {
      sourceId: "blob-1",
      sourceId$: { peek: () => "blob-1" },
      type: "image/png",
      type$: { peek: () => "image/png" },
      name: "photo.png",
      caption: "",
      size: 123,
    },
    store: {
      readonly: false,
      schema: {
        flavourSchemaMap: new Map([["myoxus:image", {}]]),
      },
      blobSync: {
        get: vi.fn(() => blobPromise),
      },
      getModelById: () => currentModel,
      getParent: () => null,
      addBlock,
      deleteBlock,
    },
  };
  currentModel = model;

  const pending = turnIntoImageBlock(model as never);
  // Delete the attachment before blob lookup resolves.
  currentModel = null;
  resolveBlob(new Blob([new Uint8Array([1, 2, 3])], { type: "image/png" }));
  await pending;

  expect(addBlock).not.toHaveBeenCalled();
  expect(deleteBlock).not.toHaveBeenCalled();
});

test("insertOfficeBlocksIntoPage deduplicates case-insensitively across table cells and citation cards, and slash resolveInsertParent hoists out of footnote definitions", async () => {
  const { resolveInsertParent } =
    await import("./doc-editor/page-slash-registry");
  const extensions = new StoreExtensionManager(
    getInternalStoreExtensions(),
  ).get("store");
  const collection = new TestWorkspace();
  collection.storeExtensions = extensions;
  collection.meta.initialize();
  cleanups.push(() => {
    collection.forceStop();
    collection.dispose();
  });
  const doc = collection.createDoc("cycle11-footnote-page");
  doc.load();
  const store = doc.getStore();
  const pageId = store.addBlock("myoxus:page", {});
  const noteId = store.addBlock("myoxus:note", {}, pageId);
  const existingFnId = store.addBlock(
    "myoxus:footnote-definition",
    { label: "WORD-NOTE-1", placement: "footnote" },
    noteId,
  );
  const existingFnListId = store.addBlock(
    "myoxus:list",
    { type: "bulleted" },
    existingFnId,
  );
  const existingFnNestedParaId = store.addBlock(
    "myoxus:paragraph",
    {},
    existingFnListId,
  );
  store.resetHistory();

  // C11-1: Case-insensitive collision ("word-note-1" vs existing "WORD-NOTE-1") must deduplicate.
  const res = insertOfficeBlocksIntoPage(store, noteId, 0, {
    title: "Case Collision",
    warnings: [],
    bestEffort: true,
    contentRootIds: ["p-in"],
    footnoteDefinitionIds: ["fn-in"],
    blocks: [
      {
        id: "p-in",
        flavour: "myoxus:paragraph",
        props: {
          type: "text",
          text: {
            "$virgultum:internal:text$": true,
            delta: [
              { insert: "See" },
              {
                insert: " ",
                attributes: {
                  footnote: { label: "word-note-1", definitionId: "fn-in" },
                },
              },
            ],
          },
        },
        children: [],
      },
      {
        id: "fn-in",
        flavour: "myoxus:footnote-definition",
        props: { label: "word-note-1", placement: "footnote" },
        children: [],
      },
    ],
  });
  const newFn = store.getModelById(res.insertedFootnoteIds[0]!) as unknown as {
    props: { label: string };
  };
  expect(newFn.props.label).toBe("word-note-1-2");
  const newPara = store.getModelById(res.insertedContentIds[0]!) as unknown as {
    props: {
      text: {
        toDelta: () => Array<{
          attributes?: { footnote?: { label: string; definitionId: string } };
        }>;
      };
    };
  };
  expect(newPara.props.text.toDelta()[1]?.attributes?.footnote?.label).toBe(
    "word-note-1-2",
  );

  // C11-2: `resolveInsertParent` on a nested block inside `myoxus:footnote-definition`
  // must hoist disallowed flavours (`myoxus:embed-linked-doc`, `myoxus:attachment`)
  // out to `myoxus:note` rather than returning the nested list/footnote parent.
  const nestedModel = store.getModelById(existingFnNestedParaId)!;
  const linkedDocTarget = resolveInsertParent(
    store,
    nestedModel,
    "myoxus:embed-linked-doc",
  );
  expect(linkedDocTarget?.parent.id).toBe(noteId);
  const attachmentTarget = resolveInsertParent(
    store,
    nestedModel,
    "myoxus:attachment",
  );
  expect(attachmentTarget?.parent.id).toBe(noteId);
  // Allowed flavour inside footnote-definition (paragraph) remains local.
  const paraTarget = resolveInsertParent(
    store,
    nestedModel,
    "myoxus:paragraph",
  );
  expect(paraTarget?.parent.id).toBe(existingFnListId);

  // Nested disallowed child (`myoxus:bookmark`) inside a newly created list
  // inserted into an existing footnote list must hoist out to `noteId` even
  // inside `store.transact` where newly created models are not yet indexed.
  const hoistRes = insertOfficeBlocksIntoPage(store, existingFnListId, 0, {
    title: "Nested Disallowed Child",
    warnings: [],
    bestEffort: true,
    contentRootIds: ["in-list"],
    footnoteDefinitionIds: [],
    blocks: [
      {
        id: "in-list",
        flavour: "myoxus:list",
        props: { type: "bulleted" },
        children: ["in-bookmark"],
      },
      {
        id: "in-bookmark",
        flavour: "myoxus:bookmark",
        props: { url: "https://example.com" },
        children: [],
      },
    ],
  });
  expect(hoistRes.insertedContentIds).toHaveLength(1);
  const noteChildren = store.getModelById(noteId)!.children;
  expect(noteChildren.some((c) => c.flavour === "myoxus:bookmark")).toBe(true);
  const insertedList = store.getModelById(hoistRes.insertedContentIds[0]!)!;
  expect(
    insertedList.children.some((c) => c.flavour === "myoxus:bookmark"),
  ).toBe(false);
});
