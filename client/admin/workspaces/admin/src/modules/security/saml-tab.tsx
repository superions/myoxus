// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later
/**
 * Admin Security SAML 2.0 Service Provider configuration and diagnostics tab.
 *
 * Composes Mantine strictly through `@myoxus/ui-facade`, preserves unsaved
 * drafts across tab switches and background config revalidation
 * (`LRN-20261002-RETAINED-FORM`), surfaces server-side readback conflicts
 * without discarding edits (`LRN-20261003-CONFLICT-READBACK`), and never
 * renders or resubmits masked SP private keys (`LRN-20261023-SERVICE-CREDENTIALS`).
 */
import { UserFriendlyError } from "@myoxus/error";
import {
  adminConfigValuesQuery,
  adminImportSamlIdpMetadataMutation,
  type AdminTestSamlProviderMutation,
  adminTestSamlProviderMutation,
  adminUpdateConfigMutation,
} from "@myoxus/graphql";
import { useI18n } from "@myoxus/i18n";
import {
  CheckIcon,
  CopyIcon,
  DownloadIcon,
  Trash2Icon,
} from "@myoxus/icons/react";
import {
  Badge,
  Button,
  Checkbox,
  downloadBlob,
  ErrorMessage,
  Group,
  Input,
  notify,
  Select,
  SettingsDefinitionItem,
  SettingsDefinitionList,
  SettingsField,
  SettingsHeadingGroup,
  SettingsNotice,
  SettingsSection,
  SettingsSectionDescription,
  SettingsSectionHeading,
  SimpleGrid,
  Stack,
  Table,
  TableBody,
  TableCell,
  TableHead,
  TableHeader,
  TableRow,
  TableScrollContainer,
  Text,
  Textarea,
  UploadTarget,
} from "@myoxus/ui-facade";
import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { mutate } from "swr";

import { OuPicker } from "../../components/domain-pickers/ou-picker";
import { useMutation } from "../../use-mutation";
import { useRevalidateServerConfig } from "../common";
import { useOrganizationUnitsQuery } from "../organization/api";
import type { AppConfig } from "../settings/config";
import { getByPath } from "../settings/utils";
import {
  oidcUnitLabels,
  type OidcGroupMappingRuleConfig,
  type OidcMissingGroupsPolicy,
  type OidcRole,
  type OidcUnknownGroupsPolicy,
  ROLE_OPTIONS,
} from "./oidc-config";
import {
  buildSamlDiagnosticCandidate,
  isSamlDraftDirty,
  normalizeSamlConfig,
  SAML_NAME_ID_FORMAT_OPTIONS,
  type SamlConfigDraft,
  samlDraftSignature,
  serializeSamlConfigUpdates,
  validateSamlMappingRule,
} from "./saml-config";

export interface SamlSettingsTabProps {
  appConfig: AppConfig;
  onDirtyChange?: (dirty: boolean) => void;
}

function formatRoleLabel(
  i18n: ReturnType<typeof useI18n>,
  role: OidcRole,
): string {
  switch (role) {
    case "manager":
      return i18n.t("admin.security.oauth.role-manager");
    case "reader":
      return i18n.t("admin.security.oauth.role-reader");
    default:
      return i18n.t("admin.security.oauth.role-member");
  }
}

function formatMappingRuleError(
  i18n: ReturnType<typeof useI18n>,
  errorKey: string,
  row: number,
): string {
  switch (errorKey) {
    case "admin.security.oauth.mapping-group-required":
      return i18n.t("admin.security.oauth.mapping-group-required", { row });
    case "admin.security.oauth.mapping-unit-required":
      return i18n.t("admin.security.oauth.mapping-unit-required", { row });
    default:
      return i18n.t("admin.security.oauth.mapping-role-invalid", { row });
  }
}

