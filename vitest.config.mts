import { resolve } from "node:path";
import { fileURLToPath } from "node:url";

import { defineConfig } from "vitest/config";

import { createDecoratorTransform } from "./build/scripts/test/vite-decorator-transform.mjs";
import { findIsolatedSpecFiles } from "./build/scripts/test/vitest-isolation-partition.mjs";

const rootDir = fileURLToPath(new URL(".", import.meta.url));

const frontendUnitExcludes = [
  "**/node_modules",
  "**/dist",
  "**/build",
  "**/out",
  "**/client/apps/electron",
  // Project-local excludes own collection in Vitest's multi-project
  // setup; CLI excludes alone do not remove these Mobile UI owners.
  "client/libs/ui-facade/src/mobile-*.spec.tsx",
  "client/libs/core/src/mobile/**",
  "client/libs/core/src/components/mobile/**",
];

const frontendUnitIsolatedCandidates = findIsolatedSpecFiles(rootDir, [
  "client/libs",
  "client/apps",
  "client/admin/workspaces/admin",
  "client/web/workspaces/web",
  "client/branding",
  "virgultum/editor/all/src/widgets",
  "virgultum/editor/all/src/__tests__",
]).filter((file) =>
  file.endsWith(".spec.ts") || file.endsWith(".spec.tsx")
    ? !file.startsWith("virgultum/editor/all/src/__tests__/") ||
      file === "virgultum/editor/all/src/__tests__/frontmatter.unit.spec.ts"
    : false,
);

const virgultumAnnotationSpecs = [
  "virgultum/editor/all/src/__tests__/annotation-model.unit.spec.ts",
  "virgultum/editor/all/src/__tests__/callout-model.unit.spec.ts",
  "virgultum/editor/all/src/__tests__/pending-text-marks.unit.spec.ts",
  "virgultum/editor/all/src/__tests__/document-embed-model.unit.spec.ts",
  "virgultum/editor/all/src/__tests__/footnote-model.unit.spec.ts",
  "virgultum/core/src/__tests__/adapters/middlewares/document-reference.unit.spec.ts",
  "virgultum/core/src/__tests__/utils/document-field.unit.spec.ts",
  "virgultum/content/src/inlines/footnote/__tests__/adapters/preprocessor.unit.spec.ts",
  "virgultum/content/src/inlines/footnote/__tests__/citation-preview-session.unit.spec.ts",
  "virgultum/content/src/workbook/workbook.unit.spec.ts",
  "virgultum/canvas/src/blocks/frame/present/__tests__/presentation-transition.unit.spec.ts",
  "virgultum/canvas/src/gfx/search/__tests__/search-highlight-overlay.unit.spec.ts",
  "virgultum/canvas/src/gfx/template/__tests__/template-registry.unit.spec.ts",
  "virgultum/editor/all/src/fragments/frame-panel/__tests__/frame-navigator-controller.unit.spec.ts",
  "virgultum/editor/all/src/fragments/outline/__tests__/document-outline-controller.unit.spec.ts",
  "virgultum/embeds/src/bookmark/__tests__/adapters/preprocessor.unit.spec.ts",
  "virgultum/embeds/src/image/__tests__/page-image.unit.spec.ts",
  "virgultum/editor/all/src/extensions/__tests__/manifest-consistency.unit.spec.ts",
];

const isolatedVirgultumAnnotationSet = new Set(
  findIsolatedSpecFiles(rootDir, ["virgultum"]),
);
const virgultumAnnotationIsolatedSpecs = [
  ...virgultumAnnotationSpecs.filter((file) =>
    isolatedVirgultumAnnotationSet.has(file),
  ),
  ...[...isolatedVirgultumAnnotationSet].filter(
    (f) =>
      f.startsWith("virgultum/content/src/word-doc/") &&
      f.endsWith(".unit.spec.ts"),
  ),
];
const virgultumAnnotationSharedSpecs = virgultumAnnotationSpecs.filter(
  (file) => !isolatedVirgultumAnnotationSet.has(file),
);

