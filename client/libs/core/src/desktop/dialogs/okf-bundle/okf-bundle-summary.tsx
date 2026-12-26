// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

import { useI18n } from "@myoxus/i18n";
import * as UI from "@myoxus/ui-facade";
import { formatByteSize } from "@virgultum/core/primitives/utils";
import { useMemo } from "react";

import type { OkfBundleValidationFinding } from "./okf-bundle-client";

type Translator = ReturnType<typeof useI18n>;

/** Single count entry rendered inside `OkfBundleMetricStrip`. */
export type OkfBundleMetricItem = {
  id: string;
  label: string;
  value: number;
};

function resolveLocale(language: unknown): string | undefined {
  return typeof language === "string" && language.trim() ? language : undefined;
}

/**
 * Formats byte counts with readable spacing between number and unit
 * (e.g. `"442 B"`, `"1.5 KB"`), defaulting empty inputs to `"0 B"`.
 */
export function formatReadableByteSize(bytes: number): string {
  const formatted = formatByteSize(bytes);
  if (!formatted) return "0 B";
  return formatted.replace(/(\d)([A-Za-z]+)$/, "$1 $2");
}

/**
 * Localizes server-emitted OKF v0.3 conformance finding messages (`myoxus-okf`
 * `SPEC.md` §11.1 codes `E002`, `E004`–`E007`, `W101`–`W126`, `I201`,
 * `I203`–`I205`) while preserving dynamic identifiers (field names, dates,
 * broken link targets, unknown keys, or YAML parser details). Unknown future
 * codes fall back safely to the raw server `finding.message`.
 */
