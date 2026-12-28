// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later
/**
 * Pure SAML 2.0 SP Admin configuration helpers.
 *
 * Normalizes `auth.saml.*` readback values from `adminConfigValues`,
 * handles masked SP private keys (`***REDACTED***`) without ever rendering
 * or resubmitting mask sentinels (`LRN-20261023-SERVICE-CREDENTIALS`),
 * validates OU mapping rows, and builds canonical `adminUpdateConfig` patches.
 */
import type { UpdateAppConfigInput } from "@myoxus/graphql";
import {
  type OidcGroupMappingRuleConfig,
  type OidcMissingGroupsPolicy,
  type OidcRole,
  type OidcUnknownGroupsPolicy,
  oidcMappingRuleError,
} from "./oidc-config";

export const MASKED_SAML_SECRET = "***REDACTED***";

export const DEFAULT_SAML_NAME_ID_FORMAT =
  "urn:oasis:names:tc:SAML:1.1:nameid-format:emailAddress";

export const SAML_NAME_ID_FORMAT_OPTIONS = [
  {
    value: "urn:oasis:names:tc:SAML:1.1:nameid-format:emailAddress",
    labelKey: "admin.security.saml.name-id-format.email-address",
  },
  {
    value: "urn:oasis:names:tc:SAML:2.0:nameid-format:persistent",
    labelKey: "admin.security.saml.name-id-format.persistent",
  },
  {
    value: "urn:oasis:names:tc:SAML:2.0:nameid-format:transient",
    labelKey: "admin.security.saml.name-id-format.transient",
  },
  {
    value: "urn:oasis:names:tc:SAML:1.1:nameid-format:unspecified",
    labelKey: "admin.security.saml.name-id-format.unspecified",
  },
] as const;

export interface SamlAttributeMappingDraft {
  email: string;
  name: string;
  groups: string;
}

export interface SamlGroupMappingDraft {
  enabled: boolean;
  defaultRole: OidcRole;
  removeMissingSamlMemberships: boolean;
  missingGroupsPolicy: OidcMissingGroupsPolicy;
  unknownGroups: OidcUnknownGroupsPolicy;
  mappings: OidcGroupMappingRuleConfig[];
}

export interface SamlConfigDraft {
  enabled: boolean;
  displayName: string;
  allowSignup: boolean;
  spEntityId: string;
  idpEntityId: string;
  idpSsoUrl: string;
  idpMetadataUrl: string;
  idpSigningCerts: string[];
  spSigningCert: string;
  /** Whether a non-empty (masked) SP private key is currently saved on the server. */
  hasSavedSpPrivateKey: boolean;
  /** Replacement PKCS#8 PEM typed by the operator; empty means keep saved key unless cleared. */
  spPrivateKeyReplacement: string;
  /** Explicit operator request to erase an existing saved SP private key. */
  clearSavedSpPrivateKey: boolean;
  wantAssertionsSigned: boolean;
  nameIdFormat: string;
  attributeMapping: SamlAttributeMappingDraft;
  groupMapping: SamlGroupMappingDraft;
}

function asRecord(value: unknown): Record<string, unknown> {
  return value && typeof value === "object" && !Array.isArray(value)
    ? (value as Record<string, unknown>)
    : {};
}

function asString(value: unknown, fallback = ""): string {
  return typeof value === "string" ? value : fallback;
}

function asBool(value: unknown, fallback: boolean): boolean {
  return typeof value === "boolean" ? value : fallback;
}

function isMaskedOrPresentSecret(value: unknown): boolean {
  if (typeof value !== "string") return false;
  return value.trim().length > 0;
}

