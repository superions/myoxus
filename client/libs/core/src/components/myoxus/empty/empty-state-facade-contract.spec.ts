import { existsSync, readFileSync } from "node:fs";
import { join } from "node:path";

import { describe, expect, test } from "vitest";

const repoRoot = process.cwd();
const emptyRoot = "client/libs/core/src/components/myoxus/empty";

function readRepoFile(path: string): string {
  return readFileSync(join(repoRoot, path), "utf8");
}

describe("core empty-state facade migration contract", () => {
  test("keeps product empty states on the shared Facade role", () => {
    const surface = readRepoFile(`${emptyRoot}/empty-surface.tsx`);
    const docs = readRepoFile(`${emptyRoot}/empty-documents.tsx`);

    expect(surface).toContain("EmptyState");
    expect(surface).toContain("ThemedImg");
    expect(surface).toContain("fluid");
    expect(docs).toContain("Button");

    for (const retired of [
      "layout.tsx",
      "action-button.tsx",
      "collection-detail.tsx",
      "docs.tsx",
      "types.ts",
    ]) {
      expect(existsSync(join(repoRoot, `${emptyRoot}/${retired}`))).toBe(false);
    }

    for (const removed of [
      "style.styles",
      "styles.",
      "classNames",
      "withUnit",
      "BUILD_CONFIG.isMobileEdition",
      "contentClassName",
      "style=",
      "font-size",
      "line-height",
      "px",
    ]) {
      expect(surface).not.toContain(removed);
    }
  });

  test("does not keep a local CSS island for empty-state layout or typography", () => {
    expect(existsSync(join(repoRoot, `${emptyRoot}/style.css`))).toBe(false);
    expect(existsSync(join(repoRoot, `${emptyRoot}/style.styles.ts`))).toBe(
      false,
    );
  });
});
