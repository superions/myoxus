// SPDX-License-Identifier: AGPL-3.0-or-later
// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors

import { TemplateSourceType } from "@myoxus/graphql";

type I18nLike = {
  t: (key: string, optionsOrDefault?: any, options?: any) => string;
};

type BuiltinMetadataKeys = {
  title: string;
  description: string;
};

const BUILTIN_METADATA_KEYS: Record<string, BuiltinMetadataKeys> = {
  "agile-retro": {
    title: "com.myoxus.journal.template.title.agile-retro",
    description: "com.myoxus.journal.template.subtitle.agile-retro",
  },
  "agile-standup": {
    title: "com.myoxus.journal.template.title.agile-standup",
    description: "com.myoxus.journal.template.subtitle.agile-standup",
  },
  "business-daily": {
    title: "com.myoxus.journal.template.title.business-daily",
    description: "com.myoxus.journal.template.subtitle.business-daily",
  },
  eisenhower: {
    title: "com.myoxus.journal.template.title.eisenhower",
    description: "com.myoxus.journal.template.subtitle.eisenhower",
  },
  "getting-started-myoxus": {
    title: "com.myoxus.onboarding.getting-started.title",
    description: "com.myoxus.onboarding.getting-started.subtitle",
  },
  "gtd-weekly-review": {
    title: "com.myoxus.journal.template.title.gtd-weekly-review",
    description: "com.myoxus.journal.template.subtitle.gtd-weekly-review",
  },
  "hybrid-day-sprint": {
    title: "com.myoxus.journal.template.title.hybrid",
    description: "com.myoxus.journal.template.subtitle.hybrid",
  },
  "meeting-notes": {
    title: "com.myoxus.journal.template.title.meeting-notes",
    description: "com.myoxus.journal.template.subtitle.meeting-notes",
  },
  "personal-journal": {
    title: "com.myoxus.journal.template.title.personal",
    description: "com.myoxus.journal.template.subtitle.personal",
  },
  "time-blocking": {
    title: "com.myoxus.journal.template.title.time-blocking",
    description: "com.myoxus.journal.template.subtitle.time-blocking",
  },
  "welcome-myoxus": {
    title: "com.myoxus.onboarding.welcome.title",
    description: "com.myoxus.onboarding.welcome.subtitle",
  },
};