export function normalizeSamlConfig(rawSaml: unknown): SamlConfigDraft {
  const saml = asRecord(rawSaml);
  const rawAttr = asRecord(saml.attribute_mapping ?? saml.attributeMapping);
  const rawGm = asRecord(saml.group_mapping ?? saml.groupMapping);
  const rawCerts = saml.idp_signing_certs ?? saml.idpSigningCerts;
  const certs = Array.isArray(rawCerts)
    ? rawCerts.filter((c): c is string => typeof c === "string")
    : [];
  const rawMappings = rawGm.mappings;
  const mappings: OidcGroupMappingRuleConfig[] = Array.isArray(rawMappings)
    ? rawMappings
        .filter((item): item is Record<string, unknown> =>
          Boolean(item && typeof item === "object"),
        )
        .map((item) => ({
          providerGroup: asString(item.providerGroup ?? item.provider_group),
          targetUnitId: asString(item.targetUnitId ?? item.target_unit_id),
          role:
            item.role === "reader" ||
            item.role === "member" ||
            item.role === "manager"
              ? item.role
              : undefined,
        }))
    : [];

  const defaultRoleRaw = asString(
    rawGm.defaultRole ?? rawGm.default_role,
    "member",
  );
  const defaultRole: OidcRole =
    defaultRoleRaw === "reader" ||
    defaultRoleRaw === "member" ||
    defaultRoleRaw === "manager"
      ? defaultRoleRaw
      : "member";

  const missingGroupsRaw = asString(
    rawGm.missingGroupsPolicy ?? rawGm.missing_groups_policy,
    "deny_login",
  );
  const missingGroupsPolicy: OidcMissingGroupsPolicy =
    missingGroupsRaw === "allow_without_memberships"
      ? "allow_without_memberships"
      : "deny_login";

  const unknownGroupsRaw = asString(
    rawGm.unknownGroups ?? rawGm.unknown_groups,
    "ignore",
  );
  const unknownGroups: OidcUnknownGroupsPolicy =
    unknownGroupsRaw === "deny_login" ? "deny_login" : "ignore";

  return {
    enabled: asBool(saml.enabled, false),
    displayName: asString(saml.display_name ?? saml.displayName, "SAML SSO"),
    allowSignup: asBool(saml.allow_signup ?? saml.allowSignup, true),
    spEntityId: asString(saml.sp_entity_id ?? saml.spEntityId),
    idpEntityId: asString(saml.idp_entity_id ?? saml.idpEntityId),
    idpSsoUrl: asString(saml.idp_sso_url ?? saml.idpSsoUrl),
    idpMetadataUrl: asString(saml.idp_metadata_url ?? saml.idpMetadataUrl),
    idpSigningCerts: certs,
    spSigningCert: asString(saml.sp_signing_cert ?? saml.spSigningCert),
    hasSavedSpPrivateKey: isMaskedOrPresentSecret(
      saml.sp_private_key ?? saml.spPrivateKey,
    ),
    spPrivateKeyReplacement: "",
    clearSavedSpPrivateKey: false,
    wantAssertionsSigned: asBool(
      saml.want_assertions_signed ?? saml.wantAssertionsSigned,
      true,
    ),
    nameIdFormat: asString(
      saml.name_id_format ?? saml.nameIdFormat,
      DEFAULT_SAML_NAME_ID_FORMAT,
    ),
    attributeMapping: {
      email: asString(rawAttr.email, "email"),
      name: asString(rawAttr.name, "displayName"),
      groups: asString(rawAttr.groups, "groups"),
    },
    groupMapping: {
      enabled: asBool(rawGm.enabled, false),
      defaultRole,
      removeMissingSamlMemberships: asBool(
        rawGm.removeMissingSamlMemberships ??
          rawGm.remove_missing_saml_memberships,
        true,
      ),
      missingGroupsPolicy,
      unknownGroups,
      mappings,
    },
  };
}

/** Stable comparison signature used to track dirty drafts & server conflicts. */
export function samlDraftSignature(draft: SamlConfigDraft): string {
  return JSON.stringify({
    enabled: draft.enabled,
    displayName: draft.displayName,
    allowSignup: draft.allowSignup,
    spEntityId: draft.spEntityId,
    idpEntityId: draft.idpEntityId,
    idpSsoUrl: draft.idpSsoUrl,
    idpMetadataUrl: draft.idpMetadataUrl,
    idpSigningCerts: draft.idpSigningCerts,
    spSigningCert: draft.spSigningCert,
    hasSavedSpPrivateKey: draft.hasSavedSpPrivateKey,
    spPrivateKeyReplacement: draft.spPrivateKeyReplacement,
    clearSavedSpPrivateKey: draft.clearSavedSpPrivateKey,
    wantAssertionsSigned: draft.wantAssertionsSigned,
    nameIdFormat: draft.nameIdFormat,
    attributeMapping: draft.attributeMapping,
    groupMapping: draft.groupMapping,
  });
}

export function isSamlDraftDirty(
  draft: SamlConfigDraft,
  baseline: SamlConfigDraft,
): boolean {
  return samlDraftSignature(draft) !== samlDraftSignature(baseline);
}

/**
 * Build canonical `adminUpdateConfig` updates for `auth.saml.*`.
 *
 * Masked SP private key invariant (`LRN-20261023-SERVICE-CREDENTIALS`):
 * - Unchanged saved private key -> omit `auth.saml.sp_private_key` completely.
 * - Replacement typed -> send the new non-masked key value.
 * - Explicit clear requested -> send `""` to remove the saved key.
 */
