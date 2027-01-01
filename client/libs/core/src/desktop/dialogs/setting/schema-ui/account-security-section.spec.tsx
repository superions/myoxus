// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later
/** @vitest-environment happy-dom */

import { MyoxusUIProvider } from "@myoxus/ui-facade/provider";
import {
  cleanup,
  fireEvent,
  render,
  screen,
  waitFor,
} from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, test, vi } from "vitest";

import {
  AccountSecuritySection,
  formatSessionClientLabel,
} from "./account-security-section";

const gqlMock = vi.hoisted(() => vi.fn());
const authMock = vi.hoisted(() => ({
  registerPasskey: vi.fn(),
  session: { revalidate: vi.fn() },
}));

vi.mock("@myoxus/core/modules/server", () => ({
  AuthService: "auth",
  GraphQLService: "gql",
  isWebAuthnSupported: () => true,
}));
vi.mock("@myoxus/infra", () => ({
  useService: (token: string) =>
    token === "auth" ? authMock : { gql: gqlMock },
}));
vi.mock("@myoxus/i18n", () => {
  const proxy = new Proxy(
    {},
    {
      get: (_target, key) => {
        if (key === "language") return "en";
        return (params?: Record<string, string>) =>
          params ? `${String(key)}:${JSON.stringify(params)}` : String(key);
      },
    },
  );
  return {
    I18n: proxy,
    useI18n: () => proxy,
  };
});

const initialSnapshot = {
  currentUser: {
    id: "user-1",
    mfaEnabled: false,
    mfaConfirmedAt: null,
    mfaRecoveryCodesRemaining: 0,
    mfaRequiredByPolicy: false,
    passkeys: [
      {
        id: "pk-1",
        label: "Work YubiKey",
        aaguid: null,
        transports: ["usb"],
        createdAt: "2026-12-23T10:00:00Z",
        lastUsedAt: null,
      },
    ],
  },
  activeSessions: [
    {
      id: "sess-1",
      userAgent:
        "Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/134.0.0.0 Safari/537.36",
      ipAddress: "198.51.100.1",
      createdAt: "2026-12-23T10:00:00Z",
      expiresAt: "2027-01-23T10:00:00Z",
      isCurrent: true,
    },
    {
      id: "sess-2",
      userAgent:
        "Mozilla/5.0 (X11; Linux x86_64; rv:135.0) Gecko/20100101 Firefox/135.0",
      ipAddress: "198.51.100.2",
      createdAt: "2026-12-23T09:00:00Z",
      expiresAt: "2027-01-23T09:00:00Z",
      isCurrent: false,
    },
  ],
};

describe("AccountSecuritySection", () => {
  beforeEach(() => {
    gqlMock.mockReset();
    authMock.registerPasskey.mockReset();
    authMock.session.revalidate.mockReset();
  });

  afterEach(() => {
    cleanup();
  });

  test("renders TOTP setup with local QR SVG, requires recovery-code confirmation, and revokes other sessions", async () => {
    gqlMock.mockImplementation(
      async ({ query }: { query: { id?: string } }) => {
        const id = query?.id ?? "";
        if (id.includes("getAccountSecurity")) return initialSnapshot;
        if (id.includes("beginTotpEnrollment")) {
          return {
            beginTotpEnrollment: {
              secret: "JBSWY3DPEHPK3PXP",
              otpauthUri:
                "otpauth://totp/Myoxus:alice%40example.com?secret=JBSWY3DPEHPK3PXP&issuer=Myoxus&algorithm=SHA1&digits=6&period=30",
              issuer: "Myoxus",
            },
          };
        }
        if (id.includes("confirmTotpEnrollment")) {
          return {
            confirmTotpEnrollment: {
              recoveryCodes: ["AAAA-BBBB-CCCC", "DDDD-EEEE-FFFF"],
            },
          };
        }
        if (id.includes("revokeOtherSessions")) {
          return { revokeOtherSessions: 1 };
        }
        return {};
      },
    );

    render(
      <MyoxusUIProvider>
        <AccountSecuritySection />
      </MyoxusUIProvider>,
    );

    await waitFor(() =>
      expect(screen.getByTestId("passkey-row-pk-1").textContent).toContain(
        "Work YubiKey",
      ),
    );
    const currentRow = screen.getByTestId("active-session-row-sess-1");
    expect(currentRow.textContent).toContain("Chrome · macOS");
    expect(
      currentRow.querySelector(
        `[title="${initialSnapshot.activeSessions[0].userAgent}"]`,
      ),
    ).not.toBeNull();
    expect(screen.queryByTestId("revoke-session-sess-1")).toBeNull();

    const otherRow = screen.getByTestId("active-session-row-sess-2");
    expect(otherRow.textContent).toContain("Firefox · Linux");
    expect(
      otherRow.querySelector(
        `[title="${initialSnapshot.activeSessions[1].userAgent}"]`,
      ),
    ).not.toBeNull();
    expect(screen.getByTestId("revoke-session-sess-2")).not.toBeNull();
    expect(
      formatSessionClientLabel(
        "Mozilla/5.0 (Macintosh; Intel Mac OS X) Myoxus/1.0 Electron/35",
        "Unknown",
      ),
    ).toBe("Myoxus Desktop · macOS");

    // 1. TOTP setup opens local QR SVG + secret -> confirm -> recovery codes gated by checkbox
    fireEvent.click(screen.getByTestId("mfa-setup-button"));
    await waitFor(() =>
      expect(screen.getByTestId("totp-qr-svg").tagName.toLowerCase()).toBe(
        "svg",
      ),
    );
    expect(screen.getByTestId("totp-setup-secret").textContent).toBe(
      "JBSWY3DPEHPK3PXP",
    );

    fireEvent.change(screen.getByTestId("totp-setup-code-input"), {
      target: { value: "123456" },
    });
    fireEvent.click(screen.getByTestId("totp-setup-confirm-button"));

    await waitFor(() =>
      expect(
        screen.getByTestId("mfa-recovery-codes-modal").textContent,
      ).toContain("AAAA-BBBB-CCCC"),
    );
    const doneBtn = screen.getByTestId(
      "mfa-recovery-done-button",
    ) as HTMLButtonElement;
    expect(doneBtn.disabled).toBe(true);
    fireEvent.click(screen.getByTestId("mfa-recovery-confirm-checkbox"));
    expect(doneBtn.disabled).toBe(false);
    fireEvent.click(doneBtn);

    // 2. Revoke all other sessions invokes revokeOtherSessions mutation
    fireEvent.click(screen.getByTestId("revoke-other-sessions-button"));
    await waitFor(() =>
      expect(
        gqlMock.mock.calls.some(
          ([arg]) =>
            typeof arg?.query?.id === "string" &&
            arg.query.id.includes("revokeOtherSessions"),
        ),
      ).toBe(true),
    );
  });
});
