import { describe, expect, test } from "vitest";

import {
  resolveMermaidBlankSourceControl,
  resolveMermaidTemplateSourceControl,
} from "../mermaid-source-controls.js";

describe("Mermaid source controls", () => {
  test("resolves blank starter separately from pre-populated example templates", () => {
    const blank = resolveMermaidBlankSourceControl();
    const example = resolveMermaidTemplateSourceControl("flowchart-basic");

    expect(blank.source).toBe("flowchart TD\n");
    expect(example?.templateId).toBe("flowchart-basic");
    expect(example?.source).toContain("flowchart TD");
    expect(example?.source).not.toBe(blank.source);
    expect(resolveMermaidTemplateSourceControl("missing-template")).toBeNull();
  });
});
