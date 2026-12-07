// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later
// @vitest-environment happy-dom

import { Framework, LiveData } from "@myoxus/infra";
import { MyoxusUIProvider } from "@myoxus/ui-facade/provider";
import { cleanup, fireEvent, render, screen } from "@testing-library/react";
import { afterEach, describe, expect, test, vi } from "vitest";

vi.mock("@myoxus/i18n", async (importOriginal) => {
  const actual = await importOriginal<Record<string, unknown>>();
  return {
    ...actual,
    i18nTime: () => "timestamp",
    useI18n: () =>
      new Proxy(
        {
          t: (value: unknown) =>
            typeof value === "object" && value !== null && "i18nKey" in value
              ? String((value as { i18nKey: string }).i18nKey)
              : String(value),
        },
        {
          get: (target, prop) =>
            prop in target
              ? (target as Record<PropertyKey, unknown>)[prop]
              : () => String(prop),
        },
      ),
  };
});

import { registerMyoxusCommand } from "../../../commands";
import { DocsService } from "../../doc";
import { DocDisplayMetaService } from "../../doc-display-meta";
import { DocumentCustomPropertiesService } from "../../document-custom-properties";
import { DocsSearchService } from "../../docs-search";
import { GlobalContextService } from "../../global-context";
import { TagService } from "../../tag";
import { WorkspaceService } from "../../workspace";
import type { QuickSearchItem } from "../contracts";
import { matchQuickSearchText } from "../highlight";
import { CMDK } from "../palette-views";
import {
  CommandsQuickSearchSession,
  DocsQuickSearchSession,
  parseQuickSearchPrefix,
  TagsQuickSearchSession,
} from "../sources";

