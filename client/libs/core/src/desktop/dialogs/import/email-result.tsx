// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

import { useI18n } from "@myoxus/i18n";
import { AttachmentIcon } from "@myoxus/icons/react";
import {
  Badge,
  Box,
  Button,
  DialogFooterActions,
  Group,
  MyoxusText,
  Notice,
  Paper,
  Scrollable,
  Stack,
  notify,
} from "@myoxus/ui-facade";

import { emailFileFormatBadge } from "../../../editor/attachment-viewer/attachment-actions";
import type {
  EmailImportErrorReason,
  EmailImportOutcome,
} from "../../../modules/doc/services/docs";
import { ConversionDiagnostics } from "../../../modules/file-export/conversion-diagnostics";

export type EmailImportComplete = Extract<
  EmailImportOutcome,
  { status: "complete" }
>;

/**
 * Maps typed server/client e-mail import failure reasons to localized user copy.
 */
export function formatEmailImportErrorMessage(
  t: ReturnType<typeof useI18n>,
  reason: EmailImportErrorReason,
): string {
  switch (reason) {
    case "format":
      return t["com.myoxus.import.email.format"]();
    case "empty":
      return t["com.myoxus.import.email.empty"]();
    case "size":
      return t["com.myoxus.import.text-doc.size"]();
    case "mime_policy":
      return t["com.myoxus.import.text-doc.policy"]();
    case "quota":
      return t["com.myoxus.import.email.quota"]();
    case "permission":
      return t["com.myoxus.import.text-doc.permission"]();
    case "unavailable":
      return t["com.myoxus.import.email.unavailable"]();
    case "invalid_folder":
      return t["com.myoxus.import.email.invalid-folder"]();
    case "unreadable":
      return t["com.myoxus.import.email.unreadable"]();
    case "unknown":
      return t["com.myoxus.import.text-doc.unknown"]();
  }
}

/**
 * Emits a concise import completion toast for dropdown/menu e-mail imports,
 * surfacing MIME-policy skipped attachment counts, blocked remote images, and
 * optional navigation actions when the user moved away or sync is incomplete.
 */
export function notifyEmailImportResult(
  t: ReturnType<typeof useI18n>,
  result: EmailImportComplete,
  options?: {
    readonly onOpen?: () => void;
    readonly onInspect?: () => void;
  },
): void {
  const details: string[] = [];
  if (result.attachmentsSkipped > 0) {
    details.push(
      t["com.myoxus.import.email.attachments-skipped"]({
        count: new Intl.NumberFormat(t.language).format(
          result.attachmentsSkipped,
        ),
      }),
    );
  }
  if (result.remoteImagesBlocked) {
    details.push(t["com.myoxus.email.preview.remote-images-blocked"]());
  }
  if (!result.ready) {
    details.push(t["com.myoxus.import.text-doc.sync"]());
  }

  const actions =
    !result.ready && options?.onInspect
      ? [
          {
            label: t["All content"](),
            onClick: options.onInspect,
          },
        ]
      : result.ready && options?.onOpen
        ? [
            {
              label: t["com.myoxus.database.document_link.open"](),
              onClick: options.onOpen,
            },
          ]
        : undefined;

  if (
    !result.ready ||
    result.attachmentsSkipped > 0 ||
    result.warnings.length > 0
  ) {
    const limited = result.attachmentsSkipped > 0 || result.warnings.length > 0;
    notify.warning({
      title: limited
        ? t["com.myoxus.conversion.limited"]()
        : t["com.myoxus.import.status.success.title"](),
      message:
        details.join(" ") ||
        (limited
          ? t["com.myoxus.conversion.best-effort"]()
          : t["com.myoxus.import.status.success.message"]()),
      ...(actions ? { actions } : {}),
    });
    return;
  }

  notify.success({
    title: t["com.myoxus.import.status.success.title"](),
    message:
      details.join(" ") || t["com.myoxus.import.status.success.message"](),
    ...(actions ? { actions } : {}),
  });
}

/**
 * ImportDialog completion view for `.eml` / `.msg` e-mail imports, rendering
 * imported/skipped attachment diagnostics, blocked remote-image privacy notice,
 * and Open / Complete actions strictly through `@myoxus/ui-facade`.
 */
