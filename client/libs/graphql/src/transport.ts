// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

import { DebugLogger } from "@myoxus/debug";
import { GraphQLError } from "@myoxus/error";
import type { ExecutionResult } from "graphql";

import type { GraphQLQuery } from "./graphql";
import type { Mutations, Queries } from "./operations";

export type NotArray<T> = T extends Array<unknown> ? never : T;

export type FetchInit = RequestInit & { timeout?: number };

export type _QueryVariables<Q extends GraphQLQuery> =
  Q["id"] extends Queries["name"]
    ? Extract<Queries, { name: Q["id"] }>["variables"]
    : Q["id"] extends Mutations["name"]
      ? Extract<Mutations, { name: Q["id"] }>["variables"]
      : undefined;

export type QueryVariables<Q extends GraphQLQuery> =
  _QueryVariables<Q> extends never | Record<string, never>
    ? never
    : _QueryVariables<Q>;

export type QueryResponse<Q extends GraphQLQuery> = Extract<
  Queries | Mutations,
  { name: Q["id"] }
>["response"];

type NullableKeys<T> = {
  [K in keyof T]: null extends T[K] ? K : never;
}[keyof T];

type NonNullableKeys<T> = {
  [K in keyof T]: null extends T[K] ? never : K;
}[keyof T];

export type RecursiveMaybeFields<T> = T extends
  number | boolean | string | null | undefined
  ? T
  : {
      [K in NullableKeys<T>]?: RecursiveMaybeFields<T[K]>;
    } & {
      [K in NonNullableKeys<T>]: RecursiveMaybeFields<T[K]>;
    };

type AllowedRequestContext = Omit<RequestInit, "method" | "body">;

export interface RequestBody {
  operationName?: string;
  variables: any;
  query: string;
  form?: FormData;
}

type QueryVariablesOption<Q extends GraphQLQuery> =
  QueryVariables<Q> extends never
    ? { variables?: undefined }
    : { variables: RecursiveMaybeFields<QueryVariables<Q>> };

export type RequestOptions<Q extends GraphQLQuery> = QueryVariablesOption<Q> & {
  context?: AllowedRequestContext;
  keepNilVariables?: boolean;
  timeout?: number;
  signal?: AbortSignal;
};

export type QueryOptions<Q extends GraphQLQuery> = RequestOptions<Q> & {
  query: Q;
};

export type MutationOptions<M extends GraphQLQuery> = RequestOptions<M> & {
  mutation: M;
};

function isPlainRecord(value: unknown): value is Record<string, unknown> {
  return (
    typeof value === "object" &&
    value !== null &&
    !Array.isArray(value) &&
    !(value instanceof File)
  );
}

function stripNullishVariables(input: unknown): unknown {
  if (!isPlainRecord(input)) {
    return input;
  }
  const cleaned: Record<string, unknown> = {};
  for (const [key, value] of Object.entries(input)) {
    if (value === null || value === undefined) {
      continue;
    }
    cleaned[key] = isPlainRecord(value) ? stripNullishVariables(value) : value;
  }
  return cleaned;
}

/**
 * Encodes a GraphQL request containing `File` values as `multipart/form-data`
 * per the GraphQL multipart request specification.
 */
export function transformToForm(body: RequestBody): FormData {
  const form = new FormData();
  const operations: {
    name?: string;
    query: string;
    variables: unknown;
    map: Record<string, string[]>;
  } = {
    query: body.query,
    variables: body.variables,
    map: {},
  };
  if (body.operationName) {
    operations.name = body.operationName;
  }

  const fileMap: Record<string, string[]> = {};
  const uploads: File[] = [];

  const collectUploads = (path: string, value: unknown): void => {
    if (value instanceof File) {
      const slot = String(uploads.length);
      fileMap[slot] = [path];
      uploads.push(value);
      return;
    }
    if (Array.isArray(value)) {
      value.forEach((entry, index) =>
        collectUploads(`${path}.${index}`, entry),
      );
      return;
    }
    if (value && typeof value === "object") {
      for (const [key, nested] of Object.entries(value)) {
        collectUploads(`${path}.${key}`, nested);
      }
    }
  };

  if (body.variables) {
    collectUploads("variables", body.variables);
  }

  form.set("operations", JSON.stringify(operations));
  form.set("map", JSON.stringify(fileMap));
  uploads.forEach((file, index) => {
    form.set(String(index), file);
  });
  return form;
}