describe("Fuzzy Quick Switcher, prefix modes and modifier open targets", () => {
  const cleanups: Array<() => void> = [];

  afterEach(() => {
    cleanup();
    while (cleanups.length > 0) cleanups.pop()?.();
  });

  test("fuzzy matches subsequence queries and ranks exact/prefix matches highest", () => {
    const fuzzy = matchQuickSearchText("Myoxus Architecture Notes", "man");
    expect(fuzzy.matched).toBe(true);
    expect(fuzzy.markedText).toContain("<b>M</b>");

    const exact = matchQuickSearchText("Architecture", "Architecture");
    expect(exact.matched).toBe(true);
    expect(exact.score).toBeGreaterThan(fuzzy.score);
  });

  test("parses > commands and # tags prefixes accurately", () => {
    expect(parseQuickSearchPrefix(">reading")).toEqual({
      mode: "commands",
      term: "reading",
    });
    expect(parseQuickSearchPrefix("#proj")).toEqual({
      mode: "tags",
      term: "proj",
    });
    expect(parseQuickSearchPrefix("hello")).toEqual({
      mode: "all",
      term: "hello",
    });
  });

  test("> prefix lists all commands and suppresses tags; # prefix lists all tags and suppresses commands", () => {
    cleanups.push(
      registerMyoxusCommand({
        id: "test:reading-mode",
        label: "Toggle Reading Mode",
        icon: null,
        run: vi.fn(),
      }),
    );

    const framework = new Framework();
    framework.service(
      GlobalContextService,
      () =>
        ({
          globalContext: { docMode: { $: new LiveData("page") } },
        }) as any,
    );
    framework.service(
      TagService,
      () =>
        ({
          tagList: {
            tagMetas$: new LiveData([
              {
                id: "t1",
                name: "project/alpha",
                color: "tag.blue",
                archived: false,
              },
              {
                id: "t2",
                name: "archived-tag",
                color: "tag.grey",
                archived: true,
              },
            ]),
          },
        }) as any,
    );
    framework.entity(CommandsQuickSearchSession, [GlobalContextService]);
    framework.entity(TagsQuickSearchSession, [TagService]);

    const provider = framework.provider();
    const cmdSession = provider.get(CommandsQuickSearchSession);
    const tagSession = provider.get(TagsQuickSearchSession);

    cmdSession.query(">");
    tagSession.query(">");
    expect(
      cmdSession.items$.value.some((i) => i.id === "command:test:reading-mode"),
    ).toBe(true);
    expect(tagSession.items$.value).toHaveLength(0);

    cmdSession.query(">trm");
    expect(
      cmdSession.items$.value.some((i) => i.id === "command:test:reading-mode"),
    ).toBe(true);

    cmdSession.query("#");
    tagSession.query("#");
    expect(cmdSession.items$.value).toHaveLength(0);
    expect(tagSession.items$.value.map((i) => i.id)).toEqual(["tag:t1"]);
  });

  test("submits split on Cmd/Ctrl+Enter and peek on Shift+Enter", () => {
    const onSubmit = vi.fn();
    const items: QuickSearchItem[] = [
      { id: "doc:1", source: "docs", label: "Alpha Note" },
    ];
    render(
      <MyoxusUIProvider>
        <CMDK
          query="alpha"
          groups={[{ group: { id: "docs", label: "Docs" }, items }]}
          onSubmit={onSubmit}
        />
      </MyoxusUIProvider>,
    );

    const root = screen.getByTestId("cmdk-quick-search");
    fireEvent.keyDown(root, { key: "Enter", metaKey: true });
    expect(onSubmit).toHaveBeenLastCalledWith(
      expect.objectContaining({ id: "doc:1" }),
      "split",
    );

    fireEvent.keyDown(root, { key: "Enter", shiftKey: true });
    expect(onSubmit).toHaveBeenLastCalledWith(
      expect.objectContaining({ id: "doc:1" }),
      "peek",
    );

    fireEvent.keyDown(root, { key: "Enter" });
    expect(onSubmit).toHaveBeenLastCalledWith(
      expect.objectContaining({ id: "doc:1" }),
    );
  });

  test("DocsQuickSearchSession matches documents by custom alias and surfaces matched alias", () => {
    const framework = new Framework();
    const docRecord = { id: "doc-arch", trash$: new LiveData(false) };
    framework.service(
      WorkspaceService,
      () => ({ workspace: { id: "ws-1", flavour: "myoxus-cloud" } }) as any,
    );
    framework.service(
      DocsSearchService,
      () => ({ search$: vi.fn(() => new LiveData([]).asObservable()) }) as any,
    );
    framework.service(
      DocsService,
      () =>
        ({
          list: {
            docs$: new LiveData([docRecord]),
            doc$: () => new LiveData(docRecord),
          },
        }) as any,
    );
    framework.service(
      DocDisplayMetaService,
      () =>
        ({
          getDocDisplayMeta: () => ({
            title: "System Architecture",
            updatedDate: 1_700_000_000_000,
          }),
        }) as any,
    );
    const ensureWorkspaceAliasesLoaded = vi.fn(() => Promise.resolve());
    framework.service(
      DocumentCustomPropertiesService,
      () =>
        ({
          workspaceAliases$: new LiveData(
            new Map<string, readonly string[]>([
              ["doc-arch", ["ADR Hub", "PKM Core"]],
            ]),
          ),
          ensureWorkspaceAliasesLoaded,
        }) as any,
    );
    framework.entity(DocsQuickSearchSession, [
      WorkspaceService,
      DocsSearchService,
      DocsService,
      DocDisplayMetaService,
    ]);

    const session = framework.provider().get(DocsQuickSearchSession);
    session.query("PKM Core");

    expect(ensureWorkspaceAliasesLoaded).toHaveBeenCalled();
    expect(session.items$.value).toHaveLength(1);
    expect(session.items$.value[0]?.payload.docId).toBe("doc-arch");
    const label = session.items$.value[0]?.label as {
      title: string;
      subTitle?: string;
    };
    expect(label.title).toBe("System Architecture");
    expect(label.subTitle).toContain("PKM");
    session.dispose();
  });

  test("DocsQuickSearchSession excludes templates and building blocks and waits for template metadata", () => {
    const framework = new Framework();
    const ordinaryDoc = {
      id: "doc-note",
      trash$: new LiveData(false),
      isTemplate$: new LiveData(false),
    };
    const templateDoc = {
      id: "doc-template",
      trash$: new LiveData(false),
      isTemplate$: new LiveData(true),
    };
    const buildingBlockDoc = {
      id: "doc-block",
      trash$: new LiveData(false),
      isTemplate$: new LiveData(false),
    };
    const docsById = new Map([
      [ordinaryDoc.id, ordinaryDoc],
      [templateDoc.id, templateDoc],
      [buildingBlockDoc.id, buildingBlockDoc],
    ]);
    const templateStates$ = new LiveData<
      ReadonlyMap<string, string | undefined> | undefined
    >(undefined);
    framework.service(
      WorkspaceService,
      () => ({ workspace: { id: "ws-1", flavour: "myoxus-cloud" } }) as any,
    );
    framework.service(
      DocsSearchService,
      () =>
        ({
          search$: vi.fn(() =>
            new LiveData([
              { docId: "doc-note", title: "Projekt Plan", score: 2 },
              { docId: "doc-template", title: "Projekt Vorlage", score: 5 },
              { docId: "doc-block", title: "Projekt Baustein", score: 4 },
            ]).asObservable(),
          ),
        }) as any,
    );
    framework.service(
      DocsService,
      () =>
        ({
          list: {
            docs$: new LiveData([ordinaryDoc, templateDoc, buildingBlockDoc]),
            doc$: (id: string) => new LiveData(docsById.get(id)),
          },
          propertyValues$: (key: string) =>
            key === "isTemplate"
              ? templateStates$.asObservable().pipe()
              : new LiveData(new Map()).asObservable(),
        }) as any,
    );
    framework.service(
      DocDisplayMetaService,
      () =>
        ({
          getDocDisplayMeta: (doc: { id: string }) => ({
            title:
              doc.id === "doc-note"
                ? "Projekt Plan"
                : doc.id === "doc-template"
                  ? "Projekt Vorlage"
                  : "Projekt Baustein",
            updatedDate: 1_700_000_000_000,
          }),
        }) as any,
    );
    framework.entity(DocsQuickSearchSession, [
      WorkspaceService,
      DocsSearchService,
      DocsService,
      DocDisplayMetaService,
    ]);

    const session = framework.provider().get(DocsQuickSearchSession);
    session.query("Projekt");
    // Before cloud template metadata confirms, instant local matching must not
    // flash template or building-block documents.
    expect(session.items$.value).toEqual([]);

    templateStates$.next(
      new Map<string, string | undefined>([
        ["doc-note", undefined],
        ["doc-template", "true"],
        ["doc-block", "true"],
      ]),
    );
    expect(session.items$.value.map((item) => item.payload.docId)).toEqual([
      "doc-note",
    ]);
    session.dispose();
  });
});
