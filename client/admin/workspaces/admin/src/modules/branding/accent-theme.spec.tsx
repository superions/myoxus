/** @vitest-environment happy-dom */
import {
  getUserPreferencesQuery,
  updateUserPreferencesMutation,
} from "@myoxus/graphql";
import { MyoxusUIProvider } from "@myoxus/ui-facade/provider";
import {
  cleanup,
  fireEvent,
  render,
  screen,
  waitFor,
} from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, test, vi } from "vitest";

const useQueryMock = vi.fn();
const useMutationMock = vi.fn();
const triggerMutationMock = vi.fn();
const swrMutateMock = vi.fn();
const useThemeMock = vi.fn();
const setThemeMock = vi.fn();
const notifyErrorMock = vi.fn();
const notifySuccessMock = vi.fn();

vi.mock("../../use-query", () => ({
  ADMIN_GRAPHQL_CACHE_NAMESPACE: "admin-graphql",
  useQuery: (...args: unknown[]) => useQueryMock(...args),
}));

vi.mock("../../use-mutation", () => ({
  useMutation: (...args: unknown[]) => useMutationMock(...args),
}));

vi.mock("swr", async (importOriginal) => {
  const actual = await importOriginal<typeof import("swr")>();
  return {
    ...actual,
    useSWRConfig: () => ({
      mutate: swrMutateMock,
    }),
  };
});

vi.mock("../common", () => ({
  useCurrentUser: () => ({
    id: "admin-1",
    email: "admin@example.invalid",
    name: "Admin User",
    avatarUrl: null,
  }),
  useRevalidateCurrentUser: () => vi.fn().mockResolvedValue(undefined),
}));

vi.mock("@myoxus/ui-facade", async (importOriginal) => {
  const actual = await importOriginal<typeof import("@myoxus/ui-facade")>();
  return {
    ...actual,
    notify: {
      ...actual.notify,
      error: (...args: unknown[]) => notifyErrorMock(...args),
      success: (...args: unknown[]) => notifySuccessMock(...args),
    },
  };
});

vi.mock("@myoxus/ui-facade/provider", async (importOriginal) => {
  const actual =
    await importOriginal<typeof import("@myoxus/ui-facade/provider")>();
  return {
    ...actual,
    useMyoxusTheme: () => useThemeMock(),
  };
});

import { UserDropdown } from "../nav/user-dropdown";
import { AdminColorModeSync } from "./accent-theme";

function preferencesResponse(colorMode: string | null = "system") {
  return {
    data: {
      currentUser: {
        preferences: {
          updatedAt: "2026-12-26T10:00:00Z",
          values: { colorMode },
          effectiveValues: { colorMode },
        },
      },
    },
  };
}

describe("AdminColorModeSync", () => {
  beforeEach(() => {
    useQueryMock.mockReset();
    useThemeMock.mockReset();
    setThemeMock.mockReset();
    useThemeMock.mockReturnValue({
      theme: "system",
      resolvedTheme: "light",
      setTheme: setThemeMock,
    });
    useQueryMock.mockReturnValue(preferencesResponse("system"));
  });

  afterEach(cleanup);

  test("queries getUserPreferencesQuery with revalidateOnFocus and syncs dark, light, and system modes", async () => {
    useQueryMock.mockReturnValue(preferencesResponse("dark"));
    const { rerender } = render(<AdminColorModeSync />);

    expect(useQueryMock).toHaveBeenCalledWith(
      { query: getUserPreferencesQuery },
      { revalidateOnFocus: true },
    );
    await waitFor(() => {
      expect(setThemeMock).toHaveBeenCalledWith("dark");
    });

    setThemeMock.mockClear();
    useThemeMock.mockReturnValue({
      theme: "dark",
      resolvedTheme: "dark",
      setTheme: setThemeMock,
    });
    useQueryMock.mockReturnValue(preferencesResponse("system"));
    rerender(<AdminColorModeSync />);

    await waitFor(() => {
      expect(setThemeMock).toHaveBeenCalledWith("system");
    });

    setThemeMock.mockClear();
    useThemeMock.mockReturnValue({
      theme: "system",
      resolvedTheme: "light",
      setTheme: setThemeMock,
    });
    useQueryMock.mockReturnValue(preferencesResponse("light"));
    rerender(<AdminColorModeSync />);

    await waitFor(() => {
      expect(setThemeMock).toHaveBeenCalledWith("light");
    });
  });

  test("does not revert an in-flight optimistic local theme click while server preference has not changed", async () => {
    useThemeMock.mockReturnValue({
      theme: "light",
      resolvedTheme: "light",
      setTheme: setThemeMock,
    });
    useQueryMock.mockReturnValue(preferencesResponse("light"));

    const { rerender } = render(<AdminColorModeSync />);
    expect(setThemeMock).not.toHaveBeenCalled();

    // User clicks Dark in UserDropdown before the mutation response updates SWR.
    useThemeMock.mockReturnValue({
      theme: "dark",
      resolvedTheme: "dark",
      setTheme: setThemeMock,
    });
    rerender(<AdminColorModeSync />);
    expect(setThemeMock).not.toHaveBeenCalled();

    // Subsequent external focus revalidation from Browser Web still applies.
    useQueryMock.mockReturnValue(preferencesResponse("system"));
    rerender(<AdminColorModeSync />);
    await waitFor(() => {
      expect(setThemeMock).toHaveBeenCalledWith("system");
    });
  });
});

