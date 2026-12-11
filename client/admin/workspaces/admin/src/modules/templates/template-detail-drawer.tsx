/** Catalog metadata is read-only; document revisions are imported as files. */
import { RevisionStateType } from "@myoxus/graphql";
import { useI18n } from "@myoxus/i18n";
import { Check, Copy } from "@myoxus/icons/react";
import {
  Button,
  Card,
  CopyButton,
  Drawer,
  Group,
  IconButton,
  MediaPreviewFrame,
  MediaPreviewImage,
  MonoText,
  SettingsDefinitionItem,
  SettingsDefinitionList,
  SettingsListItemMeta,
  SettingsNotice,
  SettingsSkeleton,
  SettingsStatusText,
  SimpleGrid,
  Stack,
  Title,
} from "@myoxus/ui-facade";
import { type RefObject, useCallback, useEffect, useState } from "react";

import { formatAdminDateTime } from "../../utils/locale-format";
import { useTemplateRevisionsQuery } from "./api";
import {
  presentationAspectRatioLabel,
  presentationLayoutRoleLabel,
  TemplateKindBadge,
  type TemplateSource,
  TemplateSourceBadge,
  type TemplateStatus,
  TemplateStatusBadge,
} from "./badges";
import {
  adaptRevisions,
  type CatalogEntryViewModel,
  cssAspectRatioForPresentation,
  isPresentationCatalogEntry,
} from "./format-adapters";
import {
  templateDisplayDescription,
  templateDisplayTags,
  templateDisplayTitle,
  translateTemplateCategory,
} from "./localized-builtins";

// ---------------------------------------------------------------------------
// Props
// ---------------------------------------------------------------------------

interface TemplateDetailDrawerProps {
  entry: CatalogEntryViewModel | null;
  open: boolean;
  onOpenChange: (open: boolean) => void;
  returnFocusRef?: RefObject<HTMLElement | null>;
}

// ---------------------------------------------------------------------------
// Read-only field helper
// ---------------------------------------------------------------------------

function ReadOnlyField({
  label,
  value,
}: {
  label: string;
  value: string | number | null | undefined;
}) {
  return (
    <SettingsDefinitionItem label={label}>
      {value === null || value === undefined || value === "" ? "—" : value}
    </SettingsDefinitionItem>
  );
}

function PresentationPreviewSection({
  templateId,
  title,
}: {
  templateId: string;
  title: string;
}) {
  const i18n = useI18n();
  const [failedUrls, setFailedUrls] = useState<Set<string>>(() => new Set());
  useEffect(() => {
    setFailedUrls(new Set());
  }, [templateId]);
  const markFailed = useCallback((url: string) => {
    setFailedUrls((prev) => {
      if (prev.has(url)) return prev;
      const next = new Set(prev);
      next.add(url);
      return next;
    });
  }, []);
  const { revisions, isLoading, error, mutate } = useTemplateRevisionsQuery(
    templateId,
    {
      skip: 0,
      take: 20,
    },
  );
  if (error) {
    return (
      <SettingsNotice
        tone="error"
        title={i18n.t("com.myoxus.settings.common.load-error")}
      >
        <Stack>
          {error.message}
          <Group>
            <Button
              onClick={() => void mutate?.(undefined, { throwOnError: false })}
              disabled={isLoading}
            >
              {i18n.t("admin.error.retry")}
            </Button>
          </Group>
        </Stack>
      </SettingsNotice>
    );
  }
  if (isLoading && revisions.length === 0) {
    return <SettingsSkeleton />;
  }
  const adapted = adaptRevisions(revisions);
  const presentation =
    adapted.find(
      (rev) => rev.state === RevisionStateType.Published && rev.presentation,
    )?.presentation ?? adapted.find((rev) => rev.presentation)?.presentation;
  if (!presentation) {
    return null;
  }
  const aspectRatio = cssAspectRatioForPresentation(
    presentation.aspectRatio,
    presentation.slideSize,
  );

  return (
    <Stack data-testid="template-detail-presentation-preview">
      <Title order={3}>
        {i18n.t("admin.templates.presentation.preview-cover")}
      </Title>
      <MediaPreviewFrame aspectRatio={aspectRatio} fit="contain">
        {failedUrls.has(presentation.coverUrl) ? (
          <SettingsStatusText>{title}</SettingsStatusText>
        ) : (
          <MediaPreviewImage
            src={presentation.coverUrl}
            alt={title}
            fit="contain"
            onError={() => markFailed(presentation.coverUrl)}
          />
        )}
      </MediaPreviewFrame>
      {presentation.aspectRatio && (
        <SettingsDefinitionList>
          <ReadOnlyField
            label={i18n.t("admin.templates.presentation.aspect-ratio")}
            value={presentationAspectRatioLabel(i18n, presentation.aspectRatio)}
          />
        </SettingsDefinitionList>
      )}
      {presentation.layouts.length > 0 && (
        <Stack gap="xs">
          <Title order={3}>
            {i18n.t("admin.templates.presentation.layouts-title", {
              count: presentation.layouts.length,
            })}
          </Title>
          <SimpleGrid cols={2}>
            {presentation.layouts.map((layout) => (
              <Card
                key={layout.id}
                withBorder
                padding="sm"
                data-testid={`template-detail-layout-${layout.id}`}
              >
                <Stack gap="xs">
                  <MediaPreviewFrame aspectRatio={aspectRatio} fit="contain">
                    {failedUrls.has(layout.previewUrl) ? (
                      <SettingsStatusText>{layout.title}</SettingsStatusText>
                    ) : (
                      <MediaPreviewImage
                        src={layout.previewUrl}
                        alt={layout.title}
                        fit="contain"
                        onError={() => markFailed(layout.previewUrl)}
                      />
                    )}
                  </MediaPreviewFrame>
                  <Group justify="space-between" wrap="nowrap">
                    <SettingsStatusText>{layout.title}</SettingsStatusText>
                    <SettingsListItemMeta>
                      {presentationLayoutRoleLabel(i18n, layout.role)}
                    </SettingsListItemMeta>
                  </Group>
                </Stack>
              </Card>
            ))}
          </SimpleGrid>
        </Stack>
      )}
    </Stack>
  );
}

