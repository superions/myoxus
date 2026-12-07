// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later
// @vitest-environment happy-dom

import { DocumentCustomPropertyValueType } from "@myoxus/graphql";
import { LiveData } from "@myoxus/infra";
import { MyoxusUIProvider } from "@myoxus/ui-facade/provider";
import { cleanup, fireEvent, render, waitFor } from "@testing-library/react";
import { afterEach, describe, expect, test, vi } from "vitest";

import { WorkspaceService } from "../workspace/services/workspace";
import { DocumentPropertiesPanel } from "./document-properties-panel";
import {
  type DocumentCustomPropertiesRecord,
  DocumentCustomPropertiesService,
} from "./service";

const fixture = vi.hoisted(() => ({
  record$: null as LiveData<DocumentCustomPropertiesRecord | null> | null,
  loadDoc: vi.fn(),
  saveDoc: vi.fn(),
  flavour: "myoxus-cloud" as string,
}));

function getRecordLiveData() {
  if (!fixture.record$) {
    fixture.record$ = new LiveData<DocumentCustomPropertiesRecord | null>(null);
  }
  return fixture.record$;
}

vi.mock("@myoxus/infra", async (original) => ({
  ...(await original<typeof import("@myoxus/infra")>()),
  useServiceOptional: (service: unknown) => {
    if (service === WorkspaceService) {
      return { workspace: { id: "ws-1", flavour: fixture.flavour } };
    }
    if (service === DocumentCustomPropertiesService) {
      return {
        watchDoc$: () => getRecordLiveData(),
        watchLifecycleState$: () => new LiveData("available"),
        loadDoc: fixture.loadDoc,
        saveDoc: fixture.saveDoc,
      };
    }
    return undefined;
  },
}));

vi.mock("@myoxus/i18n", () => ({
  useI18n: () =>
    new Proxy(
      {},
      {
        get: (_target, key) => (opts?: Record<string, unknown>) =>
          opts ? `${String(key)}:${JSON.stringify(opts)}` : String(key),
      },
    ),
}));

afterEach(() => {
  cleanup();
  getRecordLiveData().next(null);
  fixture.loadDoc.mockReset();
  fixture.saveDoc.mockReset();
  fixture.flavour = "myoxus-cloud";
});

describe("DocumentPropertiesPanel (Information sidecard)", () => {
  test("renders aliases editor without any custom-property creation form on regular docs", async () => {
    fixture.loadDoc.mockResolvedValue({
      docId: "doc-1",
      externalId: "doc-1",
      aliases: [],
      properties: [],
      updatedAt: "2026-12-06T00:00:00Z",
    });
    fixture.saveDoc.mockImplementation(async (_docId, aliases, properties) => {
      const next: DocumentCustomPropertiesRecord = {
        docId: "doc-1",
        externalId: "doc-1",
        aliases: [...aliases],
        properties: [...properties],
        updatedAt: "2026-12-06T00:00:01Z",
      };
      getRecordLiveData().next(next);
      return next;
    });

    const rendered = render(
      <MyoxusUIProvider env="test">
        <DocumentPropertiesPanel docId="doc-1" />
      </MyoxusUIProvider>,
    );

    expect(fixture.loadDoc).toHaveBeenCalledWith("doc-1");
    expect(
      rendered.queryByTestId("document-imported-properties-section"),
    ).toBeNull();
    expect(rendered.queryByTestId("document-properties-add-row")).toBeNull();

    const aliasInput = rendered.getByTestId("document-properties-alias-input");
    fireEvent.change(aliasInput, { target: { value: "PKM Guide" } });
    fireEvent.click(rendered.getByTestId("document-properties-alias-add"));

    await waitFor(() => {
      expect(fixture.saveDoc).toHaveBeenCalledWith("doc-1", ["PKM Guide"], []);
    });
    expect(
      rendered.getByTestId("document-property-alias-PKM Guide"),
    ).toBeDefined();
  });

  test("shows collapsible imported properties only when present and supports editing and deleting them", async () => {
    const initial: DocumentCustomPropertiesRecord = {
      docId: "doc-imported",
      externalId: "doc-imported",
      aliases: ["K8s"],
      properties: [
        {
          key: "source_vault",
          valueType: DocumentCustomPropertyValueType.Text,
          textValue: "ObsidianOps",
        },
        {
          key: "verified",
          valueType: DocumentCustomPropertyValueType.Checkbox,
          boolValue: false,
        },
      ],
      updatedAt: "2026-12-06T00:00:00Z",
    };
    getRecordLiveData().next(initial);
    fixture.loadDoc.mockResolvedValue(initial);
    fixture.saveDoc.mockImplementation(async (_docId, aliases, properties) => {
      const next: DocumentCustomPropertiesRecord = {
        docId: "doc-imported",
        externalId: "doc-imported",
        aliases: [...aliases],
        properties: [...properties],
        updatedAt: "2026-12-06T00:00:01Z",
      };
      getRecordLiveData().next(next);
      return next;
    });

    const rendered = render(
      <MyoxusUIProvider env="test">
        <DocumentPropertiesPanel docId="doc-imported" />
      </MyoxusUIProvider>,
    );

    expect(
      rendered.getByTestId("document-imported-properties-section"),
    ).toBeDefined();
    expect(rendered.queryByTestId("document-properties-add-row")).toBeNull();

    fireEvent.click(rendered.getByTestId("document-properties-toggle"));
    expect(
      rendered.getByTestId("document-property-row-source_vault"),
    ).toBeDefined();

    const textInput = rendered.getByTestId(
      "document-property-value-source_vault",
    );
    fireEvent.change(textInput, { target: { value: "Homelab" } });
    fireEvent.blur(textInput);

    await waitFor(() => {
      expect(fixture.saveDoc).toHaveBeenCalledWith(
        "doc-imported",
        ["K8s"],
        [
          {
            key: "source_vault",
            valueType: DocumentCustomPropertyValueType.Text,
            textValue: "Homelab",
          },
          {
            key: "verified",
            valueType: DocumentCustomPropertyValueType.Checkbox,
            boolValue: false,
          },
        ],
      );
    });

    fireEvent.click(
      rendered.getByTestId("document-property-delete-source_vault"),
    );

    await waitFor(() => {
      expect(fixture.saveDoc).toHaveBeenLastCalledWith(
        "doc-imported",
        ["K8s"],
        [
          {
            key: "verified",
            valueType: DocumentCustomPropertyValueType.Checkbox,
            boolValue: false,
          },
        ],
      );
    });
  });

  test("hides empty section in readonly mode and local workspaces", () => {
    fixture.loadDoc.mockResolvedValue(null);
    const readonlyRender = render(
      <MyoxusUIProvider env="test">
        <DocumentPropertiesPanel docId="doc-2" readonly />
      </MyoxusUIProvider>,
    );
    expect(
      readonlyRender.queryByTestId("document-properties-panel"),
    ).toBeNull();
    cleanup();

    fixture.flavour = "local";
    const localRender = render(
      <MyoxusUIProvider env="test">
        <DocumentPropertiesPanel docId="doc-2" />
      </MyoxusUIProvider>,
    );
    expect(localRender.queryByTestId("document-properties-panel")).toBeNull();
  });
});
