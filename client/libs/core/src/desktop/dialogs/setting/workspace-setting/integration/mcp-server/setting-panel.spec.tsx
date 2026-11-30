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
  mcpApiKeys$: [],
  isRevalidating$: false,
  error$: null,
  revalidate: vi.fn(),
  createMcpApiKey,
  revokeMcpApiKey: vi.fn(),
};

vi.mock("@myoxus/core/components/hooks/myoxus-async-hooks", () => ({
  useAsyncCallback: (callback: unknown) => callback,
}));

vi.mock("@myoxus/core/modules/server", () => ({
  AccessTokenService: class AccessTokenService {},
  ServerService: class ServerService {},
}));

vi.mock("@myoxus/core/modules/workspace", () => ({
  WorkspaceService: class WorkspaceService {},
}));

vi.mock("@myoxus/infra", () => ({
  useLiveData: (value: unknown) => value,
  useService: (Service: { name: string }) => {
    if (Service.name === "WorkspaceService") return workspaceService;
    if (Service.name === "ServerService") return serverService;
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
  Accordion: ({ children }: { children: ReactNode }) => <div>{children}</div>,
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
    ...props
  }: React.ButtonHTMLAttributes<HTMLButtonElement> & {
    prefix?: ReactNode;
  }) => <button {...props}>{children}</button>,
  CopyButton: ({
    children,
  }: {
    value: string;
    timeout?: number;
    children: (payload: { copied: boolean; copy: () => void }) => ReactNode;
  }) => children({ copied: false, copy: vi.fn() }),
  ErrorMessage: ({ children }: { children: ReactNode }) => (
    <div>{children}</div>
  ),
  Group: ({ children }: { children: ReactNode }) => <div>{children}</div>,
  MonoText: ({ children }: { children: ReactNode }) => <span>{children}</span>,
  notify: { error: vi.fn(), success: vi.fn() },
  SettingsControlEmpty: ({ children }: { children: ReactNode }) => (
    <div>{children}</div>
  ),
  SettingsListItemMeta: ({ children }: { children: ReactNode }) => (
    <div>{children}</div>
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
  SettingsSwitchRow: ({
    checked,
    disabled,
    label,
    onChange,
  }: {
    checked: boolean;
    disabled?: boolean;
    label: ReactNode;
    onChange: (checked: boolean) => void;
  }) => (
    <label>
      {label}
      <input
        type="checkbox"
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

afterEach(() => {
  cleanup();
  createMcpApiKey.mockClear();
  accessTokenService.revalidate.mockClear();
});

describe("MCP optional write scopes", () => {
  test("keeps workspace write off and submits each selected scope independently", async () => {
    render(<McpServerSettingPanel />);

    for (const label of [
      "read:calendar",
      "write:docs",
      "write:calendar",
      "com.myoxus.integration.mcp-server.scope.workspace-write.title",
      "calendar_events_list",
      "calendar_event_delete",
    ]) {
      expect(screen.getByText(label).textContent).toBe(label);
    }

    const calendarWrite = screen.getByLabelText(
      "com.myoxus.integration.calendar.name: com.myoxus.integration.mcp-server.scope.write.title",
    );
    const workspaceWrite = screen.getByLabelText(
      "com.myoxus.integration.mcp-server.scope.workspace-write.title",
    );
    expect((workspaceWrite as HTMLInputElement).checked).toBe(false);
    fireEvent.click(workspaceWrite);
    fireEvent.click(calendarWrite);
    fireEvent.click(
      screen.getByRole("button", {
        name: "com.myoxus.integration.mcp-server.token.create",
      }),
    );

    await waitFor(() => expect(createMcpApiKey).toHaveBeenCalledOnce());
    expect(createMcpApiKey).toHaveBeenCalledWith("mcp:workspace-1", [
      "read:workspaces",
      "read:docs",
      "read:calendar",
      "write:docs",
      "write:workspaces",
    ]);

    const configBlock = await screen.findByText(/streamable-http/);
    expect(configBlock.textContent).toContain(
      '"url": "https://myoxus.test/mcp"',
    );
    expect(configBlock.textContent).toContain('"myoxus_workspace_workspace-1"');
    expect(configBlock.textContent).not.toContain("/api/workspaces/");
  });

  test("lists real server MCP tool names and filters/rotates keys by workspace label", async () => {
    accessTokenService.mcpApiKeys$ = [
      { id: "other-key", name: "mcp:workspace-other", scopes: ["read:docs"] },
      { id: "prev-key", name: "mcp:workspace-1", scopes: ["read:docs"] },
    ] as never;

    render(<McpServerSettingPanel />);

    expect(screen.getByText("read_doc")).toBeDefined();
    expect(screen.getByText("search_docs")).toBeDefined();
    expect(screen.getByText("calendar_conflicts_check")).toBeDefined();
    expect(screen.queryByText("doc_read")).toBeNull();
    expect(screen.queryByText("doc_keyword_search")).toBeNull();
    expect(screen.queryByText("calendar_events_overlaps")).toBeNull();

    expect(screen.getByText("mcp:workspace-1")).toBeDefined();
    expect(screen.queryByText("mcp:workspace-other")).toBeNull();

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

    accessTokenService.mcpApiKeys$ = [];
    accessTokenService.revokeMcpApiKey.mockClear();
  });
});
