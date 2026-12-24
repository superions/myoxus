// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later
import { describe, expect, test } from "vitest";
import {
  buildSamlDiagnosticCandidate,
  isSamlDraftDirty,
  MASKED_SAML_SECRET,
  normalizeSamlConfig,
  serializeSamlConfigUpdates,
} from "./saml-config";

describe("saml-config", () => {
  test("preserves masked SP private key without rendering or resubmitting sentinel", () => {
    const baseline = normalizeSamlConfig({
      enabled: true,
      display_name: "Corp SAML",
      idp_entity_id: "https://idp.example.com/saml",
      idp_sso_url: "https://idp.example.com/saml/sso",
      idp_signing_certs: [
        "-----BEGIN CERTIFICATE-----\nAAA\n-----END CERTIFICATE-----",
      ],
      sp_private_key: MASKED_SAML_SECRET,
    });

    expect(baseline.hasSavedSpPrivateKey).toBe(true);
    expect(baseline.spPrivateKeyReplacement).toBe("");
    expect(baseline.clearSavedSpPrivateKey).toBe(false);

    // Unchanged save omits auth.saml.sp_private_key so server retains stored secret.
    const unchangedUpdates = serializeSamlConfigUpdates(baseline);
    expect(
      unchangedUpdates.find((u) => u.key === "saml.sp_private_key"),
    ).toBeUndefined();

    // Diagnostic candidate also omits unchanged masked private key.
    const candidate = buildSamlDiagnosticCandidate(baseline);
    expect("spPrivateKey" in candidate).toBe(false);

    // Explicit clear emits empty string for auth.saml.sp_private_key.
    const cleared = { ...baseline, clearSavedSpPrivateKey: true };
    expect(isSamlDraftDirty(cleared, baseline)).toBe(true);
    const clearedUpdates = serializeSamlConfigUpdates(cleared);
    expect(
      clearedUpdates.find((u) => u.key === "saml.sp_private_key")?.value,
    ).toBe("");

    // Explicit replacement emits replacement PEM and marks draft dirty.
    const replaced = {
      ...baseline,
      spPrivateKeyReplacement:
        "-----BEGIN PRIVATE KEY-----\nNEW\n-----END PRIVATE KEY-----",
    };
    expect(isSamlDraftDirty(replaced, baseline)).toBe(true);
    expect(
      serializeSamlConfigUpdates(replaced).find(
        (u) => u.key === "saml.sp_private_key",
      )?.value,
    ).toContain("NEW");
  });

  test("normalizes groupMapping aliases and serializes canonical camelCase rules", () => {
    const draft = normalizeSamlConfig({
      group_mapping: {
        enabled: true,
        default_role: "reader",
        remove_missing_saml_memberships: false,
        missing_groups_policy: "allow_without_memberships",
        unknown_groups: "deny_login",
        mappings: [
          {
            provider_group: "eng",
            target_unit_id: "00000000-0000-0000-0000-000000000001",
            role: "manager",
          },
        ],
      },
    });

    expect(draft.groupMapping.enabled).toBe(true);
    expect(draft.groupMapping.defaultRole).toBe("reader");
    expect(draft.groupMapping.removeMissingSamlMemberships).toBe(false);
    expect(draft.groupMapping.missingGroupsPolicy).toBe(
      "allow_without_memberships",
    );
    expect(draft.groupMapping.unknownGroups).toBe("deny_login");
    expect(draft.groupMapping.mappings).toHaveLength(1);
    expect(draft.groupMapping.mappings[0]).toEqual({
      providerGroup: "eng",
      targetUnitId: "00000000-0000-0000-0000-000000000001",
      role: "manager",
    });

    const updates = serializeSamlConfigUpdates(draft);
    const gmUpdate = updates.find((u) => u.key === "saml.group_mapping");
    expect(gmUpdate?.value).toEqual({
      enabled: true,
      defaultRole: "reader",
      removeMissingSamlMemberships: false,
      missingGroupsPolicy: "allow_without_memberships",
      unknownGroups: "deny_login",
      mappings: [
        {
          providerGroup: "eng",
          targetUnitId: "00000000-0000-0000-0000-000000000001",
          role: "manager",
        },
      ],
    });
  });
});
