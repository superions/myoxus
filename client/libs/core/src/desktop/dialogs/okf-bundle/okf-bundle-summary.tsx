// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

import { useI18n } from "@myoxus/i18n";
import * as UI from "@myoxus/ui-facade";
import { formatByteSize } from "@virgultum/core/primitives/utils";
import { useMemo } from "react";

import type { OkfBundleValidationFinding } from "./okf-bundle-client";

/** Single count entry rendered inside `OkfBundleMetricStrip`. */
export type OkfBundleMetricItem = {
  id: string;
  label: string;
  value: number;
};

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
 * Unframed 4-column summary strip meant to live inside a single bordered
 * preview `Card`, avoiding nested card-in-card chrome and avoiding `UI.StatGrid`
 * double-grid wrapping.
 */
export function OkfBundleMetricStrip({
  items,
}: {
  items: readonly OkfBundleMetricItem[];
}) {
  const t = useI18n();
  const numberFormat = useMemo(
    () => new Intl.NumberFormat(t.language),
    [t.language],
  );

  return (
    <UI.SimpleGrid cols={{ base: 2, sm: 4 }} spacing="md">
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
 * Uses the conservative maximum of `findingCount` and the reported severity
 * totals so an omitted or truncated findings list with non-zero errors,
 * warnings, or info counts can never render the green "OKF v0.3 valid" state.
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
  const numberFormat = useMemo(
    () => new Intl.NumberFormat(t.language),
    [t.language],
  );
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

  return (
    <UI.Badge data-testid={testId} tone={tone}>
      {effectiveCount === 0
        ? t["com.myoxus.okf-bundle.validation.clean"]()
        : t["com.myoxus.okf-bundle.validation.findings"]({
            count: numberFormat.format(effectiveCount),
          })}
    </UI.Badge>
  );
}

/**
 * Standalone contained accordion listing OKF v0.3 validation findings with
 * severity badges, monospace relative paths, and wrapped diagnostic copy.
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
  const numberFormat = useMemo(
    () => new Intl.NumberFormat(t.language),
    [t.language],
  );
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
                  {finding.message}
                </UI.MyoxusText>
              </UI.Stack>
            ))}
          </UI.Stack>
        </UI.AccordionPanel>
      </UI.AccordionItem>
    </UI.Accordion>
  );
}
