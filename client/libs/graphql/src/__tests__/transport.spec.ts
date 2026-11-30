// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

import {
  afterEach,
  beforeEach,
  describe,
  expect,
  it,
  type Mock,
  vi,
} from "vitest";

import type { GraphQLQuery } from "../graphql";
import {
  adminReplacePdfTemplateBundleMutation,
  adminUploadPdfTemplateMutation,
  createWorkspaceEventMutation,
  serverConfigQuery,
} from "../graphql";
import { gqlFetcherFactory } from "../transport";

const sampleOperation: GraphQLQuery = {
  id: "sample",
  query: "query { field }",
  op: "sample",
};

describe("GraphQL HTTP transport", () => {
  let mockFetch: Mock;
  let request: ReturnType<typeof gqlFetcherFactory>;

  beforeEach(() => {
    mockFetch = vi.fn(() =>
      Promise.resolve(
        new Response(JSON.stringify({ data: { field: 1 } }), {
          headers: { "content-type": "application/json" },
        }),
      ),
    );
    request = gqlFetcherFactory("https://example.com/graphql", mockFetch);
  });

  afterEach(() => {
    mockFetch.mockReset();
  });

  it.each([
    adminUploadPdfTemplateMutation,
    adminReplacePdfTemplateBundleMutation,
  ])(
    "encodes $op file variables using multipart/form-data without forcing content-type",
    async (operation) => {
      const source = new File(["#let label = [Local module]"], "module.typ", {
        type: "text/plain",
      });
      await request({
        query: operation,
        variables: {
          id: "existing-template",
          manifest: { id: "local-import" },
          filePaths: ["nested/module.typ"],
          files: [source],
          rightsConfirmed: true,
        },
      });

      const init = mockFetch.mock.lastCall?.[1] as RequestInit;
      expect(init.body).toBeInstanceOf(FormData);
      const form = init.body as FormData;
      expect(JSON.parse(form.get("map") as string)).toEqual({
        "0": ["variables.files.0"],
      });
      expect(
        JSON.parse(form.get("operations") as string).variables.filePaths,
      ).toEqual(["nested/module.typ"]);
      expect(await (form.get("0") as File).text()).toBe(await source.text());
      expect(new Headers(init.headers).has("content-type")).toBe(false);
    },
  );

  it("posts JSON payloads with operation headers", async () => {
    await request({
      query: sampleOperation,
      // @ts-expect-error synthetic operation variables
      variables: { a: 1, b: "2", nested: { flag: false } },
    });

    expect(mockFetch).toHaveBeenCalledTimes(1);
    expect(mockFetch.mock.lastCall?.[0]).toBe("https://example.com/graphql");
    expect(mockFetch.mock.lastCall?.[1]).toEqual(
      expect.objectContaining({
        method: "POST",
        body: '{"query":"query { field }","variables":{"a":1,"b":"2","nested":{"flag":false}},"operationName":"sample"}',
        headers: expect.objectContaining({
          "content-type": "application/json",
          "x-operation-name": "sample",
        }),
      }),
    );
  });

  it("strips nullish variables only when keepNilVariables is false", async () => {
    await request({
      query: sampleOperation,
      // @ts-expect-error synthetic operation variables
      variables: { a: false, b: null, c: undefined },
    });
    expect(mockFetch.mock.lastCall?.[1].body).toBe(
      '{"query":"query { field }","variables":{"a":false,"b":null},"operationName":"sample"}',
    );

    await request({
      query: sampleOperation,
      // @ts-expect-error synthetic operation variables
      variables: { a: false, b: null, c: undefined },
      keepNilVariables: false,
    });
    expect(mockFetch.mock.lastCall?.[1].body).toBe(
      '{"query":"query { field }","variables":{"a":false},"operationName":"sample"}',
    );
  });

  it("deduplicates concurrent identical generated queries and releases on settlement", async () => {
    let finish!: (response: Response) => void;
    mockFetch.mockReturnValueOnce(
      new Promise<Response>((resolve) => {
        finish = resolve;
      }),
    );

    const first = request({ query: serverConfigQuery, variables: undefined });
    const second = request({ query: serverConfigQuery, variables: undefined });
    expect(mockFetch).toHaveBeenCalledTimes(1);

    finish(
      new Response(JSON.stringify({ data: { field: 42 } }), {
        headers: { "content-type": "application/json" },
      }),
    );

    await expect(Promise.all([first, second])).resolves.toEqual([
      { field: 42 },
      { field: 42 },
    ]);

    await request({ query: serverConfigQuery, variables: undefined });
    expect(mockFetch).toHaveBeenCalledTimes(2);
  });

  it("never deduplicates generated mutations, unknown-kind operations, or abortable queries", async () => {
    mockFetch.mockReturnValue(new Promise<Response>(() => {}));

    void request({
      query: createWorkspaceEventMutation,
      variables: {} as never,
    });
    void request({
      query: createWorkspaceEventMutation,
      variables: {} as never,
    });
    expect(mockFetch).toHaveBeenCalledTimes(2);

    void request({ query: sampleOperation, variables: undefined });
    void request({ query: sampleOperation, variables: undefined });
    expect(mockFetch).toHaveBeenCalledTimes(4);

    const firstAbort = new AbortController();
    const secondAbort = new AbortController();
    void request({
      query: serverConfigQuery,
      variables: undefined,
      signal: firstAbort.signal,
    });
    void request({
      query: serverConfigQuery,
      variables: undefined,
      signal: secondAbort.signal,
    });
    expect(mockFetch).toHaveBeenCalledTimes(6);
    expect(mockFetch.mock.calls[4]?.[1].signal).toBe(firstAbort.signal);
    expect(mockFetch.mock.calls[5]?.[1].signal).toBe(secondAbort.signal);
  });

  it("propagates GraphQL errors and cleans up rejected in-flight entries", async () => {
    mockFetch
      .mockResolvedValueOnce(
        new Response(JSON.stringify({ errors: [{ message: "temporary" }] }), {
          headers: { "content-type": "application/json" },
          status: 500,
        }),
      )
      .mockResolvedValueOnce(
        new Response(JSON.stringify({ data: { recovered: true } }), {
          headers: { "content-type": "application/json" },
        }),
      );

    await expect(
      request({ query: serverConfigQuery, variables: undefined }),
    ).rejects.toThrow("temporary");
    await expect(
      request({ query: serverConfigQuery, variables: undefined }),
    ).resolves.toEqual({ recovered: true });
    expect(mockFetch).toHaveBeenCalledTimes(2);
  });
});