export default defineConfig({
  root: rootDir,
  plugins: [createDecoratorTransform()],
  oxc: {
    jsx: { runtime: "automatic" },
  },
  assetsInclude: ["**/*.md", "**/*.zip"],
  server: {
    watch: {
      // Exclude large directories that are not test sources to avoid hitting inotify limits
      ignored: ["**/target/**", "**/.git/**", "**/virgultum/**"],
    },
  },
  resolve: {
    alias: {
      // Pin Yjs to its single ESM entry so CJS/ESM transitive imports cannot
      // instantiate a second copy and break constructor checks.
      yjs: resolve(rootDir, "node_modules/yjs/dist/yjs.mjs"),
      "@myoxus/core": fileURLToPath(
        new URL("./client/libs/core/src", import.meta.url),
      ),
      "@myoxus/ui-facade/charts": fileURLToPath(
        new URL(
          "./client/libs/ui-facade/src/data-views/charts/index.ts",
          import.meta.url,
        ),
      ),
      "@myoxus/ui-facade/code-highlight": fileURLToPath(
        new URL(
          "./client/libs/ui-facade/src/code-highlight.tsx",
          import.meta.url,
        ),
      ),
      "@myoxus/ui-facade/data-views": fileURLToPath(
        new URL(
          "./client/libs/ui-facade/src/data-views/index.ts",
          import.meta.url,
        ),
      ),
      "@myoxus/ui-facade/dates": fileURLToPath(
        new URL("./client/libs/ui-facade/src/date-picker.tsx", import.meta.url),
      ),
      "@myoxus/ui-facade/provider": fileURLToPath(
        new URL("./client/libs/ui-facade/src/provider.tsx", import.meta.url),
      ),
      "@myoxus/ui-facade/mobile-shell": fileURLToPath(
        new URL("./client/libs/ui-facade/src/mobile-shell.ts", import.meta.url),
      ),
      "@myoxus/ui-facade": fileURLToPath(
        new URL("./client/libs/ui-facade/src/index.tsx", import.meta.url),
      ),
    },
  },
  test: {
    fsModuleCache: true,
    projects: [
      {
        extends: true,
        test: {
          name: "frontend-unit",
          pool: "threads",
          // Pure unit specs share transformed module graphs across files;
          // specs with module mocks or global mutations are automatically
          // routed into frontend-unit-isolated below.
          isolate: false,
          include: [
            "{client/libs,client/apps,client/admin/workspaces/admin,client/web/workspaces/web,client/branding}/**/*.spec.{ts,tsx}",
            "virgultum/editor/all/src/widgets/**/*.unit.spec.ts",
            "virgultum/editor/all/src/__tests__/frontmatter.unit.spec.ts",
          ],
          exclude: [...frontendUnitExcludes, ...frontendUnitIsolatedCandidates],
        },
      },
      ...(frontendUnitIsolatedCandidates.length > 0
        ? [
            {
              extends: true,
              test: {
                name: "frontend-unit-isolated",
                pool: "threads",
                isolate: true,
                include: frontendUnitIsolatedCandidates,
                exclude: frontendUnitExcludes,
              },
            },
          ]
        : []),
      {
        extends: true,
        test: {
          name: "virgultum-annotations",
          pool: "threads",
          isolate: false,
          include: [
            ...virgultumAnnotationSharedSpecs,
            "virgultum/content/src/word-doc/**/*.unit.spec.ts",
          ],
          exclude: [...isolatedVirgultumAnnotationSet],
          environment: "happy-dom",
        },
      },
      ...(virgultumAnnotationIsolatedSpecs.length > 0
        ? [
            {
              extends: true,
              test: {
                name: "virgultum-annotations-isolated",
                pool: "threads",
                isolate: true,
                include: virgultumAnnotationIsolatedSpecs,
                environment: "happy-dom",
              },
            },
          ]
        : []),
      {
        extends: true,
        test: {
          name: "virgultum-markdown",
          pool: "threads",
          isolate: false,
          include: [
            "virgultum/editor/all/src/__tests__/adapters/markdown.unit.spec.ts",
            "virgultum/editor/all/src/__tests__/adapters/html.unit.spec.ts",
          ],
          environment: "happy-dom",
          testNamePattern:
            /(?:line-break semantics stabilize across repeated and cross-writer roundtrips|full-document imports consume only their matching title heading|block anchor provenance survives native import, model edits and both writer passes|a matching title with an explicit anchor remains an ordinary editable heading|precise references resolve only current authorized native targets|client Markdown imports retain forward and local native navigation targets|footnote|table)/,
        },
      },
      "./client/apps/electron/vitest.config.mts",
    ],
    environmentOptions: {
      happyDOM: {
        settings: {
          // Unit tests assert DOM contract and loader behaviour; stylesheet
          // contents are covered by static file tests. Real CSS fetches from
          // Happy-DOM would make green tests noisy and environment-dependent.
          disableCSSFileLoading: true,
          handleDisabledFileLoadingAsSuccess: true,
        },
      },
    },
    globalSetup: [
      resolve(rootDir, "./build/scripts/test/setup/global-setup.ts"),
    ],
    setupFiles: [
      resolve(rootDir, "./build/scripts/test/setup/polyfill.ts"),
      resolve(rootDir, "./build/scripts/test/setup/custom-elements.ts"),
      resolve(rootDir, "./build/scripts/test/setup/vi-mock.ts"),
      resolve(rootDir, "./build/scripts/test/setup/global.ts"),
    ],
    testTimeout: 5000,
    coverage: {
      provider: "istanbul", // or 'c8'
      reporter: ["lcov"],
      reportsDirectory: resolve(rootDir, ".coverage/store"),
    },
  },
});
