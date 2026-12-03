// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later
/** @vitest-environment happy-dom */

import { ServerService } from "@myoxus/core/modules/server";
import { Framework, FrameworkRoot } from "@myoxus/infra";
import { MyoxusUIProvider } from "@myoxus/ui-facade/provider";
import {
  EmbedGithubBlockSchemaExtension,
  NoteBlockSchemaExtension,
  NoteDisplayMode,
  RootBlockSchemaExtension,
} from "@virgultum/core/models";
import type { EmbedGithubModel } from "@virgultum/core/models";
import { Text } from "@virgultum/core/store";
import { TestWorkspace } from "@virgultum/core/store/test";
import {
  cleanup,
  fireEvent,
  render,
  screen,
  waitFor,
} from "@testing-library/react";
import { afterEach, describe, expect, test, vi } from "vitest";

import { ForgeCard } from "./page-provider-player";

vi.mock("@myoxus/i18n", () => ({
  useI18n: () =>
    new Proxy(
      {},
      {
        get: (_target, key) => () => String(key),
      },
    ),
}));

let disposeProvider: (() => void) | undefined;

afterEach(() => {
  cleanup();
  disposeProvider?.();
  disposeProvider = undefined;
  vi.restoreAllMocks();
});

function createForgeBlock(): EmbedGithubModel {
  const workspace = new TestWorkspace({ id: "forge-card-toolbar-spec" });
  workspace.meta.initialize();
  const doc = workspace.createDoc("forge-card-test");
  doc.load();
  const store = doc.getStore({
    extensions: [
      RootBlockSchemaExtension,
      NoteBlockSchemaExtension,
      EmbedGithubBlockSchemaExtension,
    ],
  });
  const rootId = store.addBlock("myoxus:page", { title: new Text("") });
  const noteId = store.addBlock(
    "myoxus:note",
    { displayMode: NoteDisplayMode.DocOnly },
    rootId,
  );
  const blockId = store.addBlock(
    "myoxus:embed-github",
    {
      url: "https://github.com/myoxus/myoxus/issues/42",
      title: "Stable embed selection toolbar",
      description: "Verify clicking a ForgeCard never triggers React #185",
      owner: "myoxus",
      repoName: "myoxus",
      status: "open",
    },
    noteId,
  );
  return store.getModelById(blockId) as EmbedGithubModel;
}

describe("ForgeCard selection toolbar stability (UX-B01)", () => {
  test("selecting a ForgeCard opens EditorSelectionToolbar without a React #185 snapshot loop", async () => {
    vi.spyOn(globalThis, "fetch").mockResolvedValue(
      new Response(JSON.stringify({}), { status: 200 }),
    );
    const consoleError = vi
      .spyOn(console, "error")
      .mockImplementation(() => {});
    const model = createForgeBlock();
    const framework = new Framework();
    framework.service(ServerService, {
      server: { baseUrl: "http://localhost:3001" },
    } as unknown as ServerService);
    const provider = framework.provider();
    disposeProvider = () => provider.dispose();

    render(
      <MyoxusUIProvider>
        <FrameworkRoot framework={provider}>
          <ForgeCard model={model} readonly={false} />
        </FrameworkRoot>
      </MyoxusUIProvider>,
    );

    const card = screen.getByTestId("editor-github-card");
    fireEvent.click(card);

    await waitFor(() => {
      expect(screen.getByTestId("open-url")).toBeDefined();
    });
    expect(screen.getByTestId("copy-link")).toBeDefined();
    expect(screen.getByTestId("edit")).toBeDefined();
    expect(consoleError).not.toHaveBeenCalled();
  });
});
