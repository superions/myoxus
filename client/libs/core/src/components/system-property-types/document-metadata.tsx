import { useRegionalPreferences } from "@myoxus/core/components/hooks/myoxus/use-user-preferences";
import { useI18n } from "@myoxus/i18n";
import { useLiveData, useService, useServiceOptional } from "@myoxus/infra";
import {
  MenuItem,
  MenuScrollableSection,
  MyoxusText,
  PlaceholderText,
} from "@myoxus/ui-facade";
import { useCallback, useEffect, useMemo, useRef, useState } from "react";

import type { FilterParams } from "../../modules/collection-rules";
import {
  DocumentMetadataCacheService,
  type DocumentMetadataIndexLookups,
} from "../../modules/document-metadata/services/document-metadata-cache";
import type { CanonicalMetadataKey } from "../../modules/document-metadata/types";
import {
  displayValueForMetadataField,
  metadataLookupHydrated,
  metadataIndexDisplayValue,
  documentMetadataGroupLabel,
  type DocumentMetadataIndexDisplayMessages,
} from "../../modules/document-metadata/utils";
import { WorkspaceService } from "../../modules/workspace";
import { PlainTextDocGroupHeader } from "../explorer/pages-view/explorer-doc-item";
import { StackProperty } from "../explorer/pages-view/explorer-doc-item";
import type { GroupHeaderProps } from "../explorer/pages-view/explorer-model";
import { FilterValueMenu } from "../filter";
import { TextFilterValue } from "../workspace-property-types";

function displayMessages(
  t: ReturnType<typeof useI18n>,
): DocumentMetadataIndexDisplayMessages {
  return {
    loading: t["com.myoxus.document-metadata.loading"](),
    notSet: t["com.myoxus.document-metadata.value.not-set"](),
    unversionedChanges:
      t["com.myoxus.document-metadata.value.unversioned-changes"](),
    version: t["com.myoxus.document-metadata.field.version"](),
    changedSuffix: t["com.myoxus.document-metadata.value.changed"](),
  };
}

function DocumentMetadataInlineProperty({
  docId,
  metadataKey,
}: {
  docId: string;
  metadataKey: CanonicalMetadataKey;
}) {
  const t = useI18n();
  const regionalPreferences = useRegionalPreferences();
  const cacheService = useService(DocumentMetadataCacheService);
  const listModelOverrides = useLiveData(
    cacheService.watchListModelOverrides(),
  );
  const indexRows = useLiveData(cacheService.watchIndexRows());
  const lookups = useLiveData(cacheService.watchIndexLookups());
  const messages = displayMessages(t);
  const lookupHydrated = metadataLookupHydrated(metadataKey, lookups);
  const acknowledgedWrite = listModelOverrides.size
    ? cacheService.getListModelOverride(docId)
    : null;
  const indexRow = cacheService.getIndexRowByExternalId(docId);

  useEffect(() => {
    const tasks: Array<Promise<unknown>> = [];
    if (indexRows.length === 0) tasks.push(cacheService.hydrateIndex());
    if (!lookupHydrated) tasks.push(cacheService.hydrateIndexLookups());
    if (tasks.length) {
      Promise.all(tasks).catch((error) => {
        console.warn("[document-metadata] doc-list index hydration failed", {
          docId,
          metadataKey,
          error,
        });
      });
    }
  }, [cacheService, docId, indexRows.length, lookupHydrated, metadataKey]);

  const label = acknowledgedWrite
    ? displayValueForMetadataField(
        acknowledgedWrite,
        metadataKey,
        undefined,
        regionalPreferences,
      )
    : (indexRow &&
        metadataIndexDisplayValue(
          indexRow,
          metadataKey,
          lookups,
          messages,
          regionalPreferences,
        )) ||
      "-";

  return <StackProperty icon={null}>{label}</StackProperty>;
}

export const DocumentStatusDocListProperty = ({
  doc,
}: {
  doc: { id: string };
}) => <DocumentMetadataInlineProperty docId={doc.id} metadataKey="status" />;

export const DocumentTypeDocListProperty = ({
  doc,
}: {
  doc: { id: string };
}) => (
  <DocumentMetadataInlineProperty docId={doc.id} metadataKey="documentType" />
);