describe("UserDropdown color mode persistence", () => {
  beforeEach(() => {
    useMutationMock.mockReset();
    triggerMutationMock.mockReset();
    swrMutateMock.mockReset();
    useThemeMock.mockReset();
    setThemeMock.mockReset();
    notifyErrorMock.mockReset();
    notifySuccessMock.mockReset();

    useThemeMock.mockReturnValue({
      theme: "light",
      resolvedTheme: "light",
      setTheme: setThemeMock,
    });
    triggerMutationMock.mockResolvedValue({
      updatePreferences: {
        updatedAt: "2026-12-26T10:05:00Z",
        values: { colorMode: "dark" },
        effectiveValues: { colorMode: "dark" },
      },
    });
    useMutationMock.mockReturnValue({
      trigger: triggerMutationMock,
      isMutating: false,
    });
    swrMutateMock.mockResolvedValue(undefined);
  });

  afterEach(cleanup);

  test("persists selected color mode via updateUserPreferencesMutation and updates SWR cache", async () => {
    render(
      <MyoxusUIProvider>
        <UserDropdown isCollapsed={true} />
      </MyoxusUIProvider>,
    );

    expect(useMutationMock).toHaveBeenCalledWith({
      mutation: updateUserPreferencesMutation,
    });

    fireEvent.click(screen.getByRole("button", { name: "Open user menu" }));
    const modeTrigger = await screen.findByTestId(
      "admin-user-color-mode-trigger",
    );
    fireEvent.mouseEnter(modeTrigger);
    fireEvent.click(modeTrigger);

    const darkOption = await screen.findByTestId("admin-user-color-mode-dark");
    fireEvent.click(darkOption);

    expect(setThemeMock).toHaveBeenCalledWith("dark");
    await waitFor(() => {
      expect(triggerMutationMock).toHaveBeenCalledWith({
        input: { colorMode: "dark" },
      });
    });
    await waitFor(() => {
      expect(swrMutateMock).toHaveBeenCalled();
    });
    const [matcher, updater, options] = swrMutateMock.mock.calls[0];
    expect(
      matcher(["admin-graphql", getUserPreferencesQuery.id, undefined]),
    ).toBe(true);
    expect(matcher(["admin-graphql", "otherQuery", undefined])).toBe(false);
    expect(
      updater({
        currentUser: {
          preferences: { effectiveValues: { colorMode: "light" } },
        },
      }),
    ).toMatchObject({
      currentUser: {
        preferences: { effectiveValues: { colorMode: "dark" } },
      },
    });
    expect(options).toEqual({ revalidate: true });
    expect(notifyErrorMock).not.toHaveBeenCalled();
  });

  test("rolls back optimistic mode and notifies on persistence failure", async () => {
    triggerMutationMock.mockRejectedValue(
      new Error("Preferences write failed"),
    );

    render(
      <MyoxusUIProvider>
        <UserDropdown isCollapsed={true} />
      </MyoxusUIProvider>,
    );

    fireEvent.click(screen.getByRole("button", { name: "Open user menu" }));
    const modeTrigger = await screen.findByTestId(
      "admin-user-color-mode-trigger",
    );
    fireEvent.mouseEnter(modeTrigger);
    fireEvent.click(modeTrigger);

    const systemOption = await screen.findByTestId(
      "admin-user-color-mode-system",
    );
    fireEvent.click(systemOption);

    expect(setThemeMock).toHaveBeenNthCalledWith(1, "system");
    await waitFor(() => {
      expect(setThemeMock).toHaveBeenNthCalledWith(2, "light");
    });
    expect(swrMutateMock).toHaveBeenCalled();
    expect(notifyErrorMock).toHaveBeenCalledWith({
      title: "Preferences write failed",
    });
  });

  test("rapid double-click failure rolls back to pre-flight baseline instead of an uncommitted optimistic mode", async () => {
    let rejectFirst!: (err: Error) => void;
    let rejectSecond!: (err: Error) => void;
    triggerMutationMock
      .mockImplementationOnce(
        () =>
          new Promise((_, reject) => {
            rejectFirst = reject;
          }),
      )
      .mockImplementationOnce(
        () =>
          new Promise((_, reject) => {
            rejectSecond = reject;
          }),
      );

    let currentTheme = "light";
    useThemeMock.mockImplementation(() => ({
      theme: currentTheme,
      resolvedTheme: currentTheme,
      setTheme: (next: string) => {
        currentTheme = next;
        setThemeMock(next);
      },
    }));

    const { rerender } = render(
      <MyoxusUIProvider>
        <UserDropdown isCollapsed={true} />
      </MyoxusUIProvider>,
    );

    fireEvent.click(screen.getByRole("button", { name: "Open user menu" }));
    const modeTrigger = await screen.findByTestId(
      "admin-user-color-mode-trigger",
    );
    fireEvent.mouseEnter(modeTrigger);
    fireEvent.click(modeTrigger);
    fireEvent.click(await screen.findByTestId("admin-user-color-mode-dark"));

    rerender(
      <MyoxusUIProvider>
        <UserDropdown isCollapsed={true} />
      </MyoxusUIProvider>,
    );

    fireEvent.click(screen.getByRole("button", { name: "Open user menu" }));
    const modeTrigger2 = await screen.findByTestId(
      "admin-user-color-mode-trigger",
    );
    fireEvent.mouseEnter(modeTrigger2);
    fireEvent.click(modeTrigger2);
    fireEvent.click(await screen.findByTestId("admin-user-color-mode-system"));

    rejectFirst(new Error("First failed"));
    rejectSecond(new Error("Second failed"));

    await waitFor(() => {
      expect(setThemeMock).toHaveBeenLastCalledWith("light");
    });
    expect(currentTheme).toBe("light");
    expect(swrMutateMock).toHaveBeenCalled();
    expect(notifyErrorMock).toHaveBeenCalledTimes(1);
  });

  test("does not flicker when initial query settles mid-write and rolls back to authoritative server mode on failure", async () => {
    let rejectWrite!: (err: Error) => void;
    triggerMutationMock.mockImplementationOnce(
      () =>
        new Promise((_, reject) => {
          rejectWrite = reject;
        }),
    );

    // Boot: localStorage holds stale "light" while initial query is still loading.
    let currentTheme = "light";
    useThemeMock.mockImplementation(() => ({
      theme: currentTheme,
      resolvedTheme: currentTheme,
      setTheme: (next: string) => {
        currentTheme = next;
        setThemeMock(next);
      },
    }));
    useQueryMock.mockReturnValue({ data: undefined });

    const { rerender } = render(
      <MyoxusUIProvider>
        <AdminColorModeSync />
        <UserDropdown isCollapsed={true} />
      </MyoxusUIProvider>,
    );

    fireEvent.click(screen.getByRole("button", { name: "Open user menu" }));
    const modeTrigger = await screen.findByTestId(
      "admin-user-color-mode-trigger",
    );
    fireEvent.mouseEnter(modeTrigger);
    fireEvent.click(modeTrigger);
    fireEvent.click(await screen.findByTestId("admin-user-color-mode-dark"));
    expect(currentTheme).toBe("dark");

    // Initial server preferences arrive with "system" while "dark" write is in flight.
    useQueryMock.mockReturnValue(preferencesResponse("system"));
    rerender(
      <MyoxusUIProvider>
        <AdminColorModeSync />
        <UserDropdown isCollapsed={true} />
      </MyoxusUIProvider>,
    );
    // Must not flicker back to "system" mid-write.
    expect(currentTheme).toBe("dark");

    // Write fails: must roll back to server's authoritative "system", not stale "light".
    rejectWrite(new Error("Offline"));
    await waitFor(() => {
      expect(currentTheme).toBe("system");
    });
  });

  test("suppresses post-unmount rollback, toast, and cache writes when session unmounts mid-flight", async () => {
    let rejectWrite!: (err: Error) => void;
    triggerMutationMock.mockImplementationOnce(
      () =>
        new Promise((_, reject) => {
          rejectWrite = reject;
        }),
    );

    const { unmount } = render(
      <MyoxusUIProvider>
        <UserDropdown isCollapsed={true} />
      </MyoxusUIProvider>,
    );

    fireEvent.click(screen.getByRole("button", { name: "Open user menu" }));
    const modeTrigger = await screen.findByTestId(
      "admin-user-color-mode-trigger",
    );
    fireEvent.mouseEnter(modeTrigger);
    fireEvent.click(modeTrigger);
    fireEvent.click(await screen.findByTestId("admin-user-color-mode-dark"));
    expect(setThemeMock).toHaveBeenCalledTimes(1);

    unmount();
    rejectWrite(new Error("Unauthorized"));
    await new Promise((resolve) => setTimeout(resolve, 20));

    expect(setThemeMock).toHaveBeenCalledTimes(1);
    expect(notifyErrorMock).not.toHaveBeenCalled();
    expect(swrMutateMock).not.toHaveBeenCalled();
  });
});