function buildHeaders(
  contextHeaders: HeadersInit | undefined,
  extraHeaders: Record<string, string>,
): Record<string, string> {
  const merged: Record<string, string> = {};
  if (contextHeaders instanceof Headers) {
    contextHeaders.forEach((value, key) => {
      merged[key] = value;
    });
  } else if (Array.isArray(contextHeaders)) {
    for (const [key, value] of contextHeaders) {
      merged[key] = value;
    }
  } else if (contextHeaders) {
    Object.assign(merged, contextHeaders);
  }
  return Object.assign(merged, extraHeaders);
}

function serializePayload<Q extends GraphQLQuery>(
  options: QueryOptions<Q>,
): RequestBody | FormData {
  const variables =
    (options.keepNilVariables ?? true)
      ? options.variables
      : stripNullishVariables(options.variables);
  const payload: RequestBody = {
    query: options.query.query,
    variables,
  };
  if (options.query.op) {
    payload.operationName = options.query.op;
  }
  return options.query.file ? transformToForm(payload) : payload;
}

/**
 * Creates a typed GraphQL HTTP client bound to `endpoint`, deduplicating
 * identical in-flight non-abortable queries while keeping mutations independent.
 */
export const gqlFetcherFactory = (
  endpoint: string,
  fetcher: (input: string, init?: FetchInit) => Promise<Response> = fetch,
) => {
  const logger = new DebugLogger("GraphQL");
  const activeQueries = new Map<string, Promise<unknown>>();

  return async function executeGraphQL<Query extends GraphQLQuery>(
    options: QueryOptions<Query>,
  ): Promise<QueryResponse<Query>> {
    if (
      BUILD_CONFIG.appBuildType === "internal" &&
      options.query.deprecations?.length
    ) {
      for (const notice of options.query.deprecations) {
        logger.warn(notice);
      }
    }

    const payload = serializePayload(options);
    const multipart = payload instanceof FormData;
    const jsonBody = multipart ? null : JSON.stringify(payload);
    const requestHeaders: Record<string, string> = {
      "x-operation-name": options.query.op,
    };
    if (!multipart) {
      requestHeaders["content-type"] = "application/json";
    }

    const hasCallerSignal = Boolean(options.signal ?? options.context?.signal);
    const canDeduplicate =
      options.query.kind === "query" &&
      !multipart &&
      jsonBody !== null &&
      !hasCallerSignal;
    const dedupeKey = canDeduplicate
      ? `${options.query.op}:${jsonBody}`
      : undefined;

    if (dedupeKey) {
      const pending = activeQueries.get(dedupeKey);
      if (pending) {
        return pending as Promise<QueryResponse<Query>>;
      }
    }

    const init: FetchInit = {
      ...options.context,
      method: "POST",
      headers: buildHeaders(options.context?.headers, requestHeaders),
      body: multipart ? payload : jsonBody,
      timeout: options.timeout,
      signal: options.signal ?? options.context?.signal,
    };

    const requestPromise = fetcher(endpoint, init).then(async (response) => {
      if (
        response.headers.get("content-type")?.startsWith("application/json")
      ) {
        const parsed = (await response.json()) as ExecutionResult;
        if (response.status >= 400 || parsed.errors) {
          if (parsed.errors && parsed.errors.length > 0) {
            const first = parsed.errors[0];
            throw new GraphQLError(first.message, first);
          }
          throw new GraphQLError("Empty GraphQL error body");
        }
        if (parsed.data) {
          return parsed.data as unknown as QueryResponse<Query>;
        }
      }
      throw new GraphQLError(
        `GraphQL query responds unexpected result, query ${options.query.op}`,
      );
    });

    if (dedupeKey) {
      activeQueries.set(dedupeKey, requestPromise);
      const release = () => {
        activeQueries.delete(dedupeKey);
      };
      requestPromise.then(release, release);
    }

    return requestPromise;
  };
};