// ---------------------------------------------------------------------------
// Component
// ---------------------------------------------------------------------------

export function TemplateDetailDrawer({
  entry,
  open,
  onOpenChange,
  returnFocusRef,
}: TemplateDetailDrawerProps) {
  const i18n = useI18n();
  if (!entry) return null;
  const isBuiltin = entry.source === "Builtin";
  const isPresentation = isPresentationCatalogEntry(entry);

  const displayTitle = templateDisplayTitle(i18n, entry);
  const displayDescription = templateDisplayDescription(i18n, entry);
  const displayTags = templateDisplayTags(i18n, entry);

  return (
    <Drawer
      returnFocusRef={returnFocusRef}
      open={open}
      onOpenChange={onOpenChange}
      title={
        <Group align="center" wrap="wrap">
          {displayTitle}
          {isPresentation ? <TemplateKindBadge kind="presentation" /> : null}
          <TemplateSourceBadge source={entry.source as TemplateSource} />
        </Group>
      }
      description={<MonoText>{entry.slug}</MonoText>}
      size={480}
    >
      <Stack>
        {isBuiltin && (
          <SettingsNotice
            role="status"
            tone="info"
            data-myoxus-ui-role="template-builtin-notice"
          >
            {i18n.t("admin.templates.builtin-readonly-banner")}
          </SettingsNotice>
        )}

        <SettingsDefinitionList>
          <SettingsDefinitionItem
            mono
            label={i18n.t("admin.templates.catalog.col.slug")}
          >
            {entry.slug}
            <CopyButton value={entry.slug} timeout={2000}>
              {({ copied, copy }) => (
                <IconButton
                  data-testid="template-copy-slug"
                  tooltip={
                    copied
                      ? i18n.t("admin.actions.copied")
                      : i18n.t("admin.actions.copy")
                  }
                  onClick={copy}
                >
                  {copied ? (
                    <Check aria-hidden="true" />
                  ) : (
                    <Copy aria-hidden="true" />
                  )}
                </IconButton>
              )}
            </CopyButton>
          </SettingsDefinitionItem>
          <ReadOnlyField
            label={i18n.t("admin.templates.catalog.col.title")}
            value={displayTitle}
          />
          {displayDescription && (
            <ReadOnlyField
              label={i18n.t("admin.templates.detail.field.description")}
              value={displayDescription}
            />
          )}
          <ReadOnlyField
            label={i18n.t("admin.templates.catalog.col.category")}
            value={translateTemplateCategory(i18n, entry.category)}
          />
          <ReadOnlyField
            label={i18n.t("admin.templates.catalog.col.tags")}
            value={displayTags.length > 0 ? displayTags.join(", ") : null}
          />
          <SettingsDefinitionItem label={i18n.t("admin.common.status")}>
            <TemplateStatusBadge
              status={entry.status as unknown as TemplateStatus}
            />
          </SettingsDefinitionItem>
          <ReadOnlyField
            label={i18n.t("admin.templates.detail.field.min-client-version")}
            value={entry.minClientVersion || null}
          />
          <ReadOnlyField
            label={i18n.t("admin.templates.detail.field.created")}
            value={formatAdminDateTime(i18n.language, entry.createdAt)}
          />
          <ReadOnlyField
            label={i18n.t("admin.templates.detail.field.updated")}
            value={formatAdminDateTime(i18n.language, entry.updatedAt)}
          />
        </SettingsDefinitionList>

        {open && isPresentation && (
          <PresentationPreviewSection
            templateId={entry.id}
            title={displayTitle}
          />
        )}
      </Stack>
    </Drawer>
  );
}