export const DocumentVersionDocListProperty = ({
  doc,
}: {
  doc: { id: string };
}) => <DocumentMetadataInlineProperty docId={doc.id} metadataKey="version" />;

export const DocumentClassificationDocListProperty = ({
  doc,
}: {
  doc: { id: string };
}) => (
  <DocumentMetadataInlineProperty docId={doc.id} metadataKey="classification" />
);

export const DocumentResponsibleDocListProperty = ({
  doc,
}: {
  doc: { id: string };
}) => (
  <DocumentMetadataInlineProperty docId={doc.id} metadataKey="responsible" />
);

export const DocumentReviewDueAtDocListProperty = ({
  doc,
}: {
  doc: { id: string };
}) => (
  <DocumentMetadataInlineProperty docId={doc.id} metadataKey="reviewDueAt" />
);

export const DocumentValidUntilDocListProperty = ({
  doc,
}: {
  doc: { id: string };
}) => (
  <DocumentMetadataInlineProperty docId={doc.id} metadataKey="validUntil" />
);

function DocumentMetadataGroupHeader({
  groupId,
  docCount,
  metadataKey,
}: GroupHeaderProps & { metadataKey: CanonicalMetadataKey }) {
  const t = useI18n();
  const regionalPreferences = useRegionalPreferences();
  const cacheService = useService(DocumentMetadataCacheService);
  const lookups = useLiveData(cacheService.watchIndexLookups());
  const messages = displayMessages(t);
  const lookupHydrated = metadataLookupHydrated(metadataKey, lookups);
  useEffect(() => {
    if (!lookupHydrated) {
      cacheService.hydrateIndexLookups().catch((error) => {
        console.warn("[document-metadata] group lookup hydration failed", {
          metadataKey,
          error,
        });
      });
    }
  }, [cacheService, lookupHydrated, metadataKey]);

  return (
    <PlainTextDocGroupHeader
      docCount={docCount}
      groupId={documentMetadataGroupLabel(
        groupId,
        metadataKey,
        lookups,
        messages,
        regionalPreferences,
      )}
    />
  );
}

export const DocumentStatusGroupHeader = (props: GroupHeaderProps) => (
  <DocumentMetadataGroupHeader {...props} metadataKey="status" />
);

export const DocumentTypeGroupHeader = (props: GroupHeaderProps) => (
  <DocumentMetadataGroupHeader {...props} metadataKey="documentType" />
);

export const DocumentVersionGroupHeader = (props: GroupHeaderProps) => (
  <DocumentMetadataGroupHeader {...props} metadataKey="version" />
);

export const DocumentClassificationGroupHeader = (props: GroupHeaderProps) => (
  <DocumentMetadataGroupHeader {...props} metadataKey="classification" />
);

export const DocumentReviewDueAtGroupHeader = (props: GroupHeaderProps) => (
  <DocumentMetadataGroupHeader {...props} metadataKey="reviewDueAt" />
);

export const DocumentValidUntilGroupHeader = (props: GroupHeaderProps) => (
  <DocumentMetadataGroupHeader {...props} metadataKey="validUntil" />
);

type LookupBackedMetadataKey = "status" | "documentType" | "classification";

function isLookupBackedMetadataKey(
  key: string,
): key is LookupBackedMetadataKey {
  return key === "status" || key === "documentType" || key === "classification";
}

function resolveLookupLabelMap(
  key: LookupBackedMetadataKey,
  lookups: DocumentMetadataIndexLookups,
): Record<string, string> {
  if (key === "documentType") return lookups.documentTypeLabels;
  if (key === "status") return lookups.statusLabels;
  return lookups.classificationLabels;
}

/**
 * Lookup-backed filter value picker for UUID-keyed document metadata fields
 * (`documentType`, `status`, `classification`) so users pick human-readable
 * labels (such as `E-Mail`) while storing the authoritative definition UUID.
 */
