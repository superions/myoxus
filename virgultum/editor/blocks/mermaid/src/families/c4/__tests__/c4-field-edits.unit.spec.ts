// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

import mermaid from "mermaid";
import { describe, expect, test } from "vitest";

import {
  editC4ElementFields,
  editC4RelationshipFields,
  layoutC4Diagram,
  parseMermaidC4Source,
  parseMermaidC4SourceWithDiagnostics,
  prepareC4ElementFields,
  readC4ElementFields,
} from "../../../index.js";

describe("C4 element and relationship text field edits", () => {
  test("updates Container technology and description directly on the element call without UpdateElementStyle", async () => {
    mermaid.initialize({ startOnLoad: false });
    const source = 'C4Container\n  Container(container, "Rust API")\n';
    const model = parseMermaidC4Source(source)!;
    const element = model.elements[0]!;
    const selectionId = element.resolution!.selectionId;

    const prepared = prepareC4ElementFields(model, selectionId, {
      ...readC4ElementFields(element),
      technology: "Axum / GraphQL",
    });
    expect(prepared.draft).toBeDefined();
    const result = editC4ElementFields(model, prepared.draft!, true);

    expect(result.status).toBe("changed");
    expect(result.source).toContain(
      'Container(container, "Rust API", "Axum / GraphQL")',
    );
    expect(result.source).not.toContain("UpdateElementStyle");
    expect(result.model.elements[0]?.technology).toBe("Axum / GraphQL");

    const parsed = parseMermaidC4SourceWithDiagnostics(result.source);
    expect(parsed.nativeRenderable).toBe(true);
    expect(parsed.diagnostics).toEqual([]);
    await expect(mermaid.parse(result.source)).resolves.toBeTruthy();

    const withDescrPrepared = prepareC4ElementFields(
      result.model,
      selectionId,
      {
        ...readC4ElementFields(result.model.elements[0]!),
        description: "Serves GraphQL and REST APIs",
      },
    );
    const withDescr = editC4ElementFields(
      result.model,
      withDescrPrepared.draft!,
      true,
    );
    expect(withDescr.source).toContain(
      'Container(container, "Rust API", "Axum / GraphQL", "Serves GraphQL and REST APIs")',
    );
    expect(withDescr.source).not.toContain("UpdateElementStyle");
    await expect(mermaid.parse(withDescr.source)).resolves.toBeTruthy();
  });

  test("updates omitted relationship technology on Rel without UpdateRelStyle and exports layoutC4Diagram", async () => {
    mermaid.initialize({ startOnLoad: false });
    const source =
      'C4Container\n  Person(user, "User")\n  Container(api, "API")\n  Rel(user, api, "Calls")\n';
    const model = parseMermaidC4Source(source)!;
    const relId = model.relationships[0]!.resolution!.selectionId;

    const result = editC4RelationshipFields(model, relId, {
      technology: "HTTPS / JSON",
    });
    expect(result.status).toBe("changed");
    expect(result.source).toContain('Rel(user, api, "Calls", "HTTPS / JSON")');
    expect(result.source).not.toContain("UpdateRelStyle");
    expect(
      parseMermaidC4SourceWithDiagnostics(result.source).nativeRenderable,
    ).toBe(true);
    await expect(mermaid.parse(result.source)).resolves.toBeTruthy();

    const laidOut = layoutC4Diagram(result.model);
    expect(laidOut.elements).toHaveLength(2);
    expect(laidOut.elements[1]!.x).toBeGreaterThan(laidOut.elements[0]!.x);
  });
});