const PLACEHOLDER_PATTERN = /\{\{[^{}]+\}\}/;
const PRECEDED_PLACEHOLDER = / ?[·•—–\-|:/] ?\{\{[^{}]+\}\}/g;
const FOLLOWED_PLACEHOLDER = /\{\{[^{}]+\}\} ?[·•—–\-|:/] ?/g;
const BARE_PLACEHOLDER = /\{\{[^{}]+\}\}/g;
const PRECEDED_EMPTY_WRAPPER = / ?[·•—–\-|:/] ?(?:\( ?\)|\[ ?\])/g;
const FOLLOWED_EMPTY_WRAPPER = /(?<=^|[([]) ?(?:\( ?\)|\[ ?\]) ?[·•—–\-|:/] ?/g;
const BARE_EMPTY_WRAPPER = /\( ?\)|\[ ?\]/g;
const OUTER_SEPARATOR_CHARS = new Set([
  " ",
  "·",
  "•",
  "—",
  "–",
  "-",
  "|",
  ":",
  "/",
]);

function trimOuterSeparators(value: string): string {
  let start = 0;
  let end = value.length;
  while (start < end && OUTER_SEPARATOR_CHARS.has(value[start]!)) {
    start += 1;
  }
  while (end > start && OUTER_SEPARATOR_CHARS.has(value[end - 1]!)) {
    end -= 1;
  }
  return value.slice(start, end);
}

/**
 * Strips raw template variable placeholders (`{{date}}`, `{{input.*}}`, etc.)
 * and adjacent title separators for Admin catalog/policy/workspace display
 * while keeping persisted bundle/manifest titles untouched.
 *
 * Intentionally kept self-contained inside `@myoxus/admin` to avoid adding a
 * dependency on `@myoxus/core`.
 */
export function formatTemplateDisplayTitle(rawTitle: string): string {
  const trimmed = rawTitle.trim();
  if (!trimmed || !PLACEHOLDER_PATTERN.test(trimmed)) {
    return trimmed;
  }

  let cleaned = trimmed.replace(/\s+/g, " ");
  let previous = "";
  while (cleaned !== previous) {
    previous = cleaned;
    cleaned = cleaned
      .replace(PRECEDED_PLACEHOLDER, "")
      .replace(FOLLOWED_PLACEHOLDER, "")
      .replace(BARE_PLACEHOLDER, "")
      .replace(PRECEDED_EMPTY_WRAPPER, "")
      .replace(FOLLOWED_EMPTY_WRAPPER, "")
      .replace(BARE_EMPTY_WRAPPER, "")
      .replace(/ {2,}/g, " ")
      .trim();
  }

  cleaned = trimOuterSeparators(cleaned).replace(/ {2,}/g, " ").trim();

  return cleaned || trimmed;
}

function translateOrFallback(
  i18n: I18nLike,
  key: string | undefined,
  fallback: string | null | undefined,
) {
  if (!key) return fallback ?? null;
  const translated = i18n.t(key);
  return translated && translated !== key ? translated : (fallback ?? null);
}

function isBuiltin(entry: { source?: unknown }) {
  return String(entry.source) === TemplateSourceType.Builtin;
}

/** Shipped Myoxus templates keep localized metadata after moving to native bundles. */
function isLocalizedShippedTemplate(entry: {
  source?: unknown;
  slug?: string | null;
}) {
  return (
    isBuiltin(entry) ||
    (typeof entry.slug === "string" &&
      Object.hasOwn(BUILTIN_METADATA_KEYS, entry.slug))
  );
}

export function templateCatalogCardCode(entry: {
  source?: unknown;
  slug: string;
}) {
  return isLocalizedShippedTemplate(entry) ? null : entry.slug;
}

export function templateDisplayTitle(
  i18n: I18nLike,
  entry: { source?: unknown; slug?: string | null; title: string },
) {
  const resolved =
    !entry.slug || !isLocalizedShippedTemplate(entry)
      ? entry.title
      : (translateOrFallback(
          i18n,
          BUILTIN_METADATA_KEYS[entry.slug]?.title,
          entry.title,
        ) ?? entry.title);
  return formatTemplateDisplayTitle(resolved);
}

export function templateDisplayDescription(
  i18n: I18nLike,
  entry: {
    source?: unknown;
    slug?: string | null;
    description?: string | null;
  },
) {
  if (!entry.slug || !isLocalizedShippedTemplate(entry)) {
    return entry.description ?? null;
  }
  return translateOrFallback(
    i18n,
    BUILTIN_METADATA_KEYS[entry.slug]?.description,
    entry.description,
  );
}

export function templateDisplayTags(
  i18n: I18nLike,
  entry: { source?: unknown; slug?: string; tags: string[] },
) {
  if (!isLocalizedShippedTemplate(entry)) return entry.tags;
  return entry.tags.map((tag) => {
    const key = `admin.templates.tag.${tag}`;
    const translated = i18n.t(key);
    return translated && translated !== key ? translated : tag;
  });
}

export function templateDisplayLabel(
  i18n: I18nLike,
  entry: { source?: unknown; slug: string; title: string },
) {
  return `${templateDisplayTitle(i18n, entry)} (${entry.slug})`;
}

export function translateTemplateCategory(
  i18n: I18nLike,
  category: string | null | undefined,
) {
  if (!category) return "\u2014";
  if (category === "building-blocks") {
    return i18n.t("admin.templates.category.building-blocks");
  }
  const key = `admin.templates.category.${category}`;
  const translated = i18n.t(key);
  return translated && translated !== key ? translated : category;
}