function DocumentMetadataLookupFilterValue({
  cacheService,
  filter,
  isDraft,
  metadataKey,
  onChange,
  onDraftCompleted,
}: {
  cacheService: DocumentMetadataCacheService;
  filter: FilterParams;
  isDraft?: boolean;
  metadataKey: LookupBackedMetadataKey;
  onChange?: (filter: FilterParams) => void;
  onDraftCompleted?: () => void;
}) {
  const t = useI18n();
  const lookups = useLiveData(cacheService.watchIndexLookups());
  const lookupHydrated = metadataLookupHydrated(metadataKey, lookups);
  const [hydrationFailed, setHydrationFailed] = useState(false);
  const skipValue =
    filter.method === "is-empty" || filter.method === "is-not-empty";
  const onDraftCompletedRef = useRef(onDraftCompleted);
  onDraftCompletedRef.current = onDraftCompleted;
  const mountedRef = useRef(true);

  useEffect(() => {
    mountedRef.current = true;
    return () => {
      mountedRef.current = false;
    };
  }, []);

  const hydrateLookups = useCallback(() => {
    if (lookupHydrated) return;
    setHydrationFailed(false);
    cacheService.hydrateIndexLookups().catch((error) => {
      console.warn("[document-metadata] filter lookup hydration failed", {
        metadataKey,
        error,
      });
      if (mountedRef.current) {
        setHydrationFailed(true);
      }
    });
  }, [cacheService, lookupHydrated, metadataKey]);

  useEffect(() => {
    if (lookupHydrated) {
      setHydrationFailed(false);
      return;
    }
    hydrateLookups();
  }, [hydrateLookups, lookupHydrated]);

  useEffect(() => {
    if (isDraft && skipValue) {
      onDraftCompletedRef.current?.();
    }
  }, [isDraft, skipValue]);

  const labelMap = resolveLookupLabelMap(metadataKey, lookups);
  const options = useMemo(
    () =>
      Object.entries(labelMap).sort(([, left], [, right]) =>
        left.localeCompare(right),
      ),
    [labelMap],
  );

  if (skipValue) {
    return null;
  }

  const isLoading = !lookupHydrated && !hydrationFailed;
  const selectedLabel = filter.value
    ? Object.hasOwn(labelMap, filter.value)
      ? labelMap[filter.value]
      : isLoading
        ? t["com.myoxus.document-metadata.loading"]()
        : filter.value
    : null;

  return (
    <FilterValueMenu
      isDraft={isDraft}
      onDraftCompleted={onDraftCompleted}
      rootOptions={{
        onOpen: () => {
          if (!lookupHydrated) hydrateLookups();
        },
      }}
      items={
        options.length > 0 ? (
          <MenuScrollableSection maxHeight="22rem">
            {options.map(([id, label]) => (
              <MenuItem
                key={id}
                onClick={() => onChange?.({ ...filter, value: id })}
                selected={filter.value === id}
              >
                {label}
              </MenuItem>
            ))}
            {isLoading ? (
              <MenuItem disabled>
                {t["com.myoxus.document-metadata.loading"]()}
              </MenuItem>
            ) : null}
          </MenuScrollableSection>
        ) : (
          <MenuItem disabled>
            {isLoading
              ? t["com.myoxus.document-metadata.loading"]()
              : t["com.myoxus.filter.empty"]()}
          </MenuItem>
        )
      }
    >
      {selectedLabel ? (
        <MyoxusText component="span" typographySlot="nav">
          {selectedLabel}
        </MyoxusText>
      ) : (
        <PlaceholderText>{t["com.myoxus.filter.empty"]()}</PlaceholderText>
      )}
    </FilterValueMenu>
  );
}

export function DocumentMetadataFilterValue({
  filter,
  isDraft,
  onDraftCompleted,
  onChange,
}: {
  filter: FilterParams;
  isDraft?: boolean;
  onDraftCompleted?: () => void;
  onChange?: (filter: FilterParams) => void;
}) {
  const cacheService = useServiceOptional(DocumentMetadataCacheService);
  const workspaceService = useServiceOptional(WorkspaceService);
  const isLocalWorkspace = workspaceService?.workspace.flavour === "local";
  if (
    cacheService &&
    !isLocalWorkspace &&
    isLookupBackedMetadataKey(filter.key)
  ) {
    return (
      <DocumentMetadataLookupFilterValue
        cacheService={cacheService}
        filter={filter}
        isDraft={isDraft}
        metadataKey={filter.key}
        onChange={onChange}
        onDraftCompleted={onDraftCompleted}
      />
    );
  }
  return (
    <TextFilterValue
      filter={filter}
      isDraft={isDraft}
      onDraftCompleted={onDraftCompleted}
      onChange={onChange}
    />
  );
}
