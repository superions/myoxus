/**
 * @vitest-environment happy-dom
 */
import {
  cleanup,
  fireEvent,
  render,
  screen,
  waitFor,
} from "@testing-library/react";
import type { ReactNode } from "react";
import { afterEach, describe, expect, test, vi } from "vitest";

const createMcpApiKey = vi.fn(async (_name: string, scopes: string[]) => ({
  id: "key-1",
  name: "mcp:workspace-1",
  key: "myoxus_test",
  scopes,
}));

const workspaceService = {
  workspace: { id: "workspace-1", name$: "Product" },
};
const serverService = { server: { baseUrl: "https://myoxus.test" } };
const accessTokenService = {
  mcpApiKeys$: [] as Array<{ id: string; name: string; scopes: string[] }>,
  isRevalidating$: false,
  error$: null as unknown,
  revalidate: vi.fn(),
  createMcpApiKey,
  revokeMcpApiKey: vi.fn(),
};
const userFeatureService = {
  userFeature: {
    isAdmin$: false as boolean | null | undefined,
    revalidate: vi.fn(),
  },
};

vi.mock("@myoxus/core/components/hooks/myoxus-async-hooks", () => ({
  useAsyncCallback: (callback: unknown) => callback,
}));

vi.mock("@myoxus/core/modules/server", () => ({
  AccessTokenService: class AccessTokenService {},
  ServerService: class ServerService {},
  UserFeatureService: class UserFeatureService {},
}));

vi.mock("@myoxus/core/modules/workspace", () => ({
  WorkspaceService: class WorkspaceService {},
}));

vi.mock("@myoxus/infra", () => ({
  useLiveData: (value: unknown) => value,
  useService: (Service: { name: string }) => {
    if (Service.name === "WorkspaceService") return workspaceService;
    if (Service.name === "ServerService") return serverService;
    if (Service.name === "UserFeatureService") return userFeatureService;
    return accessTokenService;
  },
}));

vi.mock("@myoxus/i18n", () => ({
  useI18n: () =>
    new Proxy(
      {},
      {
        get: (_target, key: string) => () => key,
      },
    ),
}));

vi.mock("@myoxus/icons/react", () => ({
  CopyIcon: () => <span aria-hidden="true" />,
  DoneIcon: () => <span aria-hidden="true" />,
  McpIcon: () => <span aria-hidden="true" />,
}));

vi.mock("../../../primitives", () => ({
  Accordion: ({
    children,
    "data-myoxus-ui-role": uiRole,
  }: {
    children: ReactNode;
    "data-myoxus-ui-role"?: string;
  }) => <div data-myoxus-ui-role={uiRole}>{children}</div>,
  AccordionControl: ({ children }: { children: ReactNode }) => (
    <div>{children}</div>
  ),
  AccordionItem: ({ children }: { children: ReactNode }) => (
    <div>{children}</div>
  ),
  AccordionPanel: ({ children }: { children: ReactNode }) => (
    <div>{children}</div>
  ),
  Badge: ({ children }: { children: ReactNode }) => <span>{children}</span>,
  Button: ({
    children,
    prefix: _prefix,
    tooltip: _tooltip,
    loading: _loading,
    variant: _variant,
    size: _size,
    ...props
  }: React.ButtonHTMLAttributes<HTMLButtonElement> & {
    prefix?: ReactNode;
    tooltip?: string;
    loading?: boolean;
    variant?: string;
    size?: string;
  }) => <button {...props}>{children}</button>,
  CopyButton: ({
    children,
  }: {
    value: string;
    timeout?: number;
    children: (payload: { copied: boolean; copy: () => void }) => ReactNode;
  }) => children({ copied: false, copy: vi.fn() }),
  Divider: () => <hr />,
  ErrorMessage: ({ children }: { children: ReactNode }) => (
    <div>{children}</div>
  ),
  Group: ({ children }: { children: ReactNode }) => <div>{children}</div>,
  MonoText: ({ children }: { children: ReactNode }) => <span>{children}</span>,
  MyoxusTitle: ({ children }: { children: ReactNode }) => <h4>{children}</h4>,
  notify: { error: vi.fn(), success: vi.fn() },
  SettingsControlEmpty: ({ children }: { children: ReactNode }) => (
    <div>{children}</div>
  ),
  SettingsListItemMeta: ({ children }: { children: ReactNode }) => (
    <div>{children}</div>
  ),
  SettingsNotice: ({ children }: { children: ReactNode }) => (
    <div role="note">{children}</div>
  ),
  SettingsSection: ({
    actions,
    children,
    title,
  }: {
    actions?: ReactNode;
    children: ReactNode;
    title?: ReactNode;
  }) => (
    <section>
      <h2>{title}</h2>
      {actions}
      {children}
    </section>
  ),
  SettingsStatusText: ({ children }: { children: ReactNode }) => (
    <div>{children}</div>
  ),
  SettingsSwitchRow: ({
    checked,
    disabled,
    label,
    onChange,
    testId,
  }: {
    checked: boolean;
    disabled?: boolean;
    label: ReactNode;
    onChange: (checked: boolean) => void;
    testId?: string;
  }) => (
    <label>
      {label}
      <input
        type="checkbox"
        data-testid={testId}
        checked={checked}
        disabled={disabled}
        onChange={(event) => onChange(event.currentTarget.checked)}
      />
    </label>
  ),
  Skeleton: () => <div>loading</div>,
  Stack: ({ children }: { children: ReactNode }) => <div>{children}</div>,
  TerminalPanel: ({ children }: { children: ReactNode }) => (
    <pre>{children}</pre>
  ),
}));