export function EmailImportStatus({
  result,
  onOpen,
  onInspect,
  onComplete,
}: {
  readonly result: EmailImportComplete;
  readonly onOpen: () => void;
  readonly onInspect: () => void;
  readonly onComplete: () => void;
}) {
  const t = useI18n();
  const formatBadge = emailFileFormatBadge(result.filename);
  const hasWarnings =
    result.attachmentsSkipped > 0 || result.warnings.length > 0;
  const hasNoticeBody =
    result.attachmentsImported > 0 ||
    result.attachmentsSkipped > 0 ||
    result.warnings.length > 0;
  const formatCount = (value: number) =>
    new Intl.NumberFormat(t.language).format(value);

  return (
    <Stack
      gap="sm"
      data-testid="email-import-result"
      role="status"
      aria-live="polite"
      miw={0}
    >
      <Group justify="space-between" wrap="nowrap" gap="sm" miw={0}>
        <MyoxusText
          typographySlot="card-title"
          truncate
          title={result.title}
          minWidth={0}
        >
          {result.title}
        </MyoxusText>
        {formatBadge ? <Badge fixed>{formatBadge}</Badge> : null}
      </Group>

      <Notice
        tone={hasWarnings ? "warning" : "success"}
        title={
          hasWarnings
            ? t["com.myoxus.conversion.limited"]()
            : t["com.myoxus.import.status.success.title"]()
        }
      >
        {hasNoticeBody ? (
          <Stack gap="xs" miw={0}>
            {result.attachmentsImported > 0 ? (
              <MyoxusText typographySlot="body-small">
                {t["com.myoxus.import.email.attachments-imported"]({
                  count: formatCount(result.attachmentsImported),
                })}
              </MyoxusText>
            ) : null}

            {result.attachmentsSkipped > 0 ? (
              <Stack
                gap="xs"
                data-testid="email-import-skipped-attachments"
                miw={0}
              >
                <MyoxusText typographySlot="body-small">
                  {t["com.myoxus.import.email.attachments-skipped"]({
                    count: formatCount(result.attachmentsSkipped),
                  })}
                </MyoxusText>
                {result.skippedAttachments.length > 0 ? (
                  <Scrollable.Viewport
                    autosize
                    maxHeight="32vh"
                    offsetScrollbars="present"
                    scrollbars="y"
                  >
                    <Stack gap="xs" miw={0} style={{ contain: "inline-size" }}>
                      {result.skippedAttachments.map((att, index) => (
                        <Paper
                          key={`skipped-${index}-${att.filename}`}
                          withBorder
                          p="xs"
                        >
                          <Group
                            justify="space-between"
                            align="center"
                            wrap="wrap"
                            gap="xs"
                            miw={0}
                          >
                            <Group
                              gap="xs"
                              wrap="nowrap"
                              miw={0}
                              style={{ flex: "1 1 auto" }}
                            >
                              <Box
                                component="span"
                                style={{
                                  flexShrink: 0,
                                  display: "inline-flex",
                                }}
                              >
                                <AttachmentIcon />
                              </Box>
                              <MyoxusText
                                typographySlot="body-small"
                                truncate
                                title={att.filename}
                                minWidth={0}
                              >
                                {att.filename}
                              </MyoxusText>
                            </Group>
                            {att.mime ? (
                              <Badge truncate title={att.mime}>
                                {att.mime}
                              </Badge>
                            ) : null}
                          </Group>
                        </Paper>
                      ))}
                    </Stack>
                  </Scrollable.Viewport>
                ) : null}
              </Stack>
            ) : null}

            {result.warnings.length > 0 ? (
              <ConversionDiagnostics warnings={[...result.warnings]} />
            ) : null}
          </Stack>
        ) : undefined}
      </Notice>

      {result.remoteImagesBlocked ? (
        <Notice tone="info" data-testid="email-import-remote-images-blocked">
          {t["com.myoxus.email.preview.remote-images-blocked"]()}
        </Notice>
      ) : null}

      {!result.ready ? (
        <MyoxusText typographySlot="body-small" tone="secondary">
          {t["com.myoxus.import.text-doc.sync"]()}
        </MyoxusText>
      ) : null}

      <DialogFooterActions>
        <Button variant="secondary" onClick={onComplete}>
          {t["Complete"]()}
        </Button>
        <Button variant="primary" onClick={result.ready ? onOpen : onInspect}>
          {result.ready
            ? t["com.myoxus.database.document_link.open"]()
            : t["All content"]()}
        </Button>
      </DialogFooterActions>
    </Stack>
  );
}