export function SamlSettingsTab({
  appConfig,
  onDirtyChange,
}: SamlSettingsTabProps) {
  const i18n = useI18n();
  const revalidateServerConfig = useRevalidateServerConfig();

  const rawSaml = getByPath(appConfig, "auth.saml");
  const serverOrigin =
    (getByPath(appConfig, "server.origin") as string | undefined)?.trim() ||
    (typeof window !== "undefined" ? window.location.origin : "");

  const savedBaseline = useMemo(() => normalizeSamlConfig(rawSaml), [rawSaml]);
  const savedSignature = useMemo(
    () => samlDraftSignature(savedBaseline),
    [savedBaseline],
  );

  const [draft, setDraft] = useState<SamlConfigDraft>(savedBaseline);
  const lastReadbackRef = useRef<string>(savedSignature);
  const [hasServerConflict, setHasServerConflict] = useState(false);

  const [importXmlText, setImportXmlText] = useState("");
  const [importUrl, setImportUrl] = useState("");
  const [importError, setImportError] = useState<string | null>(null);
  const [importWarnings, setImportWarnings] = useState<string[]>([]);
  const [saveError, setSaveError] = useState<string | null>(null);
  const [fieldErrors, setFieldErrors] = useState<Record<string, string>>({});
  const [touched, setTouched] = useState(false);
  const [copiedField, setCopiedField] = useState<string | null>(null);
  const [downloadingMetadata, setDownloadingMetadata] = useState(false);
  const [diagnosticResult, setDiagnosticResult] = useState<
    AdminTestSamlProviderMutation["admin"]["testSamlProvider"] | null
  >(null);
  const [diagnosticError, setDiagnosticError] = useState<string | null>(null);

  const {
    units,
    data: unitsData,
    error: unitsError,
  } = useOrganizationUnitsQuery(null);
  const unitLabels = useMemo(() => oidcUnitLabels(units), [units]);

  const { trigger: updateConfig, isMutating: saving } = useMutation({
    mutation: adminUpdateConfigMutation,
  });
  const { trigger: importIdpMetadata, isMutating: importing } = useMutation({
    mutation: adminImportSamlIdpMetadataMutation,
  });
  const { trigger: testSamlProvider, isMutating: testing } = useMutation({
    mutation: adminTestSamlProviderMutation,
  });

  const dirty = useMemo(
    () => isSamlDraftDirty(draft, savedBaseline),
    [draft, savedBaseline],
  );

  useEffect(() => {
    onDirtyChange?.(dirty);
  }, [dirty, onDirtyChange]);

  // Preserve unsaved operator edits on background SWR revalidation while
  // surfacing a clear conflict notice when server state diverged.
  useEffect(() => {
    const previous = lastReadbackRef.current;
    if (savedSignature === previous) return;
    lastReadbackRef.current = savedSignature;
    const currentDraftSignature = samlDraftSignature(draft);
    if (
      currentDraftSignature !== previous &&
      currentDraftSignature !== savedSignature
    ) {
      setHasServerConflict(true);
      return;
    }
    setDraft(savedBaseline);
    setHasServerConflict(false);
    setSaveError(null);
    setFieldErrors({});
  }, [draft, savedBaseline, savedSignature]);

  const effectiveOrigin = serverOrigin.replace(/\/+$/, "");
  const metadataUrl = `${effectiveOrigin}/api/auth/saml/metadata`;
  const acsUrl = `${effectiveOrigin}/api/auth/saml/acs`;
  const effectiveSpEntityId = draft.spEntityId.trim() || metadataUrl;

  const mappingErrors = useMemo(
    () =>
      draft.groupMapping.mappings.map((rule) => validateSamlMappingRule(rule)),
    [draft.groupMapping.mappings],
  );

  const handleCopy = useCallback(async (key: string, value: string) => {
    try {
      await navigator.clipboard.writeText(value);
      setCopiedField(key);
      setTimeout(() => {
        setCopiedField((prev) => (prev === key ? null : prev));
      }, 2000);
    } catch {
      // Clipboard API may be unavailable in restricted contexts.
    }
  }, []);

  const handleDownloadSpMetadata = useCallback(async () => {
    setDownloadingMetadata(true);
    try {
      const response = await fetch("/api/auth/saml/metadata", {
        credentials: "include",
      });
      if (!response.ok) {
        throw new Error(`HTTP ${response.status}`);
      }
      const xml = await response.text();
      downloadBlob(
        new Blob([xml], { type: "application/samlmetadata+xml;charset=utf-8" }),
        "myoxus-saml-sp-metadata.xml",
      );
    } catch (error) {
      notify.error({
        title: i18n.t("admin.security.saml.download-sp-metadata"),
        message: UserFriendlyError.fromAny(error).message,
      });
    } finally {
      setDownloadingMetadata(false);
    }
  }, [i18n]);

  const applyImportedMetadata = useCallback(
    (
      imported: {
        entityId: string;
        ssoUrl: string;
        signingCerts: string[];
        nameIdFormats: string[];
        warnings: string[];
      },
      sourceUrl?: string,
    ) => {
      setDraft((prev) => ({
        ...prev,
        idpEntityId: imported.entityId,
        idpSsoUrl: imported.ssoUrl,
        idpSigningCerts: imported.signingCerts,
        ...(sourceUrl ? { idpMetadataUrl: sourceUrl } : {}),
        ...(imported.nameIdFormats.length > 0 && !prev.nameIdFormat
          ? { nameIdFormat: imported.nameIdFormats[0] }
          : {}),
      }));
      setImportWarnings(imported.warnings);
      setImportError(null);
      notify.success({
        title: i18n.t("admin.security.saml.import-title"),
        message: i18n.t("admin.security.saml.import-success"),
      });
    },
    [i18n],
  );

  const handleImportXml = useCallback(
    async (xmlContent: string) => {
      const trimmed = xmlContent.trim();
      if (!trimmed) return;
      setImportError(null);
      setImportWarnings([]);
      try {
        const result = await importIdpMetadata({ xml: trimmed });
        applyImportedMetadata(result.admin.importSamlIdpMetadata);
      } catch (error) {
        setImportError(UserFriendlyError.fromAny(error).message);
      }
    },
    [applyImportedMetadata, importIdpMetadata],
  );

  const handleImportUrl = useCallback(async () => {
    const trimmed = importUrl.trim();
    if (!trimmed) return;
    setImportError(null);
    setImportWarnings([]);
    try {
      const result = await importIdpMetadata({ url: trimmed });
      applyImportedMetadata(result.admin.importSamlIdpMetadata, trimmed);
    } catch (error) {
      setImportError(UserFriendlyError.fromAny(error).message);
    }
  }, [applyImportedMetadata, importIdpMetadata, importUrl]);

  const handleReset = useCallback(() => {
    setDraft(savedBaseline);
    setHasServerConflict(false);
    setSaveError(null);
    setFieldErrors({});
    setTouched(false);
    setDiagnosticError(null);
  }, [savedBaseline]);

  const handleSave = useCallback(async () => {
    setTouched(true);
    setSaveError(null);
    setFieldErrors({});

    if (
      draft.groupMapping.enabled &&
      mappingErrors.some((error) => error !== null)
    ) {
      return;
    }

    try {
      const updates = serializeSamlConfigUpdates(draft);
      const response = await updateConfig({ updates });
      const result = response.admin.adminUpdateConfig;
      if (result.fieldErrors && result.fieldErrors.length > 0) {
        const nextErrors: Record<string, string> = {};
        for (const err of result.fieldErrors) {
          nextErrors[err.path] = err.message;
        }
        setFieldErrors(nextErrors);
        setSaveError(
          result.fieldErrors.map((e) => `${e.path}: ${e.message}`).join("; "),
        );
        return;
      }

      await mutate([adminConfigValuesQuery.op]);
      await revalidateServerConfig();
      setHasServerConflict(false);
      setTouched(false);
      setDraft((prev) => ({
        ...prev,
        hasSavedSpPrivateKey: prev.clearSavedSpPrivateKey
          ? false
          : prev.spPrivateKeyReplacement.trim().length > 0
            ? true
            : prev.hasSavedSpPrivateKey,
        spPrivateKeyReplacement: "",
        clearSavedSpPrivateKey: false,
      }));
      notify.success({
        title: i18n.t("admin.security.saml.title"),
        message: i18n.t("admin.security.saml.save-success"),
      });
    } catch (error) {
      setSaveError(UserFriendlyError.fromAny(error).message);
      notify.error({
        title: i18n.t("admin.security.saml.save-failed"),
        message: UserFriendlyError.fromAny(error).message,
      });
    }
  }, [draft, i18n, mappingErrors, revalidateServerConfig, updateConfig]);

  const handleTestSaml = useCallback(async () => {
    setDiagnosticError(null);
    setDiagnosticResult(null);
    try {
      const candidate = buildSamlDiagnosticCandidate(draft);
      const result = await testSamlProvider({ config: candidate });
      setDiagnosticResult(result.admin.testSamlProvider);
    } catch (error) {
      setDiagnosticError(UserFriendlyError.fromAny(error).message);
    }
  }, [draft, testSamlProvider]);

  const updateCert = useCallback((index: number, value: string) => {
    setDraft((prev) => {
      const next = [...prev.idpSigningCerts];
      next[index] = value;
      return { ...prev, idpSigningCerts: next };
    });
  }, []);

  const addCert = useCallback(() => {
    setDraft((prev) => ({
      ...prev,
      idpSigningCerts: [...prev.idpSigningCerts, ""],
    }));
  }, []);

  const removeCert = useCallback((index: number) => {
    setDraft((prev) => ({
      ...prev,
      idpSigningCerts: prev.idpSigningCerts.filter((_, idx) => idx !== index),
    }));
  }, []);

  const updateMappingRule = useCallback(
    (index: number, patch: Partial<OidcGroupMappingRuleConfig>) => {
      setDraft((prev) => {
        const next = prev.groupMapping.mappings.map((rule, idx) =>
          idx === index ? { ...rule, ...patch } : rule,
        );
        return {
          ...prev,
          groupMapping: { ...prev.groupMapping, mappings: next },
        };
      });
    },
    [],
  );

  const addMappingRule = useCallback(() => {
    setDraft((prev) => ({
      ...prev,
      groupMapping: {
        ...prev.groupMapping,
        mappings: [
          ...prev.groupMapping.mappings,
          { providerGroup: "", targetUnitId: "" },
        ],
      },
    }));
  }, []);

  const removeMappingRule = useCallback((index: number) => {
    setDraft((prev) => ({
      ...prev,
      groupMapping: {
        ...prev.groupMapping,
        mappings: prev.groupMapping.mappings.filter((_, idx) => idx !== index),
      },
    }));
  }, []);

  return (
    <Stack gap="lg" data-testid="security-saml-tab">
      {hasServerConflict ? (
        <SettingsNotice
          tone="warning"
          role="alert"
          data-testid="saml-conflict-notice"
        >
          {i18n.t("admin.security.saml.conflict-notice")}
        </SettingsNotice>
      ) : null}

      {/* 1. Service Provider Endpoints & Metadata XML Download */}
      <SettingsSection>
        <SettingsHeadingGroup>
          <Group justify="space-between" align="center" wrap="wrap">
            <Stack gap="xs">
              <SettingsSectionHeading>
                {i18n.t("admin.security.saml.sp-section-title")}
              </SettingsSectionHeading>
              <SettingsSectionDescription>
                {i18n.t("admin.security.saml.sp-section-description")}
              </SettingsSectionDescription>
            </Stack>
            <Button
              variant="outline"
              prefix={<DownloadIcon aria-hidden="true" />}
              loading={downloadingMetadata}
              onClick={() => void handleDownloadSpMetadata()}
              data-testid="saml-download-sp-metadata"
            >
              {i18n.t("admin.security.saml.download-sp-metadata")}
            </Button>
          </Group>
        </SettingsHeadingGroup>

        <SettingsDefinitionList>
          <SettingsDefinitionItem
            label={i18n.t("admin.security.saml.sp-entity-id")}
            mono
          >
            <Group gap="xs" wrap="nowrap">
              <Text size="sm" data-testid="saml-effective-sp-entity-id">
                {effectiveSpEntityId}
              </Text>
              <Button
                size="compact"
                variant="plain"
                prefix={
                  copiedField === "spEntityId" ? (
                    <CheckIcon aria-hidden="true" />
                  ) : (
                    <CopyIcon aria-hidden="true" />
                  )
                }
                onClick={() =>
                  void handleCopy("spEntityId", effectiveSpEntityId)
                }
              >
                {i18n.t(
                  copiedField === "spEntityId"
                    ? "admin.actions.copied"
                    : "admin.actions.copy",
                )}
              </Button>
            </Group>
          </SettingsDefinitionItem>
          <SettingsDefinitionItem
            label={i18n.t("admin.security.saml.acs-url")}
            mono
          >
            <Group gap="xs" wrap="nowrap">
              <Text size="sm" data-testid="saml-acs-url">
                {acsUrl}
              </Text>
              <Button
                size="compact"
                variant="plain"
                prefix={
                  copiedField === "acsUrl" ? (
                    <CheckIcon aria-hidden="true" />
                  ) : (
                    <CopyIcon aria-hidden="true" />
                  )
                }
                onClick={() => void handleCopy("acsUrl", acsUrl)}
              >
                {i18n.t(
                  copiedField === "acsUrl"
                    ? "admin.actions.copied"
                    : "admin.actions.copy",
                )}
              </Button>
            </Group>
          </SettingsDefinitionItem>
          <SettingsDefinitionItem
            label={i18n.t("admin.security.saml.metadata-url")}
            mono
          >
            <Group gap="xs" wrap="nowrap">
              <Text size="sm" data-testid="saml-metadata-url">
                {metadataUrl}
              </Text>
              <Button
                size="compact"
                variant="plain"
                prefix={
                  copiedField === "metadataUrl" ? (
                    <CheckIcon aria-hidden="true" />
                  ) : (
                    <CopyIcon aria-hidden="true" />
                  )
                }
                onClick={() => void handleCopy("metadataUrl", metadataUrl)}
              >
                {i18n.t(
                  copiedField === "metadataUrl"
                    ? "admin.actions.copied"
                    : "admin.actions.copy",
                )}
              </Button>
            </Group>
          </SettingsDefinitionItem>
        </SettingsDefinitionList>
      </SettingsSection>

      {/* 2. Import IdP Metadata (XML upload / paste / HTTPS URL) */}
      <SettingsSection>
        <SettingsHeadingGroup>
          <SettingsSectionHeading>
            {i18n.t("admin.security.saml.import-title")}
          </SettingsSectionHeading>
          <SettingsSectionDescription>
            {i18n.t("admin.security.saml.import-description")}
          </SettingsSectionDescription>
        </SettingsHeadingGroup>

        <Stack gap="md">
          <UploadTarget
            title={i18n.t("admin.security.saml.import-upload-xml")}
            description=".xml (EntityDescriptor / EntitiesDescriptor)"
            pickLabel={i18n.t("admin.security.saml.import-upload-xml")}
            accept=".xml,application/xml,text/xml"
            disabled={importing}
            onFiles={(files) => {
              const file = files[0];
              if (!file) return;
              void file.text().then((content) => {
                setImportXmlText(content);
                void handleImportXml(content);
              });
            }}
          />

          <SettingsField
            label={i18n.t("admin.security.saml.import-url-label")}
            labelFor="saml-import-url"
          >
            <Stack gap="xs">
              <Input
                id="saml-import-url"
                block
                value={importUrl}
                onChange={setImportUrl}
                placeholder="https://idp.example.com/FederationMetadata/2007-06/FederationMetadata.xml"
                data-testid="saml-import-url-input"
              />
              <Group>
                <Button
                  variant="outline"
                  loading={importing}
                  disabled={importing || !importUrl.trim()}
                  onClick={() => void handleImportUrl()}
                  data-testid="saml-import-url-button"
                >
                  {i18n.t("admin.security.saml.import-from-url")}
                </Button>
              </Group>
            </Stack>
          </SettingsField>

          <SettingsField
            label={i18n.t("admin.security.saml.import-xml-label")}
            labelFor="saml-import-xml"
          >
            <Stack gap="xs">
              <Textarea
                id="saml-import-xml"
                rows={4}
                mono
                value={importXmlText}
                onChange={setImportXmlText}
                placeholder={i18n.t(
                  "admin.security.saml.import-xml-placeholder",
                )}
                data-testid="saml-import-xml-textarea"
              />
              <Group>
                <Button
                  variant="outline"
                  loading={importing}
                  disabled={importing || !importXmlText.trim()}
                  onClick={() => void handleImportXml(importXmlText)}
                  data-testid="saml-import-xml-button"
                >
                  {i18n.t("admin.security.saml.import-parse-xml")}
                </Button>
              </Group>
            </Stack>
          </SettingsField>

          {importError ? (
            <SettingsNotice
              tone="error"
              role="alert"
              data-testid="saml-import-error"
            >
              {importError}
            </SettingsNotice>
          ) : null}
          {importWarnings.length > 0 ? (
            <SettingsNotice tone="warning" role="status">
              {importWarnings.join(" ")}
            </SettingsNotice>
          ) : null}
        </Stack>
      </SettingsSection>

      {/* 3. Core SAML 2.0 Settings */}
      <SettingsSection>
        <SettingsHeadingGroup>
          <SettingsSectionHeading>
            {i18n.t("admin.security.saml.title")}
          </SettingsSectionHeading>
          <SettingsSectionDescription>
            {i18n.t("admin.security.saml.description")}
          </SettingsSectionDescription>
        </SettingsHeadingGroup>

        <Stack gap="md">
          <Checkbox
            checked={draft.enabled}
            onChange={(event) =>
              setDraft((prev) => ({
                ...prev,
                enabled: event.currentTarget.checked,
              }))
            }
            label={i18n.t("admin.security.saml.enabled")}
            data-testid="saml-enabled-checkbox"
          />

          <SimpleGrid cols={2}>
            <SettingsField
              label={i18n.t("admin.security.saml.display-name")}
              labelFor="saml-display-name"
            >
              <Input
                id="saml-display-name"
                value={draft.displayName}
                onChange={(value) =>
                  setDraft((prev) => ({ ...prev, displayName: value }))
                }
                error={fieldErrors["auth.saml.display_name"]}
                placeholder="SAML SSO"
                data-testid="saml-display-name-input"
              />
            </SettingsField>

            <SettingsField
              label={i18n.t("admin.security.saml.name-id-format")}
              labelFor="saml-name-id-format"
            >
              <Select
                id="saml-name-id-format"
                value={draft.nameIdFormat}
                onChange={(value) => {
                  if (value) {
                    setDraft((prev) => ({ ...prev, nameIdFormat: value }));
                  }
                }}
                error={fieldErrors["auth.saml.name_id_format"]}
                data={SAML_NAME_ID_FORMAT_OPTIONS.map((option) => ({
                  value: option.value,
                  label: option.label,
                }))}
                data-testid="saml-name-id-format-select"
              />
            </SettingsField>
          </SimpleGrid>

          <SimpleGrid cols={2}>
            <SettingsField
              label={i18n.t("admin.security.saml.idp-entity-id")}
              labelFor="saml-idp-entity-id"
            >
              <Input
                id="saml-idp-entity-id"
                value={draft.idpEntityId}
                onChange={(value) =>
                  setDraft((prev) => ({ ...prev, idpEntityId: value }))
                }
                error={fieldErrors["auth.saml.idp_entity_id"]}
                placeholder="https://idp.example.com/saml"
                data-testid="saml-idp-entity-id-input"
              />
            </SettingsField>

            <SettingsField
              label={i18n.t("admin.security.saml.idp-sso-url")}
              labelFor="saml-idp-sso-url"
            >
              <Input
                id="saml-idp-sso-url"
                value={draft.idpSsoUrl}
                onChange={(value) =>
                  setDraft((prev) => ({ ...prev, idpSsoUrl: value }))
                }
                error={fieldErrors["auth.saml.idp_sso_url"]}
                placeholder="https://idp.example.com/saml/sso"
                data-testid="saml-idp-sso-url-input"
              />
            </SettingsField>
          </SimpleGrid>

          <SimpleGrid cols={2}>
            <SettingsField
              label={i18n.t("admin.security.saml.sp-entity-id")}
              labelFor="saml-sp-entity-id"
            >
              <Input
                id="saml-sp-entity-id"
                value={draft.spEntityId}
                onChange={(value) =>
                  setDraft((prev) => ({ ...prev, spEntityId: value }))
                }
                error={fieldErrors["auth.saml.sp_entity_id"]}
                placeholder={i18n.t(
                  "admin.security.saml.sp-entity-id-placeholder",
                )}
                data-testid="saml-sp-entity-id-input"
              />
            </SettingsField>

            <SettingsField
              label={i18n.t("admin.security.saml.idp-metadata-url")}
              labelFor="saml-idp-metadata-url"
            >
              <Input
                id="saml-idp-metadata-url"
                value={draft.idpMetadataUrl}
                onChange={(value) =>
                  setDraft((prev) => ({ ...prev, idpMetadataUrl: value }))
                }
                error={fieldErrors["auth.saml.idp_metadata_url"]}
                placeholder="https://idp.example.com/metadata.xml"
                data-testid="saml-idp-metadata-url-input"
              />
            </SettingsField>
          </SimpleGrid>

          <Group gap="lg" wrap="wrap">
            <Checkbox
              checked={draft.allowSignup}
              onChange={(event) =>
                setDraft((prev) => ({
                  ...prev,
                  allowSignup: event.currentTarget.checked,
                }))
              }
              label={i18n.t("admin.security.saml.allow-signup")}
              data-testid="saml-allow-signup-checkbox"
            />
            <Checkbox
              checked={draft.wantAssertionsSigned}
              onChange={(event) =>
                setDraft((prev) => ({
                  ...prev,
                  wantAssertionsSigned: event.currentTarget.checked,
                }))
              }
              label={i18n.t("admin.security.saml.want-assertions-signed")}
              data-testid="saml-want-assertions-signed-checkbox"
            />
          </Group>
        </Stack>
      </SettingsSection>

      {/* 4. IdP Signing Certificates (multi-cert rollover) */}
      <SettingsSection>
        <SettingsHeadingGroup>
          <SettingsSectionHeading>
            {i18n.t("admin.security.saml.idp-certs-title")}
          </SettingsSectionHeading>
          <SettingsSectionDescription>
            {i18n.t("admin.security.saml.idp-certs-description")}
          </SettingsSectionDescription>
        </SettingsHeadingGroup>

        <Stack gap="md">
          {draft.idpSigningCerts.map((cert, index) => (
            <SettingsField
              key={index}
              label={i18n.t("admin.security.saml.idp-cert-label", {
                index: index + 1,
              })}
              labelFor={`saml-idp-cert-${index}`}
            >
              <Stack gap="xs">
                <Textarea
                  id={`saml-idp-cert-${index}`}
                  rows={4}
                  mono
                  value={cert}
                  onChange={(value) => updateCert(index, value)}
                  placeholder="-----BEGIN CERTIFICATE-----"
                  data-testid={`saml-idp-cert-${index}`}
                />
                <Group>
                  <Button
                    variant="outline"
                    size="compact"
                    prefix={<Trash2Icon aria-hidden="true" />}
                    onClick={() => removeCert(index)}
                    data-testid={`saml-remove-cert-${index}`}
                  >
                    {i18n.t("admin.security.saml.remove-cert")}
                  </Button>
                </Group>
              </Stack>
            </SettingsField>
          ))}
          {fieldErrors["auth.saml.idp_signing_certs"] ? (
            <ErrorMessage role="alert">
              {fieldErrors["auth.saml.idp_signing_certs"]}
            </ErrorMessage>
          ) : null}
          <Group>
            <Button
              variant="outline"
              onClick={addCert}
              data-testid="saml-add-cert-button"
            >
              {i18n.t("admin.security.saml.add-cert")}
            </Button>
          </Group>
        </Stack>
      </SettingsSection>

      {/* 5. Optional SP Signing Credentials (masked secret handling) */}
      <SettingsSection>
        <SettingsHeadingGroup>
          <SettingsSectionHeading>
            {i18n.t("admin.security.saml.sp-credentials-title")}
          </SettingsSectionHeading>
          <SettingsSectionDescription>
            {i18n.t("admin.security.saml.sp-credentials-description")}
          </SettingsSectionDescription>
        </SettingsHeadingGroup>

        <Stack gap="md">
          <SettingsField
            label={i18n.t("admin.security.saml.sp-signing-cert")}
            labelFor="saml-sp-signing-cert"
          >
            <Textarea
              id="saml-sp-signing-cert"
              rows={3}
              mono
              value={draft.spSigningCert}
              onChange={(value) =>
                setDraft((prev) => ({
                  ...prev,
                  spSigningCert: value,
                }))
              }
              error={fieldErrors["auth.saml.sp_signing_cert"]}
              placeholder="-----BEGIN CERTIFICATE-----"
              data-testid="saml-sp-signing-cert-input"
            />
          </SettingsField>

          <SettingsField
            label={
              <Group gap="xs">
                <Text span>{i18n.t("admin.security.saml.sp-private-key")}</Text>
                {draft.hasSavedSpPrivateKey && !draft.clearSavedSpPrivateKey ? (
                  <Badge
                    tone="success"
                    data-testid="saml-sp-key-configured-badge"
                  >
                    {i18n.t("admin.security.oauth.configured")}
                  </Badge>
                ) : null}
              </Group>
            }
            labelFor="saml-sp-private-key"
          >
            <Stack gap="xs">
              <Textarea
                id="saml-sp-private-key"
                rows={4}
                mono
                value={draft.spPrivateKeyReplacement}
                onChange={(nextValue) => {
                  setDraft((prev) => ({
                    ...prev,
                    spPrivateKeyReplacement: nextValue,
                    clearSavedSpPrivateKey: false,
                  }));
                }}
                error={fieldErrors["auth.saml.sp_private_key"]}
                autoComplete="off"
                spellCheck={false}
                placeholder={i18n.t(
                  draft.hasSavedSpPrivateKey && !draft.clearSavedSpPrivateKey
                    ? "admin.security.saml.sp-private-key-masked-placeholder"
                    : "admin.security.saml.sp-private-key-placeholder",
                )}
                data-testid="saml-sp-private-key-input"
              />
              {draft.hasSavedSpPrivateKey ? (
                <Group gap="xs">
                  {draft.clearSavedSpPrivateKey ? (
                    <>
                      <Text size="sm" c="dimmed">
                        {i18n.t(
                          "admin.security.saml.sp-private-key-cleared-notice",
                        )}
                      </Text>
                      <Button
                        size="compact"
                        variant="outline"
                        onClick={() =>
                          setDraft((prev) => ({
                            ...prev,
                            clearSavedSpPrivateKey: false,
                          }))
                        }
                        data-testid="saml-sp-key-keep-button"
                      >
                        {i18n.t("admin.security.saml.sp-private-key-keep")}
                      </Button>
                    </>
                  ) : (
                    <Button
                      size="compact"
                      variant="outline"
                      onClick={() =>
                        setDraft((prev) => ({
                          ...prev,
                          spPrivateKeyReplacement: "",
                          clearSavedSpPrivateKey: true,
                        }))
                      }
                      data-testid="saml-sp-key-clear-button"
                    >
                      {i18n.t("admin.security.saml.sp-private-key-clear")}
                    </Button>
                  )}
                </Group>
              ) : null}
            </Stack>
          </SettingsField>
        </Stack>
      </SettingsSection>

      {/* 6. Attribute & Group-to-OU Mapping */}
      <SettingsSection>
        <SettingsHeadingGroup>
          <SettingsSectionHeading>
            {i18n.t("admin.security.saml.attribute-mapping-title")}
          </SettingsSectionHeading>
        </SettingsHeadingGroup>

        <SimpleGrid cols={3}>
          <SettingsField
            label={i18n.t("admin.security.oauth.email-field")}
            labelFor="saml-attr-email"
          >
            <Input
              id="saml-attr-email"
              value={draft.attributeMapping.email}
              onChange={(value) =>
                setDraft((prev) => ({
                  ...prev,
                  attributeMapping: { ...prev.attributeMapping, email: value },
                }))
              }
              data-testid="saml-attr-email-input"
            />
          </SettingsField>
          <SettingsField
            label={i18n.t("admin.security.oauth.name-field")}
            labelFor="saml-attr-name"
          >
            <Input
              id="saml-attr-name"
              value={draft.attributeMapping.name}
              onChange={(value) =>
                setDraft((prev) => ({
                  ...prev,
                  attributeMapping: { ...prev.attributeMapping, name: value },
                }))
              }
              data-testid="saml-attr-name-input"
            />
          </SettingsField>
          <SettingsField
            label={i18n.t("admin.security.oauth.groups-field")}
            labelFor="saml-attr-groups"
          >
            <Input
              id="saml-attr-groups"
              value={draft.attributeMapping.groups}
              onChange={(value) =>
                setDraft((prev) => ({
                  ...prev,
                  attributeMapping: { ...prev.attributeMapping, groups: value },
                }))
              }
              data-testid="saml-attr-groups-input"
            />
          </SettingsField>
        </SimpleGrid>
      </SettingsSection>

      <SettingsSection>
        <SettingsHeadingGroup>
          <SettingsSectionHeading>
            {i18n.t("admin.security.oauth.group-mapping")}
          </SettingsSectionHeading>
        </SettingsHeadingGroup>

        <Stack gap="md">
          <Checkbox
            checked={draft.groupMapping.enabled}
            onChange={(event) =>
              setDraft((prev) => ({
                ...prev,
                groupMapping: {
                  ...prev.groupMapping,
                  enabled: event.currentTarget.checked,
                },
              }))
            }
            label={i18n.t("admin.security.saml.group-mapping-enabled")}
            data-testid="saml-group-mapping-enabled-checkbox"
          />

          {draft.groupMapping.enabled ? (
            <Stack gap="md">
              <SimpleGrid cols={3}>
                <SettingsField
                  label={i18n.t("admin.security.oauth.default-role")}
                  labelFor="saml-gm-default-role"
                >
                  <Select
                    id="saml-gm-default-role"
                    value={draft.groupMapping.defaultRole}
                    onChange={(value) => {
                      if (value) {
                        setDraft((prev) => ({
                          ...prev,
                          groupMapping: {
                            ...prev.groupMapping,
                            defaultRole: value as OidcRole,
                          },
                        }));
                      }
                    }}
                    data={ROLE_OPTIONS.map((option) => ({
                      value: option.value,
                      label: formatRoleLabel(i18n, option.value),
                    }))}
                  />
                </SettingsField>

                <SettingsField
                  label={i18n.t("admin.security.oauth.missing-groups-policy")}
                  labelFor="saml-gm-missing-policy"
                >
                  <Select
                    id="saml-gm-missing-policy"
                    value={draft.groupMapping.missingGroupsPolicy}
                    onChange={(value) => {
                      if (value) {
                        setDraft((prev) => ({
                          ...prev,
                          groupMapping: {
                            ...prev.groupMapping,
                            missingGroupsPolicy:
                              value as OidcMissingGroupsPolicy,
                          },
                        }));
                      }
                    }}
                    data={[
                      {
                        value: "deny_login",
                        label: i18n.t(
                          "admin.security.oauth.missing-groups-deny",
                        ),
                      },
                      {
                        value: "allow_without_memberships",
                        label: i18n.t(
                          "admin.security.oauth.missing-groups-allow",
                        ),
                      },
                    ]}
                  />
                </SettingsField>

                <SettingsField
                  label={i18n.t("admin.security.oauth.unknown-groups-policy")}
                  labelFor="saml-gm-unknown-policy"
                >
                  <Select
                    id="saml-gm-unknown-policy"
                    value={draft.groupMapping.unknownGroups}
                    onChange={(value) => {
                      if (value) {
                        setDraft((prev) => ({
                          ...prev,
                          groupMapping: {
                            ...prev.groupMapping,
                            unknownGroups: value as OidcUnknownGroupsPolicy,
                          },
                        }));
                      }
                    }}
                    data={[
                      {
                        value: "ignore",
                        label: i18n.t(
                          "admin.security.oauth.unknown-groups-ignore",
                        ),
                      },
                      {
                        value: "deny_login",
                        label: i18n.t(
                          "admin.security.oauth.unknown-groups-deny",
                        ),
                      },
                    ]}
                  />
                </SettingsField>
              </SimpleGrid>

              <Checkbox
                checked={draft.groupMapping.removeMissingSamlMemberships}
                onChange={(event) =>
                  setDraft((prev) => ({
                    ...prev,
                    groupMapping: {
                      ...prev.groupMapping,
                      removeMissingSamlMemberships: event.currentTarget.checked,
                    },
                  }))
                }
                label={i18n.t("admin.security.saml.remove-missing-memberships")}
              />

              <TableScrollContainer>
                <Table>
                  <TableHeader>
                    <TableRow>
                      <TableHead>
                        {i18n.t("admin.security.oauth.provider-group")}
                      </TableHead>
                      <TableHead>
                        {i18n.t("admin.security.oauth.target-ou")}
                      </TableHead>
                      <TableHead>
                        {i18n.t("admin.security.oauth.role")}
                      </TableHead>
                      <TableHead>{i18n.t("admin.common.actions")}</TableHead>
                    </TableRow>
                  </TableHeader>
                  <TableBody>
                    {draft.groupMapping.mappings.map((mapping, index) => (
                      <TableRow key={index}>
                        <TableCell>
                          <Input
                            value={mapping.providerGroup}
                            onChange={(value) =>
                              updateMappingRule(index, { providerGroup: value })
                            }
                            placeholder="engineering"
                            data-testid={`saml-mapping-group-${index}`}
                          />
                          {touched && mappingErrors[index] ? (
                            <ErrorMessage role="alert">
                              {formatMappingRuleError(
                                i18n,
                                mappingErrors[index],
                                index + 1,
                              )}
                            </ErrorMessage>
                          ) : null}
                        </TableCell>
                        <TableCell>
                          <OuPicker
                            value={mapping.targetUnitId || null}
                            displayValue={
                              mapping.targetUnitId
                                ? (unitLabels.get(mapping.targetUnitId) ??
                                  `${i18n.t(
                                    !unitsData && !unitsError
                                      ? "admin.common.loading"
                                      : "com.myoxus.reference.target-unavailable",
                                  )} (${mapping.targetUnitId})`)
                                : null
                            }
                            onChange={(value) =>
                              updateMappingRule(index, {
                                targetUnitId: value ?? "",
                              })
                            }
                            placeholder={i18n.t(
                              "admin.security.oauth.target-ou-placeholder",
                            )}
                            data-testid={`saml-mapping-ou-${index}`}
                          />
                        </TableCell>
                        <TableCell>
                          <Select
                            value={
                              mapping.role ?? draft.groupMapping.defaultRole
                            }
                            onChange={(value) =>
                              updateMappingRule(index, {
                                role: value as OidcRole,
                              })
                            }
                            data={ROLE_OPTIONS.map((option) => ({
                              value: option.value,
                              label: formatRoleLabel(i18n, option.value),
                            }))}
                          />
                        </TableCell>
                        <TableCell>
                          <Button
                            variant="outline"
                            size="compact"
                            onClick={() => removeMappingRule(index)}
                          >
                            {i18n.t("admin.security.oauth.remove-mapping")}
                          </Button>
                        </TableCell>
                      </TableRow>
                    ))}
                  </TableBody>
                </Table>
              </TableScrollContainer>

              <Group>
                <Button
                  variant="outline"
                  onClick={addMappingRule}
                  data-testid="saml-add-mapping-button"
                >
                  {i18n.t("admin.security.oauth.add-mapping")}
                </Button>
              </Group>
            </Stack>
          ) : null}
        </Stack>
      </SettingsSection>

      {/* 7. Save / Reset / Diagnostic Actions */}
      {saveError ? (
        <SettingsNotice tone="error" role="alert" data-testid="saml-save-error">
          {saveError}
        </SettingsNotice>
      ) : null}

      <Group justify="space-between" wrap="wrap">
        <Group gap="sm">
          <Button
            variant="primary"
            loading={saving}
            disabled={saving || !dirty}
            onClick={() => void handleSave()}
            data-testid="saml-save-button"
          >
            {i18n.t("admin.actions.save")}
          </Button>
          <Button
            variant="outline"
            disabled={saving || !dirty}
            onClick={handleReset}
            data-testid="saml-reset-button"
          >
            {i18n.t("admin.actions.reset")}
          </Button>
        </Group>

        <Button
          variant="outline"
          loading={testing}
          disabled={testing}
          onClick={() => void handleTestSaml()}
          data-testid="saml-test-button"
        >
          {i18n.t("admin.security.saml.test-button")}
        </Button>
      </Group>

      {/* 8. Diagnostic Results */}
      {diagnosticError ? (
        <SettingsNotice
          tone="error"
          role="alert"
          data-testid="saml-diagnostic-error"
        >
          {diagnosticError}
        </SettingsNotice>
      ) : null}

      {diagnosticResult ? (
        <SettingsSection data-testid="saml-diagnostic-result">
          <SettingsHeadingGroup>
            <Group gap="sm" align="center">
              <SettingsSectionHeading>
                {i18n.t("admin.security.saml.test-title")}
              </SettingsSectionHeading>
              <Badge tone={diagnosticResult.ok ? "success" : "error"}>
                {i18n.t(
                  diagnosticResult.ok
                    ? "admin.security.saml.test-passed"
                    : "admin.security.saml.test-failed",
                )}
              </Badge>
            </Group>
          </SettingsHeadingGroup>

          <Stack gap="md">
            <SettingsDefinitionList>
              {diagnosticResult.checks.map((check) => (
                <SettingsDefinitionItem key={check.name} label={check.name}>
                  <Group gap="xs">
                    <Badge tone={check.ok ? "success" : "error"}>
                      {check.ok ? "OK" : "FAIL"}
                    </Badge>
                    <Text size="sm">{check.detail}</Text>
                  </Group>
                </SettingsDefinitionItem>
              ))}
            </SettingsDefinitionList>

            {diagnosticResult.certificates.length > 0 ? (
              <TableScrollContainer>
                <Table>
                  <TableHeader>
                    <TableRow>
                      <TableHead>
                        {i18n.t("admin.security.saml.cert-subject")}
                      </TableHead>
                      <TableHead>
                        {i18n.t("admin.security.saml.cert-expires")}
                      </TableHead>
                      <TableHead>
                        {i18n.t("admin.security.saml.cert-fingerprint")}
                      </TableHead>
                      <TableHead>{i18n.t("admin.common.status")}</TableHead>
                    </TableRow>
                  </TableHeader>
                  <TableBody>
                    {diagnosticResult.certificates.map((cert, idx) => (
                      <TableRow key={idx}>
                        <TableCell>{cert.subject}</TableCell>
                        <TableCell>
                          {new Intl.DateTimeFormat(i18n.language, {
                            dateStyle: "medium",
                          }).format(new Date(cert.notAfter))}
                        </TableCell>
                        <TableCell>
                          <Text ff="monospace" size="xs">
                            {cert.sha256Fingerprint}
                          </Text>
                        </TableCell>
                        <TableCell>
                          <Badge
                            tone={
                              cert.expired
                                ? "error"
                                : cert.expiresWithin30Days
                                  ? "warning"
                                  : "success"
                            }
                          >
                            {i18n.t(
                              cert.expired
                                ? "admin.security.saml.cert-status-expired"
                                : cert.expiresWithin30Days
                                  ? "admin.security.saml.cert-status-expiring"
                                  : "admin.security.saml.cert-status-valid",
                            )}
                          </Badge>
                        </TableCell>
                      </TableRow>
                    ))}
                  </TableBody>
                </Table>
              </TableScrollContainer>
            ) : null}

            {diagnosticResult.warnings.length > 0 ? (
              <SettingsNotice tone="warning" role="status">
                {diagnosticResult.warnings.join(" ")}
              </SettingsNotice>
            ) : null}
          </Stack>
        </SettingsSection>
      ) : null}
    </Stack>
  );
}
