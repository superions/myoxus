import { readFileSync } from "node:fs";
import { resolve } from "node:path";

import { vi } from "vitest";

const I18N_MOCK_CACHE_KEY = Symbol.for("myoxus.vitest.i18nMockData");

interface CachedI18nMockData {
  en: Record<string, string>;
  completenesses: unknown;
  SUPPORTED_LANGUAGES: unknown;
}

async function loadCachedI18nMockData(): Promise<CachedI18nMockData> {
  const proc = process as unknown as Record<
    symbol,
    CachedI18nMockData | undefined
  >;
  if (proc[I18N_MOCK_CACHE_KEY]) {
    return proc[I18N_MOCK_CACHE_KEY];
  }

  const i18nRoot = resolve(import.meta.dirname, "../../../../client/libs/i18n");
  const en = Object.freeze(
    JSON.parse(
      readFileSync(resolve(i18nRoot, "src/resources/en.json"), "utf8"),
    ) as Record<string, string>,
  );
  const completenesses = Object.freeze(
    JSON.parse(
      readFileSync(resolve(i18nRoot, "src/i18n-completenesses.json"), "utf8"),
    ),
  );
  // Real SUPPORTED_LANGUAGES metadata needed by I18n entity internals. Loaded
  // once per worker thread so isolated test files do not re-evaluate en.json
  // and the locale loader map on every file.
  const { SUPPORTED_LANGUAGES } =
    await import("../../../../client/libs/i18n/src/resources/index");

  const cached: CachedI18nMockData = {
    en,
    completenesses,
    SUPPORTED_LANGUAGES,
  };
  proc[I18N_MOCK_CACHE_KEY] = cached;
  return cached;
}

// Global i18n mock — loads REAL English translations so tests can assert on
// actual visible text instead of opaque i18n key strings.
vi.mock("@myoxus/i18n", async () => {
  const { en, completenesses, SUPPORTED_LANGUAGES } =
    await loadCachedI18nMockData();

  // Locale-loader coverage belongs to i18n's date-locale-coverage and
  // captcha-widget-coverage specs. Loading every locale in every component
  // mock repeats that contract and defeats production's lazy locale loading.

  /** Resolve interpolation placeholders: {{name}} → options.name */
  const interpolate = (text: string, options?: Record<string, any>): string => {
    if (!options) return text;
    let result = text;
    Object.entries(options).forEach(([k, v]) => {
      result = result.replace(new RegExp(`\\{\\{${k}\\}\\}`, "g"), String(v));
    });
    return result;
  };

  const t = (key: string, options?: Record<string, any>): string => {
    // Handle basic plural forms: try _one/_other suffixed keys first
    if (options && typeof options.count === "number") {
      const pluralSuffix = options.count === 1 ? "_one" : "_other";
      const pluralKey = `${key}${pluralSuffix}`;
      if (en[pluralKey]) {
        return interpolate(en[pluralKey], options);
      }
    }

    const text = en[key];
    if (!text) return key; // fallback to key for missing translations
    return interpolate(text, options);
  };

  const i18nInstance = {
    t,
    exists: (key: string) => key in en,
    language: "en",
    changeLanguage: () => Promise.resolve(),
    use: () => ({}),
    init: () => Promise.resolve(),
    on: () => {},
  };

  return {
    useI18n: () => {
      const methods = {
        t,
        exists: (key: string) => key in en,
        language: "en",
        changeLanguage: () => Promise.resolve(),
        on: () => {},
      };
      return new Proxy(methods, {
        get(target: any, prop: string) {
          if (prop in target) return target[prop];
          return () => prop;
        },
        has(_target: any, _prop: string) {
          return true;
        },
      });
    },
    Trans: ({ children }: any) => children,
    I18nextProvider: ({ children }: any) => children,
    getOrCreateI18n: () => i18nInstance,
    I18n: new Proxy(
      {},
      {
        get(_target: any, prop: string) {
          if (prop === "t") return t;
          if (prop === "exists") return (key: string) => key in en;
          if (prop === "language") return "en";
          if (prop === "changeLanguage") return () => Promise.resolve();
          return () => prop;
        },
      },
    ),
    // Expose real data objects required by I18n entity internals
    SUPPORTED_LANGUAGES,
    i18nCompletenesses: completenesses,
  };
});

if (typeof window !== "undefined" && HTMLCanvasElement) {
  // @ts-expect-error allow vitest global mock
  HTMLCanvasElement.prototype.getContext = () => {
    return {
      fillRect: vi.fn(),
      // Semantic renderer consumers need measurement; desktop QA owns pixels.
      font: "",
      measureText: (text: string) => ({ width: text.length * 7 }),
    };
  };
}
