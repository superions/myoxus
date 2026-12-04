function getModuleResourcePath(module: any): string | null {
  const modulePath =
    module?.nameForCondition?.() || module?.context || module?.resource;
  return typeof modulePath === "string" ? modulePath : null;
}

/**
 * Extract the innermost npm package or scope name following `node_modules/`.
 * Scoped packages (`@scope/pkg`) return `@scope` unless matched by a finer
 * boundary (such as `@shikijs/langs` or `@mantine/charts`).
 */
function getTopLevelNpmPackageOrScope(modulePath: string): string | null {
  let match: RegExpExecArray | null = null;
  const pattern = /[\\/]node_modules[\\/]([^\\/]+)/g;
  let next: RegExpExecArray | null;
  while ((next = pattern.exec(modulePath)) !== null) {
    match = next;
  }
  return match?.[1] ?? null;
}

/**
 * Heavy or dynamically-selected optional runtimes that must stay in isolated
 * async chunks. Splitting *every* tiny `node_modules` dependency into its own
 * `npm-async-<pkg>` chunk explodes cold-load route entry into >150 tiny HTTP
 * requests (e.g. remark/rehype/micromark/unist helpers); all non-listed small
 * async packages stay bundled with their owning lazy chunk or share via
 * Rspack's `minSize` threshold.
 */
const ISOLATED_ASYNC_VENDOR_PACKAGES = new Set([
  "@mantine",
  "@myriaddreamin",
  "@shikijs",
  "@xyflow",
  "bpmn-js",
  "cytoscape",
  "diagram-js",
  "docx",
  "elkjs",
  "katex",
  "mermaid",
  "pdfjs-dist",
  "recharts",
  "three",
]);

function getIsolatedAsyncVendorChunkName(modulePath: string): string | null {
  // Shiki's language/theme registries already use per-entry dynamic imports.
  // Grouping the entire scope reunites them and loads every grammar/theme
  // when the first code block requests just one. Keep those boundaries.
  const shikiEntry = modulePath.match(
    /[\\/]node_modules[\\/]@shikijs[\\/](langs|themes)[\\/]dist[\\/]([^\\/]+)\.mjs$/,
  );
  if (shikiEntry && shikiEntry[2] !== "index") {
    return `npm-async-@shikijs-${shikiEntry[1]}-${shikiEntry[2]}`;
  }

  // Shiki's embedded Oniguruma WASM (~620 KB) is dynamically imported on first
  // code-block or inline-LaTeX highlight. Keep it out of `npm-async-@shikijs`
  // so routes importing `@shikijs/core` (such as `/home` or `/:pageId`) do not
  // eagerly download and parse the WASM payload before any code block renders.
  if (
    /[\\/]node_modules[\\/]@shikijs[\\/]engine-oniguruma[\\/]dist[\\/]wasm-inlined\.mjs$/.test(
      modulePath,
    )
  ) {
    return "npm-async-@shikijs-oniguruma-wasm";
  }

  // `new URL("pdfjs-dist/build/pdf.worker.min.mjs", import.meta.url)` creates a
  // tiny static asset-URL module under `node_modules/pdfjs-dist/build/`. Never
  // merge it into `npm-async-pdfjs-dist`, otherwise any module that computes
  // the worker URL alongside a dynamic `import("pdfjs-dist")` pulls the entire
  // ~442 KB `pdfjs-dist` runtime into its static chunk graph.
  if (
    /[\\/]node_modules[\\/]pdfjs-dist[\\/]build[\\/]pdf\.worker(?:\.min)?\.mjs$/.test(
      modulePath,
    )
  ) {
    return null;
  }

  // Ordinary async Mantine controls must not reunite the optional chart
  // runtime with their first-use requests through the scope chunk.
  const optionalMantine = modulePath.match(
    /[\\/]node_modules[\\/]@mantine[\\/](charts)[\\/]/,
  );
  if (optionalMantine) {
    return `npm-async-@mantine-${optionalMantine[1]}`;
  }

  const pkg = getTopLevelNpmPackageOrScope(modulePath);
  if (!pkg || !ISOLATED_ASYNC_VENDOR_PACKAGES.has(pkg)) {
    return null;
  }
  return `npm-async-${pkg}`;
}

function testPackageName(regexp: RegExp): (module: any) => boolean {
  return (module: any) =>
    module.nameForCondition && regexp.test(module.nameForCondition());
}

// https://hackernoon.com/the-100-correct-way-to-split-your-chunks-with-webpack-f8a9df5b7758
export const productionCacheGroups = {
  i18n: {
    test: /client[\\/]libs[\\/]i18n[\\/]/,
    name: (module: any) => {
      const resource = module?.resource || module?.nameForCondition?.() || "";
      const name =
        typeof resource === "string"
          ? resource.match(/[\\/]([^\\/]+)\.json$/)?.[1]
          : undefined;
      if (name && name !== "en" && name !== "i18n-completenesses") {
        return `i18n-langs.${name}`;
      }

      return "i18n";
    },
    priority: 200,
    enforce: true,
  },
  asyncVendor: {
    test: (module: any) => {
      const modulePath = getModuleResourcePath(module);
      return (
        modulePath !== null &&
        getIsolatedAsyncVendorChunkName(modulePath) !== null
      );
    },
    name(module: any) {
      const modulePath = getModuleResourcePath(module);
      return (
        (modulePath && getIsolatedAsyncVendorChunkName(modulePath)) ||
        "app-async"
      );
    },
    priority: Number.MAX_SAFE_INTEGER,
    chunks: "async" as const,
    // Enforce so small individual lazy boundaries (e.g. a 4 KB Shiki grammar
    // or theme) stay isolated even with a 30 KB global `splitChunks.minSize`.
    enforce: true,
  },
  react: {
    name: `npm-react`,
    test: testPackageName(
      /[\\/]node_modules[\\/](react|react-dom|scheduler)[\\/]/,
    ),
    priority: 200,
    enforce: true,
  },
  rxjs: {
    name: `npm-rxjs`,
    test: testPackageName(/[\\/]node_modules[\\/]rxjs[\\/]/),
    priority: 200,
    enforce: true,
  },
  vendor: {
    name: "vendor",
    test: /[\\/]node_modules[\\/]/,
    priority: 190,
    enforce: true,
  },
  styles: {
    name: "styles",
    test: (module: any) => {
      const resource = module.nameForCondition?.();
      return (
        typeof resource === "string" &&
        resource.endsWith(".css") &&
        !module.type.startsWith("javascript") &&
        // A shared initial stylesheet must not reunite the lazy modeller's CSS
        // with parser/source imports. XYFlow is shared with the lazy document
        // graph; its CSS follows that runtime, not ordinary editor startup.
        !/[\\/]client[\\/]libs[\\/]bpmn-editor[\\/]/.test(resource) &&
        !/[\\/]node_modules[\\/]@xyflow[\\/]/.test(resource)
      );
    },
    chunks: "initial" as const,
    minSize: 1,
    minChunks: 1,
    reuseExistingChunk: true,
    priority: 1000,
    enforce: true,
  },
};
