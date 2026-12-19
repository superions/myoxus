// SPDX-License-Identifier: AGPL-3.0-or-later

import mermaid from "mermaid";
import { expect, test, vi } from "vitest";
import { renderMermaidSvg, resolveMermaidPreviewTheme } from "../renderer.js";

const source = `C4Container
title Diagram title
accTitle: Accessible title
Boundary(team, "Team") {
Container(api, "API", "Rust")
}
UpdateElementStyle(api, $techn="Updated")
Person(user, "User")
Rel(user, api, "Uses")
Rel(api, api, "Self check")`;

test("renders native C4 title, accessible title, updated technology and self-relations", async () => {
  const { svg } = await renderMermaidSvg(source);
  expect(svg).toContain("Diagram title");
  expect(svg).toContain("Accessible title");
  expect(svg).toContain("Updated");
  expect(svg).toContain("Self check");
  expect(svg).not.toContain("NaN");
});

test("the serialized renderer recovers after a native render failure and accepts the next turn", async () => {
  let calls = 0;
  const render = vi.spyOn(mermaid, "render").mockImplementation(async () => {
    if (++calls === 1) throw new Error("injected native render failure");
    return {
      svg: "<svg></svg>",
      diagramType: "c4",
      width: 100,
      height: 100,
      warnings: [],
    };
  });
  try {
    await expect(renderMermaidSvg(source)).rejects.toThrow(
      "injected native render failure",
    );
    await expect(renderMermaidSvg(source)).resolves.toEqual({
      svg: "<svg></svg>",
    });
  } finally {
    render.mockRestore();
  }
});

test("loads the optional hand-drawn extension on demand without altering classic renders", async () => {
  const flowchart = "flowchart TD\n  A[Start] --> B[End]\n";
  const classicBefore = await renderMermaidSvg(flowchart, { idPrefix: "c1" });
  const frontmatterHandDrawn = await renderMermaidSvg(
    `---\nconfig:\n  look: handDrawn\n  handDrawnSeed: 42\n---\n${flowchart}`,
    { idPrefix: "h1" },
  );
  const optionHandDrawn = await renderMermaidSvg(flowchart, {
    idPrefix: "h2",
    look: "handDrawn",
    handDrawnSeed: 42,
  });
  const classicAfter = await renderMermaidSvg(flowchart, { idPrefix: "c2" });

  expect(frontmatterHandDrawn.svg.length).toBeGreaterThan(
    classicBefore.svg.length * 2,
  );
  expect(optionHandDrawn.svg.replaceAll("h2", "h1")).not.toBe(
    classicBefore.svg.replaceAll("c1", "h1"),
  );
  expect(classicAfter.svg.replace(/c2-[^"'\s)]+/g, "RENDER_ID")).toBe(
    classicBefore.svg.replace(/c1-[^"'\s)]+/g, "RENDER_ID"),
  );
});

test("resolves active dark preview theme while letting authored frontmatter themes override it", async () => {
  const root = document.documentElement;
  const previousTheme = root.getAttribute("data-theme");
  const previousScheme = root.getAttribute("data-mantine-color-scheme");
  try {
    root.removeAttribute("data-theme");
    root.removeAttribute("data-mantine-color-scheme");
    expect(resolveMermaidPreviewTheme()).toBe("default");

    root.setAttribute("data-theme", "dark");
    expect(resolveMermaidPreviewTheme()).toBe("dark");

    const lightScope = document.createElement("div");
    lightScope.setAttribute("data-theme", "light");
    const child = document.createElement("div");
    lightScope.append(child);
    expect(resolveMermaidPreviewTheme(child)).toBe("default");

    root.removeAttribute("data-theme");
    root.setAttribute("data-mantine-color-scheme", "dark");
    expect(resolveMermaidPreviewTheme()).toBe("dark");

    const gantt =
      "gantt\ndateFormat YYYY-MM-DD\nsection M13\nTask :a1, 2026-12-16, 2d\n";
    const darkGantt = await renderMermaidSvg(gantt, { theme: "dark" });
    const authoredForest = await renderMermaidSvg(
      `---\nconfig:\n  theme: forest\n---\n${gantt}`,
      { theme: "dark" },
    );
    expect(darkGantt.svg).toContain("#e8e9f7");
    expect(authoredForest.svg).toContain("#cde498");
  } finally {
    if (previousTheme === null) root.removeAttribute("data-theme");
    else root.setAttribute("data-theme", previousTheme);
    if (previousScheme === null)
      root.removeAttribute("data-mantine-color-scheme");
    else root.setAttribute("data-mantine-color-scheme", previousScheme);
  }
});
