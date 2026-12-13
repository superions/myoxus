// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

import type { DocsService } from "@myoxus/core/modules/doc";
import { Service } from "@myoxus/infra";
import { map, type Observable } from "rxjs";

import type { FilterProvider } from "../../provider";
import type { FilterParams } from "../../types";

/**
 * Collection rules filter backed by `DocsStore.resolveDocKind`.
 *
 * Accepts a single canonical kind (`"content"`) or a comma-separated allowlist
 * (`"content,template"`). Unclassified remote arrivals resolve to `"unknown"`
 * and therefore never match `"content"`.
 */
export class DocKindFilterProvider extends Service implements FilterProvider {
  constructor(private readonly docsService: DocsService) {
    super();
  }

  filter$(params: FilterParams): Observable<Set<string>> {
    const allowed = new Set(
      (params.value ?? "")
        .split(",")
        .map((entry) => entry.trim().toLowerCase())
        .filter(Boolean),
    );
    if (params.method === "is") {
      return this.docsService.docKinds$().pipe(
        map((kinds) => {
          const match = new Set<string>();
          for (const [id, kind] of kinds) {
            if (allowed.has(kind)) {
              match.add(id);
            }
          }
          return match;
        }),
      );
    }
    if (params.method === "is-not") {
      return this.docsService.docKinds$().pipe(
        map((kinds) => {
          const match = new Set<string>();
          for (const [id, kind] of kinds) {
            if (!allowed.has(kind)) {
              match.add(id);
            }
          }
          return match;
        }),
      );
    }
    throw new Error(`Unsupported method: ${params.method}`);
  }
}