vi.mock("../setting", () => ({
  IntegrationSettingHeader: ({ name }: { name: ReactNode }) => (
    <header>{name}</header>
  ),
}));

vi.mock("@myoxus/error", () => ({
  UserFriendlyError: { fromAny: (error: unknown) => error },
}));

import { McpServerSettingPanel } from "../../../schema-ui/workspace-mcp";

function scopeSwitch(scope: string): HTMLInputElement {
  return screen.getByTestId(`mcp-scope-switch:${scope}`) as HTMLInputElement;
}

afterEach(() => {
  cleanup();
  createMcpApiKey.mockClear();
  accessTokenService.mcpApiKeys$ = [];
  accessTokenService.isRevalidating$ = false;
  accessTokenService.error$ = null;
  accessTokenService.revalidate.mockClear();
  accessTokenService.revokeMcpApiKey.mockClear();
  userFeatureService.userFeature.isAdmin$ = false;
  userFeatureService.userFeature.revalidate.mockClear();
});

describe("McpServerSettingPanel 16-scope parity", () => {
  test("defaults to least-privilege readonly scopes and submits read:workspaces + read:docs", async () => {
    render(<McpServerSettingPanel />);

    expect(accessTokenService.revalidate).toHaveBeenCalledOnce();
    expect(userFeatureService.userFeature.revalidate).toHaveBeenCalledOnce();

    expect(scopeSwitch("read:workspaces").checked).toBe(true);
    expect(scopeSwitch("read:docs").checked).toBe(true);

    for (const optionalScope of [
      "write:docs",
      "write:workspaces",
      "read:databases",
      "write:databases",
      "read:calendar",
      "write:calendar",
      "read:automations",
      "write:automations",
      "read:document_graph",
      "read:templates",
    ]) {
      expect(scopeSwitch(optionalScope).checked).toBe(false);
    }

    fireEvent.click(
      screen.getByRole("button", {
        name: "com.myoxus.integration.mcp-server.token.create",
      }),
    );

    await waitFor(() => expect(createMcpApiKey).toHaveBeenCalledOnce());
    expect(createMcpApiKey).toHaveBeenCalledWith("mcp:workspace-1", [
      "read:workspaces",
      "read:docs",
    ]);

    const configBlock = await screen.findByText(/streamable-http/);
    expect(configBlock.textContent).toContain(
      '"url": "https://myoxus.test/mcp"',
    );
    expect(configBlock.textContent).toContain('"myoxus_workspace_workspace-1"');
    expect(configBlock.textContent).toContain('"Bearer myoxus_test"');
    expect(configBlock.textContent).not.toContain("/api/workspaces/");

    const copyButton = screen.getByRole("button", {
      name: "com.myoxus.integration.mcp-server.config.copy-json",
    }) as HTMLButtonElement;
    expect(copyButton.disabled).toBe(false);
  });

  test("toggles capability scopes independently across all non-admin groups and guards empty selection", async () => {
    render(<McpServerSettingPanel />);

    // Unchecking both default read scopes blocks creation until at least one scope is chosen.
    fireEvent.click(scopeSwitch("read:workspaces"));
    fireEvent.click(scopeSwitch("read:docs"));
    const createButton = screen.getByRole("button", {
      name: "com.myoxus.integration.mcp-server.token.create",
    }) as HTMLButtonElement;
    expect(createButton.disabled).toBe(true);
    expect(
      screen.getByText(
        "com.myoxus.integration.mcp-server.scopes.empty-warning",
      ),
    ).toBeDefined();

    // Re-enable base reads and opt in across Documents, Workspaces/Git Sync, Databases, Calendar, Automations, Graph & Templates.
    for (const scope of [
      "read:workspaces",
      "write:workspaces",
      "read:docs",
      "write:docs",
      "read:databases",
      "write:databases",
      "read:document_graph",
      "read:templates",
      "read:automations",
      "write:automations",
      "read:calendar",
      "write:calendar",
    ]) {
      fireEvent.click(scopeSwitch(scope));
    }

    expect(createButton.disabled).toBe(false);
    fireEvent.click(createButton);

    await waitFor(() => expect(createMcpApiKey).toHaveBeenCalledOnce());
    expect(createMcpApiKey).toHaveBeenCalledWith("mcp:workspace-1", [
      "read:workspaces",
      "write:workspaces",
      "read:docs",
      "write:docs",
      "read:databases",
      "write:databases",
      "read:document_graph",
      "read:templates",
      "read:automations",
      "write:automations",
      "read:calendar",
      "write:calendar",
    ]);
  });

  test("fails closed for non-admin and loading admin states by hiding users/organization scopes", () => {
    for (const adminState of [false, null, undefined] as const) {
      userFeatureService.userFeature.isAdmin$ = adminState;
      render(<McpServerSettingPanel />);

      for (const adminScope of [
        "read:users",
        "write:users",
        "read:organization",
        "write:organization",
      ]) {
        expect(
          screen.queryByTestId(`mcp-scope-switch:${adminScope}`),
        ).toBeNull();
      }
      expect(
        screen.queryByText(
          "com.myoxus.integration.mcp-server.scope-group.admin.warning",
        ),
      ).toBeNull();
      expect(screen.queryByText(/user_list/)).toBeNull();
      expect(screen.queryByText(/organization_unit_list/)).toBeNull();

      cleanup();
    }
  });

  test("renders admin-only Users & Organization section for active global admins with opt-in defaults", async () => {
    userFeatureService.userFeature.isAdmin$ = true;
    render(<McpServerSettingPanel />);

    expect(
      screen.getByText(
        "com.myoxus.integration.mcp-server.scope-group.admin.warning",
      ),
    ).toBeDefined();

    for (const adminScope of [
      "read:users",
      "write:users",
      "read:organization",
      "write:organization",
    ]) {
      expect(scopeSwitch(adminScope).checked).toBe(false);
    }

    // Admin capability tools appear in the overview only for global admins.
    expect(screen.getByText(/user_list/)).toBeDefined();
    expect(screen.getByText(/organization_unit_list/)).toBeDefined();

    fireEvent.click(scopeSwitch("read:users"));
    fireEvent.click(scopeSwitch("write:organization"));

    fireEvent.click(
      screen.getByRole("button", {
        name: "com.myoxus.integration.mcp-server.token.create",
      }),
    );

    await waitFor(() => expect(createMcpApiKey).toHaveBeenCalledOnce());
    expect(createMcpApiKey).toHaveBeenCalledWith("mcp:workspace-1", [
      "read:workspaces",
      "read:docs",
      "read:users",
      "write:organization",
    ]);
  });

  test("filters keys by workspace label, redacts existing secrets, rotates with updated scopes, and lists canonical server tools", async () => {
    accessTokenService.mcpApiKeys$ = [
      { id: "other-key", name: "mcp:workspace-other", scopes: ["read:docs"] },
      {
        id: "prev-key",
        name: "mcp:workspace-1",
        scopes: ["read:workspaces", "read:docs"],
      },
    ];

    render(<McpServerSettingPanel />);

    // Categorized capability overview lists real canonical server MCP tool names, never retired legacy names.
    for (const canonicalTool of [
      /read_doc/,
      /search_docs/,
      /presentation_create/,
      /workbook_edit/,
      /database_query/,
      /calendar_events_list/,
      /calendar_conflicts_check/,
      /calendar_event_delete/,
      /automation_create/,
      /git_sync_trigger/,
      /document_graph_read/,
      /template_suggestions/,
    ]) {
      expect(screen.getByText(canonicalTool)).toBeDefined();
    }
    expect(screen.queryByText(/\bdoc_read\b/)).toBeNull();
    expect(screen.queryByText(/\bdoc_keyword_search\b/)).toBeNull();
    expect(screen.queryByText(/\bcalendar_events_overlaps\b/)).toBeNull();

    expect(screen.getByText("mcp:workspace-1")).toBeDefined();
    expect(screen.queryByText("mcp:workspace-other")).toBeNull();

    // Existing key secret is redacted and Copy JSON stays disabled until rotated.
    const redactedConfig = screen.getByText(/streamable-http/);
    expect(redactedConfig.textContent).toContain('"Bearer [REDACTED]"');
    const copyButton = screen.getByRole("button", {
      name: "com.myoxus.integration.mcp-server.config.copy-json",
    }) as HTMLButtonElement;
    expect(copyButton.disabled).toBe(true);

    // Users can update scopes and rotate directly.
    fireEvent.click(scopeSwitch("write:workspaces"));
    fireEvent.click(scopeSwitch("read:databases"));

    fireEvent.click(
      screen.getByRole("button", {
        name: "com.myoxus.integration.mcp-server.token.create",
      }),
    );

    await waitFor(() =>
      expect(accessTokenService.revokeMcpApiKey).toHaveBeenCalledWith(
        "prev-key",
      ),
    );
    expect(createMcpApiKey).toHaveBeenCalledOnce();
    expect(createMcpApiKey).toHaveBeenCalledWith("mcp:workspace-1", [
      "read:workspaces",
      "write:workspaces",
      "read:docs",
      "read:databases",
    ]);

    await waitFor(() => {
      expect(screen.getByText(/streamable-http/).textContent).toContain(
        '"Bearer myoxus_test"',
      );
    });
    expect(copyButton.disabled).toBe(false);
  });
});