export function formatOkfValidationFindingMessage(
  t: Translator,
  finding: Pick<OkfBundleValidationFinding, "code" | "path" | "message">,
): string {
  const raw = finding.message.trim();
  const normalizedPath = finding.path.toLowerCase();

  switch (finding.code) {
    case "E002": {
      if (raw.includes("bundle root index.md is missing")) {
        return t["com.myoxus.okf-bundle.finding.e002-missing-root"]();
      }
      const unsupported = /unsupported okf_version `([^`]+)`/i.exec(raw);
      if (unsupported?.[1]) {
        return t["com.myoxus.okf-bundle.finding.e002-unsupported-version"]({
          version: unsupported[1],
        });
      }
      return t["com.myoxus.okf-bundle.finding.e002-missing-version"]();
    }
    case "E004":
      return t["com.myoxus.okf-bundle.finding.e004"]();
    case "E005": {
      const heading = /`## ([^`]+)`/.exec(raw);
      if (heading?.[1]) {
        return t["com.myoxus.okf-bundle.finding.e005"]({ heading: heading[1] });
      }
      return raw;
    }
    case "E006":
      return t["com.myoxus.okf-bundle.finding.e006"]();
    case "E007":
      return raw
        ? t["com.myoxus.okf-bundle.finding.e007"]({ detail: raw })
        : raw;
    case "W101": {
      if (raw.includes("missing YAML frontmatter")) {
        return t["com.myoxus.okf-bundle.finding.w101-missing-frontmatter"]();
      }
      const field = /missing non-empty `([^`]+)`/.exec(raw);
      if (field?.[1]) {
        return t["com.myoxus.okf-bundle.finding.w101-missing-field"]({
          field: field[1],
        });
      }
      return raw;
    }
    case "W102":
      return t["com.myoxus.okf-bundle.finding.w102"]();
    case "W103":
      return t["com.myoxus.okf-bundle.finding.w103"]();
    case "W104":
      return t["com.myoxus.okf-bundle.finding.w104"]();
    case "W105":
      return t["com.myoxus.okf-bundle.finding.w105"]();
    case "W106":
      return t["com.myoxus.okf-bundle.finding.w106"]();
    case "W107":
      return t["com.myoxus.okf-bundle.finding.w107"]();
    case "W108": {
      const footnoteId = /\[\^([^\]]+)\]/.exec(raw);
      if (footnoteId?.[1]) {
        return raw.includes("JSON")
          ? t["com.myoxus.okf-bundle.finding.w108-raw-json"]({
              id: footnoteId[1],
            })
          : t["com.myoxus.okf-bundle.finding.w108-unmatched"]({
              id: footnoteId[1],
            });
      }
      return raw;
    }
    case "W109": {
      const target = /broken relative link target `([^`]+)`/i.exec(raw);
      if (target?.[1]) {
        return t["com.myoxus.okf-bundle.finding.w109"]({ target: target[1] });
      }
      return raw;
    }
    case "W110": {
      const pathRef =
        /OKF path field `([^`]+)` references missing bundle path `([^`]+)`/i.exec(
          raw,
        );
      if (pathRef?.[1] && pathRef?.[2]) {
        return t["com.myoxus.okf-bundle.finding.w110"]({
          field: pathRef[1],
          target: pathRef[2],
        });
      }
      return raw;
    }
    case "W111":
      return t["com.myoxus.okf-bundle.finding.w111"]();
    case "W113": {
      const key = /unknown frontmatter key `([^`]+)`/i.exec(raw);
      if (key?.[1]) {
        return t["com.myoxus.okf-bundle.finding.w113"]({ key: key[1] });
      }
      return raw;
    }
    case "W114":
      return t["com.myoxus.okf-bundle.finding.w114"]();
    case "W115":
      return t["com.myoxus.okf-bundle.finding.w115"]();
    case "W116":
      return t["com.myoxus.okf-bundle.finding.w116"]();
    case "W117":
      return t["com.myoxus.okf-bundle.finding.w117"]();
    case "W118":
      return t["com.myoxus.okf-bundle.finding.w118"]();
    case "W119":
      return t["com.myoxus.okf-bundle.finding.w119"]();
    case "W120":
      return t["com.myoxus.okf-bundle.finding.w120"]();
    case "W121":
      return t["com.myoxus.okf-bundle.finding.w121"]();
    case "W122":
      return t["com.myoxus.okf-bundle.finding.w122"]();
    case "W123":
      return t["com.myoxus.okf-bundle.finding.w123"]();
    case "W124":
      return t["com.myoxus.okf-bundle.finding.w124"]();
    case "W125":
      return t["com.myoxus.okf-bundle.finding.w125"]();
    case "W126":
      return t["com.myoxus.okf-bundle.finding.w126"]();
    case "I201":
      return t["com.myoxus.okf-bundle.finding.i201"]();
    case "I203": {
      const date = /`stale_after` \(([^)]+)\)/.exec(raw);
      if (date?.[1]) {
        return t["com.myoxus.okf-bundle.finding.i203"]({ date: date[1] });
      }
      return raw;
    }
    case "I204":
      return t["com.myoxus.okf-bundle.finding.i204"]();
    case "I205":
      if (normalizedPath.endsWith("log.md") || raw.includes("log.md")) {
        return t["com.myoxus.okf-bundle.finding.i205-log"]();
      }
      return t["com.myoxus.okf-bundle.finding.i205-license"]();
    default:
      return raw;
  }
}

/**
 * Unframed metric summary strip meant to live inside a single bordered preview
 * `Card`, avoiding nested card-in-card chrome and avoiding `UI.StatGrid`
 * double-grid wrapping.
 */
export function OkfBundleMetricStrip({
  items,
  columns = 4,
}: {
  items: readonly OkfBundleMetricItem[];
  columns?: 2 | 4;
}) {
  const t = useI18n();
  const locale = resolveLocale(t.language);
  const numberFormat = useMemo(() => new Intl.NumberFormat(locale), [locale]);

  return (
    <UI.SimpleGrid cols={{ base: 2, sm: columns }} spacing="md">
      {items.map((item) => (
        <UI.Stack key={item.id} gap="2xs" miw={0}>
          <UI.MyoxusText typographySlot="caption" tone="secondary" truncate>
            {item.label}
          </UI.MyoxusText>
          <UI.MyoxusTitle order={4} typographySlot="card-title">
            {numberFormat.format(item.value)}
          </UI.MyoxusTitle>
        </UI.Stack>
      ))}
    </UI.SimpleGrid>
  );
}

/**
 * Semantic OKF v0.3 validation status badge shared across export and Mode (a)/(c)
 * import previews.
 *
 * Uses a concise severity-specific status label (`OKF v0.3 valid`,
 * `Errors (N)`, `Warnings (N)`, `Notes (N)`) so the badge scans cleanly without
 * duplicating the `OkfBundleFindingsAccordion` heading directly below it.
 * Evaluates the conservative maximum of `findingCount` and the reported
 * severity totals so an omitted or truncated findings list can never render
 * the green valid state when errors, warnings, or notes exist.
 */
export function OkfBundleValidationBadge({
  errorCount,
  warningCount,
  infoCount = 0,
  findingCount,
  testId,
}: {
  errorCount: number;
  warningCount: number;
  infoCount?: number;
  findingCount: number;
  testId?: string;
}) {
  const t = useI18n();
  const locale = resolveLocale(t.language);
  const numberFormat = useMemo(() => new Intl.NumberFormat(locale), [locale]);
  const effectiveCount = Math.max(
    findingCount,
    errorCount + warningCount + infoCount,
  );
  const tone =
    errorCount > 0
      ? "error"
      : warningCount > 0
        ? "warning"
        : effectiveCount > 0
          ? "info"
          : "success";

  const label =
    effectiveCount === 0
      ? t["com.myoxus.okf-bundle.validation.clean"]()
      : errorCount > 0
        ? t["com.myoxus.okf-bundle.validation.errors"]({
            count: numberFormat.format(errorCount),
          })
        : warningCount > 0
          ? t["com.myoxus.okf-bundle.validation.warnings"]({
              count: numberFormat.format(warningCount),
            })
          : t["com.myoxus.okf-bundle.validation.notes"]({
              count: numberFormat.format(effectiveCount),
            });

  return (
    <UI.Badge data-testid={testId} tone={tone}>
      {label}
    </UI.Badge>
  );
}

/**
 * Standalone contained accordion listing OKF v0.3 validation findings with
 * severity badges, monospace relative paths, and localized diagnostic copy.
 * Placed outside preview `Card` frames so edges align without double borders.
 */
export function OkfBundleFindingsAccordion({
  findings,
  itemValue,
  testId,
}: {
  findings: readonly OkfBundleValidationFinding[];
  itemValue: string;
  testId?: string;
}) {
  const t = useI18n();
  const locale = resolveLocale(t.language);
  const numberFormat = useMemo(() => new Intl.NumberFormat(locale), [locale]);
  if (findings.length === 0) return null;

  return (
    <UI.Accordion data-testid={testId} radius="md" variant="contained">
      <UI.AccordionItem value={itemValue}>
        <UI.AccordionControl>
          <UI.MyoxusText typographySlot="body-small">
            {t["com.myoxus.okf-bundle.validation.findings"]({
              count: numberFormat.format(findings.length),
            })}
          </UI.MyoxusText>
        </UI.AccordionControl>
        <UI.AccordionPanel>
          <UI.Stack gap="sm">
            {findings.map((finding, idx) => (
              <UI.Stack
                key={`${finding.code}-${finding.path}-${idx}`}
                gap="2xs"
                miw={0}
              >
                <UI.Group gap="xs" align="center" wrap="wrap">
                  <UI.Badge
                    tone={
                      finding.severity === "error"
                        ? "error"
                        : finding.severity === "warning"
                          ? "warning"
                          : "info"
                    }
                  >
                    {finding.code}
                  </UI.Badge>
                  {finding.path ? (
                    <UI.MonoText>
                      {finding.path}
                      {finding.line ? `:${finding.line}` : ""}
                    </UI.MonoText>
                  ) : null}
                </UI.Group>
                <UI.MyoxusText typographySlot="body-small" tone="secondary">
                  {formatOkfValidationFindingMessage(t, finding)}
                </UI.MyoxusText>
              </UI.Stack>
            ))}
          </UI.Stack>
        </UI.AccordionPanel>
      </UI.AccordionItem>
    </UI.Accordion>
  );
}
