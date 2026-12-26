// SPDX-License-Identifier: AGPL-3.0-or-later

/** @vitest-environment happy-dom */

import { MyoxusUIProvider } from "@myoxus/ui-facade/provider";
import { cleanup, render, screen } from "@testing-library/react";
import { afterEach, describe, expect, test, vi } from "vitest";

vi.mock("@myoxus/i18n", () => ({
  useI18n: () => ({
    t: (key: string) =>
      ({
        "admin.audit-log.detail.old-value": "Old value",
        "admin.audit-log.detail.new-value": "New value",
        "admin.audit-log.diff.empty": "No field changes recorded",
      })[key] ?? key,
  }),
}));

import { auditActorLabel } from "../audit-labels";
import {
  AuditJsonDiff,
  buildAuditJsonDiffRows,
  redactAuditValue,
} from "./audit-json-diff";

afterEach(cleanup);

describe("AuditJsonDiff", () => {
  test("redacts sensitive keys recursively before diff rendering", () => {
    const value = redactAuditValue({
      profile: { email: "ada@example.com", passwordHash: "bcrypt$secret" },
      tokens: [{ accessToken: "raw-token" }],
    });

    expect(JSON.stringify(value)).toContain("***redacted***");
    expect(JSON.stringify(value)).not.toContain("bcrypt");
    expect(JSON.stringify(value)).not.toContain("raw-token");
  });

  test("builds added, removed and changed path rows with stable line numbers", () => {
    const rows = buildAuditJsonDiffRows(
      { name: "Old", nested: { keep: true, remove: "gone" } },
      { name: "New", nested: { keep: true }, added: 3 },
    );

    expect(rows.find((row) => row.path === "$.name")?.status).toBe("changed");
    expect(rows.find((row) => row.path === "$.added")?.status).toBe("added");
    expect(rows.find((row) => row.path === "$.nested.remove")?.status).toBe(
      "removed",
    );
    expect(rows.every((row) => row.oldLine !== 0 && row.newLine !== 0)).toBe(
      true,
    );
  });

  test("maps top-level null/undefined on either side to empty map without bogus $ null rows", () => {
    expect(buildAuditJsonDiffRows(null, null)).toEqual([]);
    expect(buildAuditJsonDiffRows(undefined, null)).toEqual([]);

    const { container } = render(
      <MyoxusUIProvider>
        <AuditJsonDiff oldValue={null} newValue={null} />
      </MyoxusUIProvider>,
    );
    expect(
      container.querySelector('[data-myoxus-ui-role="audit-json-diff-grid"]'),
    ).not.toBeNull();
    expect(screen.getByTestId("audit-json-diff-empty").textContent).toBe(
      "No field changes recorded",
    );
    expect(screen.queryByText("$")).toBeNull();

    // One-sided CREATE event: no "$" null row, nested nulls preserved.
    const createRows = buildAuditJsonDiffRows(null, {
      name: "Created",
      optionalNote: null,
    });
    expect(createRows.map((row) => [row.path, row.status])).toEqual([
      ["$.name", "added"],
      ["$.optionalNote", "added"],
    ]);
    expect(
      createRows.find((row) => row.path === "$.optionalNote")?.newValue,
    ).toBeNull();

    // One-sided DELETE event: no "$" null row, secrets redacted before diffing.
    const deleteRows = buildAuditJsonDiffRows(
      { name: "Deleted", apiSecret: "raw-secret" },
      null,
    );
    expect(deleteRows.map((row) => [row.path, row.status])).toEqual([
      ["$.apiSecret", "removed"],
      ["$.name", "removed"],
    ]);
    expect(deleteRows.find((row) => row.path === "$.apiSecret")?.oldValue).toBe(
      "***redacted***",
    );
  });
});

describe("auditActorLabel", () => {
  const t = (key: string) =>
    ({
      "admin.audit-log.systemChange": "System",
      "admin.audit-log.actor.kind.api_key": "API-Schlüssel",
      "admin.audit-log.actor.kind.user": "Benutzer",
      "admin.audit-log.filter.targetType.mcp_api_key": "MCP-API-Schlüssel",
      "admin.audit-log.filter.targetType.scim_token": "SCIM-Token",
    })[key] ?? key;

  test("deduplicates prefixed mcp-api-key and scim-token actor IDs", () => {
    const id = "a1b2c3d4-1111-2222-3333-444455ef1234";
    expect(
      auditActorLabel(
        {
          kind: "api_key",
          label: `mcp-api-key:${id}`,
          credentialType: "mcp_api_key",
          credentialId: id,
        },
        t,
      ),
    ).toBe("MCP-API-Schlüssel · a1b2c3d4…ef1234");

    expect(
      auditActorLabel(
        {
          kind: "api_key",
          label: `scim-token:${id}`,
          credentialType: "scim_token",
          credentialId: id,
        },
        t,
      ),
    ).toBe("SCIM-Token · a1b2c3d4…ef1234");

    expect(
      auditActorLabel(
        {
          kind: "api_key",
          label: "",
          credentialType: "mcp_api_key",
          credentialId: id,
        },
        t,
      ),
    ).toBe("MCP-API-Schlüssel · a1b2c3d4…ef1234");
  });

  test("preserves distinct custom credential actor labels alongside short credential ID", () => {
    const id = "a1b2c3d4-1111-2222-3333-444455ef1234";
    expect(
      auditActorLabel(
        {
          kind: "api_key",
          label: "CI Deploy Bot",
          credentialType: "mcp_api_key",
          credentialId: id,
        },
        t,
      ),
    ).toBe("CI Deploy Bot · MCP-API-Schlüssel a1b2c3d4…ef1234");

    // Unknown credentialType falls back to localized actor.kind.api_key rather than hardcoded English.
    expect(
      auditActorLabel(
        {
          kind: "api_key",
          label: "",
          credentialType: "future_token",
          credentialId: id,
        },
        t,
      ),
    ).toBe("API-Schlüssel · a1b2c3d4…ef1234");

    // Whitespace-only credentialId falls back cleanly without trailing spaces.
    expect(
      auditActorLabel(
        {
          kind: "api_key",
          label: "",
          credentialType: "mcp_api_key",
          credentialId: "   ",
        },
        t,
      ),
    ).toBe("API-Schlüssel");

    // Missing credentialType with scim-token: prefix infers SCIM token cleanly.
    expect(
      auditActorLabel(
        {
          kind: "api_key",
          label: `scim-token:${id}`,
          credentialType: null,
          credentialId: null,
        },
        t,
      ),
    ).toBe("SCIM-Token · a1b2c3d4…ef1234");
  });
});