export function serializeSamlConfigUpdates(
  draft: SamlConfigDraft,
): UpdateAppConfigInput[] {
  const cleanedCerts = draft.idpSigningCerts
    .map((cert) => cert.trim())
    .filter((cert) => cert.length > 0);

  const updates: UpdateAppConfigInput[] = [
    { module: "auth", key: "saml.enabled", value: draft.enabled },
    {
      module: "auth",
      key: "saml.display_name",
      value: draft.displayName.trim() || "SAML SSO",
    },
    { module: "auth", key: "saml.allow_signup", value: draft.allowSignup },
    {
      module: "auth",
      key: "saml.sp_entity_id",
      value: draft.spEntityId.trim(),
    },
    {
      module: "auth",
      key: "saml.idp_entity_id",
      value: draft.idpEntityId.trim(),
    },
    { module: "auth", key: "saml.idp_sso_url", value: draft.idpSsoUrl.trim() },
    {
      module: "auth",
      key: "saml.idp_metadata_url",
      value: draft.idpMetadataUrl.trim(),
    },
    { module: "auth", key: "saml.idp_signing_certs", value: cleanedCerts },
    {
      module: "auth",
      key: "saml.sp_signing_cert",
      value: draft.spSigningCert.trim(),
    },
    {
      module: "auth",
      key: "saml.want_assertions_signed",
      value: draft.wantAssertionsSigned,
    },
    {
      module: "auth",
      key: "saml.name_id_format",
      value: draft.nameIdFormat.trim() || DEFAULT_SAML_NAME_ID_FORMAT,
    },
    {
      module: "auth",
      key: "saml.attribute_mapping",
      value: {
        email: draft.attributeMapping.email.trim() || "email",
        name: draft.attributeMapping.name.trim() || "displayName",
        groups: draft.attributeMapping.groups.trim() || "groups",
      },
    },
    {
      module: "auth",
      key: "saml.group_mapping",
      value: {
        enabled: draft.groupMapping.enabled,
        defaultRole: draft.groupMapping.defaultRole,
        removeMissingSamlMemberships:
          draft.groupMapping.removeMissingSamlMemberships,
        missingGroupsPolicy: draft.groupMapping.missingGroupsPolicy,
        unknownGroups: draft.groupMapping.unknownGroups,
        mappings: draft.groupMapping.mappings
          .filter(
            (rule) =>
              rule.providerGroup.trim().length > 0 ||
              rule.targetUnitId.trim().length > 0,
          )
          .map((rule) => ({
            providerGroup: rule.providerGroup.trim(),
            targetUnitId: rule.targetUnitId.trim(),
            ...(rule.role ? { role: rule.role } : {}),
          })),
      },
    },
  ];

  const replacement = draft.spPrivateKeyReplacement.trim();
  if (draft.clearSavedSpPrivateKey) {
    updates.push({ module: "auth", key: "saml.sp_private_key", value: "" });
  } else if (
    replacement.length > 0 &&
    replacement !== MASKED_SAML_SECRET &&
    !replacement.includes("••••")
  ) {
    updates.push({
      module: "auth",
      key: "saml.sp_private_key",
      value: replacement,
    });
  }

  return updates;
}

/**
 * Build candidate JSON payload for `admin.testSamlProvider`.
 * Omitting `spPrivateKey` instructs the server to test against the saved key.
 */
export function buildSamlDiagnosticCandidate(
  draft: SamlConfigDraft,
): Record<string, unknown> {
  const cleanedCerts = draft.idpSigningCerts
    .map((cert) => cert.trim())
    .filter((cert) => cert.length > 0);
  const candidate: Record<string, unknown> = {
    enabled: draft.enabled,
    displayName: draft.displayName.trim() || "SAML SSO",
    allowSignup: draft.allowSignup,
    spEntityId: draft.spEntityId.trim(),
    idpEntityId: draft.idpEntityId.trim(),
    idpSsoUrl: draft.idpSsoUrl.trim(),
    idpMetadataUrl: draft.idpMetadataUrl.trim(),
    idpSigningCerts: cleanedCerts,
    spSigningCert: draft.spSigningCert.trim(),
    wantAssertionsSigned: draft.wantAssertionsSigned,
    nameIdFormat: draft.nameIdFormat.trim() || DEFAULT_SAML_NAME_ID_FORMAT,
    attributeMapping: {
      email: draft.attributeMapping.email.trim() || "email",
      name: draft.attributeMapping.name.trim() || "displayName",
      groups: draft.attributeMapping.groups.trim() || "groups",
    },
    groupMapping: {
      enabled: draft.groupMapping.enabled,
      defaultRole: draft.groupMapping.defaultRole,
      removeMissingSamlMemberships:
        draft.groupMapping.removeMissingSamlMemberships,
      missingGroupsPolicy: draft.groupMapping.missingGroupsPolicy,
      unknownGroups: draft.groupMapping.unknownGroups,
      mappings: draft.groupMapping.mappings
        .filter(
          (rule) =>
            rule.providerGroup.trim().length > 0 ||
            rule.targetUnitId.trim().length > 0,
        )
        .map((rule) => ({
          providerGroup: rule.providerGroup.trim(),
          targetUnitId: rule.targetUnitId.trim(),
          ...(rule.role ? { role: rule.role } : {}),
        })),
    },
  };

  const replacement = draft.spPrivateKeyReplacement.trim();
  if (draft.clearSavedSpPrivateKey) {
    candidate.spPrivateKey = "";
  } else if (
    replacement.length > 0 &&
    replacement !== MASKED_SAML_SECRET &&
    !replacement.includes("••••")
  ) {
    candidate.spPrivateKey = replacement;
  }

  return candidate;
}

export function validateSamlMappingRule(
  rule: OidcGroupMappingRuleConfig,
): string | null {
  return oidcMappingRuleError(rule) ?? null;
}
