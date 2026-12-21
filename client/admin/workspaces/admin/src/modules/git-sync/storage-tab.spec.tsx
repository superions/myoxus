import { type ReactElement, useState } from "react";
/** @vitest-environment happy-dom */
import { MyoxusUIProvider } from "@myoxus/ui-facade/provider";
import {
  cleanup,
  fireEvent,
  render,
  screen,
  waitFor,
  within,
} from "@testing-library/react";

import { afterEach, beforeEach, describe, expect, test, vi } from "vitest";

// Mocks

const storageUsageMutate = vi.fn().mockResolvedValue(undefined);
let mockStorageUsageState: {
  data?: {
    gitSyncStorageUsage: {
      totalBytes: number;
      repoCount: number;
      freeBytes: number;
      capacityBytes: number;
      limitBytes: number;
      usagePercent: number;
    };
  };
  isLoading: boolean;
  error?: Error;
} = {
  data: {
    gitSyncStorageUsage: {
      totalBytes: 200 * 1024 * 1024,
      repoCount: 5,
      freeBytes: 3000 * 1024 * 1024,
      capacityBytes: 10_000 * 1024 * 1024,
      limitBytes: 1024 * 1024 * 1024,
      usagePercent: 19.53,
    },
  },
  isLoading: false,
};

vi.mock("../../use-query", () => ({
  useQuery: () => ({
    ...mockStorageUsageState,
    mutate: storageUsageMutate,
  }),
}));

// Import after mocks

import type { GitSyncTabProps } from "./index";
import { selectMantineOption } from "../../__tests__/test-utils";
import { StorageTab } from "./storage-tab";

function renderWithFacade(ui: ReactElement) {
  return render(<MyoxusUIProvider>{ui}</MyoxusUIProvider>);
}

const editableRuntimeFields = new Proxy(
  {},
  {
    get: () => ({
      editable: true,
      databaseWritable: true,
      winningSource: "DATABASE",
      requiresRestart: false,
      sensitive: false,
    }),
  },
) as GitSyncTabProps["configFieldStates"];

// Helpers

function makeProps(overrides?: Partial<GitSyncTabProps>): GitSyncTabProps {
  return {
    appConfig: {
      git_sync: {
        repo_base_dir: "/data/git-mirrors",
        max_mirror_storage_mb: 1024,
        min_free_disk_mb: 500,
      },
    },
    patchedAppConfig: {
      git_sync: {
        repo_base_dir: "/data/git-mirrors",
        max_mirror_storage_mb: 1024,
        min_free_disk_mb: 500,
      },
    },
    schema: {
      modules: [
        {
          module: "git_sync",
          groups: [
            {
              fields: [
                {
                  path: "git_sync.max_mirror_storage_mb",
                  key: "max_mirror_storage_mb",
                  valueType: "Number",
                  databaseWritable: true,
                  min: 0,
                  max: null,
                },
                {
                  path: "git_sync.min_free_disk_mb",
                  key: "min_free_disk_mb",
                  valueType: "Number",
                  databaseWritable: true,
                  min: 0,
                  max: null,
                },
              ],
            },
          ],
        },
      ],
    } as never,
    onUpdate: vi.fn(),
    onSaveGroup: vi.fn().mockResolvedValue(undefined),
    onResetGroup: vi.fn(),
    isGroupDirty: vi.fn().mockReturnValue(false),
    isGroupSaving: vi.fn().mockReturnValue(false),
    getGroupVersion: vi.fn().mockReturnValue(0),
    configFieldStates: editableRuntimeFields,
    ...overrides,
    fieldErrorsByPath: overrides?.fieldErrorsByPath ?? {},
  };
}

// Tests

describe("StorageTab", () => {
  beforeEach(() => {
    storageUsageMutate.mockClear();
    mockStorageUsageState = {
      data: {
        gitSyncStorageUsage: {
          totalBytes: 200 * 1024 * 1024,
          repoCount: 5,
          freeBytes: 3000 * 1024 * 1024,
          capacityBytes: 10_000 * 1024 * 1024,
          limitBytes: 1024 * 1024 * 1024,
          usagePercent: 19.53,
        },
      },
      isLoading: false,
    };
  });

  afterEach(() => {
    cleanup();
  });

  test("projects asynchronously loaded server values into mounted size controls", () => {
    const emptyProps = makeProps({
      appConfig: { git_sync: {} },
      patchedAppConfig: { git_sync: {} },
    });
    const view = renderWithFacade(<StorageTab {...emptyProps} />);

    expect(
      (
        within(
          screen.getByTestId("field-git_sync/max_mirror_storage_mb"),
        ).getByRole("spinbutton") as HTMLInputElement
      ).value,
    ).toBe("");

    view.rerender(
      <MyoxusUIProvider>
        <StorageTab {...makeProps()} />
      </MyoxusUIProvider>,
    );

    expect(
      (
        within(
          screen.getByTestId("field-git_sync/max_mirror_storage_mb"),
        ).getByRole("spinbutton") as HTMLInputElement
      ).value,
    ).toBe("1024");
    expect(
      (
        within(screen.getByTestId("field-git_sync/min_free_disk_mb")).getByRole(
          "spinbutton",
        ) as HTMLInputElement
      ).value,
    ).toBe("500 MB");
    expect(
      within(screen.getByTestId("field-git_sync/min_free_disk_mb"))
        .getByRole("spinbutton")
        .getAttribute("aria-valuenow"),
    ).toBe("500");
  });

  test("renders live getGitSyncStorageUsage telemetry, high usage badge, loading, and error states", async () => {
    renderWithFacade(<StorageTab {...makeProps()} />);
    expect(screen.getByText("Mirror storage usage")).not.toBeNull();
    expect(screen.getByText(/200 MB \/ 1024 MB used \(20%\)/)).not.toBeNull();
    expect(screen.getByText(/3000 MB free on filesystem/)).not.toBeNull();
    expect(screen.getByText(/Mirror repositories: 5/)).not.toBeNull();
    expect(screen.queryByText("High usage")).toBeNull();

    cleanup();
    mockStorageUsageState = {
      data: {
        gitSyncStorageUsage: {
          totalBytes: 85 * 1024 * 1024,
          repoCount: 3,
          freeBytes: 100 * 1024 * 1024,
          capacityBytes: 1000 * 1024 * 1024,
          limitBytes: 100 * 1024 * 1024,
          usagePercent: 85,
        },
      },
      isLoading: false,
    };
    renderWithFacade(<StorageTab {...makeProps()} />);
    expect(screen.getByText("High usage")).not.toBeNull();
    expect(screen.getByText(/85 MB \/ 100 MB used \(85%\)/)).not.toBeNull();
    expect(screen.getByText(/Mirror repositories: 3$/)).not.toBeNull();

    cleanup();
    mockStorageUsageState = {
      data: {
        gitSyncStorageUsage: {
          totalBytes: 4096,
          repoCount: 1,
          freeBytes: 256 * 1024 * 1024,
          capacityBytes: 1000 * 1024 * 1024,
          limitBytes: 0,
          usagePercent: 0,
        },
      },
      isLoading: false,
    };
    renderWithFacade(<StorageTab {...makeProps()} />);
    expect(screen.getByText(/0\.01 MB used \(unlimited\)/)).not.toBeNull();
    expect(screen.queryByText("High usage")).toBeNull();

    cleanup();
    mockStorageUsageState = {
      data: {
        gitSyncStorageUsage: {
          totalBytes: 200 * 1024 * 1024,
          repoCount: 5,
          freeBytes: 3000 * 1024 * 1024,
          capacityBytes: 10_000 * 1024 * 1024,
          limitBytes: 1024 * 1024 * 1024,
          usagePercent: 19.53,
        },
      },
      isLoading: false,
      error: new Error("revalidation failed"),
    };
    renderWithFacade(<StorageTab {...makeProps()} />);
    expect(screen.queryByText("revalidation failed")).toBeNull();
    fireEvent.click(
      screen.getByRole("button", { name: "Reload server values" }),
    );
    await waitFor(() => expect(storageUsageMutate).toHaveBeenCalledOnce());

    cleanup();
    mockStorageUsageState = { data: undefined, isLoading: true };
    renderWithFacade(<StorageTab {...makeProps()} />);
    expect(screen.getByText("Loading...")).not.toBeNull();

    cleanup();
    storageUsageMutate.mockClear();
    mockStorageUsageState = {
      data: undefined,
      isLoading: false,
      error: new Error("storage telemetry unavailable"),
    };
    renderWithFacade(<StorageTab {...makeProps()} />);
    expect(screen.queryByText("storage telemetry unavailable")).toBeNull();
    fireEvent.click(
      screen.getByRole("button", { name: "Reload server values" }),
    );
    await waitFor(() => expect(storageUsageMutate).toHaveBeenCalledOnce());
  });

  test("dirty save and cancel actions target the gitSync config group", () => {
    const onSaveGroup = vi.fn().mockResolvedValue(undefined);
    const onResetGroup = vi.fn();
    renderWithFacade(
      <StorageTab
        {...makeProps({
          isGroupDirty: () => true,
          onSaveGroup,
          onResetGroup,
        })}
      />,
    );

    const saveBtn = screen.getByRole("button", { name: "Save" });
    expect((saveBtn as HTMLButtonElement).disabled).toBe(false);
    fireEvent.click(saveBtn);
    expect(onSaveGroup).toHaveBeenCalledWith("git_sync");

    fireEvent.click(screen.getByRole("button", { name: "Cancel" }));
    expect(onResetGroup).toHaveBeenCalledWith("git_sync");
  });

  test("disables Save and renders inline bound errors for negative max_mirror_storage_mb and min_free_disk_mb", async () => {
    const onUpdate = vi.fn();
    renderWithFacade(
      <StorageTab
        {...makeProps({
          isGroupDirty: () => true,
          onUpdate,
        })}
      />,
    );

    const saveBtn = screen.getByRole("button", {
      name: "Save",
    }) as HTMLButtonElement;
    expect(saveBtn.disabled).toBe(false);

    const maxStorageField = screen.getByTestId(
      "field-git_sync/max_mirror_storage_mb",
    );
    const maxStorageInput = within(maxStorageField).getByRole(
      "spinbutton",
    ) as HTMLInputElement;
    fireEvent.change(maxStorageInput, { target: { value: "-10" } });

    expect(
      within(maxStorageField).getByText("Must be at least 0"),
    ).toBeInstanceOf(HTMLElement);
    expect(maxStorageInput.getAttribute("aria-invalid")).toBe("true");
    await waitFor(() => expect(saveBtn.disabled).toBe(true));

    fireEvent.change(maxStorageInput, { target: { value: "512" } });
    expect(
      within(maxStorageField).queryByText("Must be at least 0"),
    ).toBeNull();
    await waitFor(() => expect(saveBtn.disabled).toBe(false));

    const minFreeField = screen.getByTestId("field-git_sync/min_free_disk_mb");
    const minFreeInput = within(minFreeField).getByRole(
      "spinbutton",
    ) as HTMLInputElement;
    fireEvent.change(minFreeInput, { target: { value: "-5" } });

    expect(within(minFreeField).getByText("Must be at least 0")).toBeInstanceOf(
      HTMLElement,
    );
    expect(minFreeInput.getAttribute("aria-invalid")).toBe("true");
    await waitFor(() => expect(saveBtn.disabled).toBe(true));

    fireEvent.change(minFreeInput, { target: { value: "100" } });
    expect(within(minFreeField).queryByText("Must be at least 0")).toBeNull();
    await waitFor(() => expect(saveBtn.disabled).toBe(false));
  });

  test("stateful edits switch negative errors to required when cleared, disable Save on empty input, and round GB conversions to integer MB", async () => {
    const onUpdateSpy = vi.fn();

    function StatefulStorageTab() {
      const [gitSyncConfig, setGitSyncConfig] = useState<
        Record<string, unknown>
      >({
        repo_base_dir: "/data/git-mirrors",
        max_mirror_storage_mb: 1024,
        min_free_disk_mb: 500,
      });

      const props = makeProps({
        isGroupDirty: () => true,
        patchedAppConfig: { git_sync: gitSyncConfig },
        onUpdate: (path, value) => {
          onUpdateSpy(path, value);
          const key = path.split("/")[1];
          if (key) {
            setGitSyncConfig((prev) => ({ ...prev, [key]: value }));
          }
        },
      });

      return <StorageTab {...props} />;
    }

    renderWithFacade(<StatefulStorageTab />);

    const saveBtn = screen.getByRole("button", {
      name: "Save",
    }) as HTMLButtonElement;
    expect(saveBtn.disabled).toBe(false);

    const maxStorageField = screen.getByTestId(
      "field-git_sync/max_mirror_storage_mb",
    );
    const maxStorageInput = within(maxStorageField).getByRole(
      "spinbutton",
    ) as HTMLInputElement;

    // 1. Negative MB -> clear to "" switches error from minValue to Required and keeps Save disabled
    fireEvent.change(maxStorageInput, { target: { value: "-10" } });
    expect(onUpdateSpy).toHaveBeenLastCalledWith(
      "git_sync/max_mirror_storage_mb",
      -10,
    );
    expect(
      within(maxStorageField).getByText("Must be at least 0"),
    ).toBeInstanceOf(HTMLElement);
    await waitFor(() => expect(saveBtn.disabled).toBe(true));

    fireEvent.change(maxStorageInput, { target: { value: "" } });
    expect(
      within(maxStorageField).queryByText("Must be at least 0"),
    ).toBeNull();
    expect(within(maxStorageField).getByText("Required")).toBeInstanceOf(
      HTMLElement,
    );
    expect(maxStorageInput.getAttribute("aria-invalid")).toBe("true");
    await waitFor(() => expect(saveBtn.disabled).toBe(true));

    // Bare "-" keeps Required error and disabled Save without updating config
    onUpdateSpy.mockClear();
    fireEvent.change(maxStorageInput, { target: { value: "-" } });
    expect(onUpdateSpy).not.toHaveBeenCalled();
    expect(within(maxStorageField).getByText("Required")).toBeInstanceOf(
      HTMLElement,
    );
    await waitFor(() => expect(saveBtn.disabled).toBe(true));

    // Restore valid MB value -> clears Required and re-enables Save
    fireEvent.change(maxStorageInput, { target: { value: "1024" } });
    expect(onUpdateSpy).toHaveBeenLastCalledWith(
      "git_sync/max_mirror_storage_mb",
      1024,
    );
    expect(within(maxStorageField).queryByText("Required")).toBeNull();
    expect(
      within(maxStorageField).queryByText("Must be at least 0"),
    ).toBeNull();
    await waitFor(() => expect(saveBtn.disabled).toBe(false));

    // 2. Clearing a valid input disables Save until restored
    const minFreeField = screen.getByTestId("field-git_sync/min_free_disk_mb");
    const minFreeInput = within(minFreeField).getByRole(
      "spinbutton",
    ) as HTMLInputElement;
    fireEvent.change(minFreeInput, { target: { value: "" } });
    expect(within(minFreeField).getByText("Required")).toBeInstanceOf(
      HTMLElement,
    );
    expect(minFreeInput.getAttribute("aria-invalid")).toBe("true");
    await waitFor(() => expect(saveBtn.disabled).toBe(true));

    fireEvent.change(minFreeInput, { target: { value: "256" } });
    expect(within(minFreeField).queryByText("Required")).toBeNull();
    await waitFor(() => expect(saveBtn.disabled).toBe(false));

    // 3. GB-mode conversion emits clean integer MB values (0.5 GB -> 512, 0.1 GB -> 102)
    const unitSelect = within(maxStorageField).getByRole("combobox", {
      name: "Size unit",
    });
    selectMantineOption(unitSelect, "GB");

    fireEvent.change(maxStorageInput, { target: { value: "0.5" } });
    expect(onUpdateSpy).toHaveBeenLastCalledWith(
      "git_sync/max_mirror_storage_mb",
      512,
    );
    await waitFor(() => expect(saveBtn.disabled).toBe(false));

    fireEvent.change(maxStorageInput, { target: { value: "0.1" } });
    expect(onUpdateSpy).toHaveBeenLastCalledWith(
      "git_sync/max_mirror_storage_mb",
      102,
    );
    expect(maxStorageInput.value).toBe("0.1");
    await waitFor(() => expect(saveBtn.disabled).toBe(false));

    selectMantineOption(unitSelect, "MB");
    expect(maxStorageInput.value).toBe("102");
  });

  test("read-only out-of-bounds max_mirror_storage_mb displays its warning without disabling Save for unrelated edits", async () => {
    const onUpdateSpy = vi.fn();
    const onSaveGroup = vi.fn().mockResolvedValue(undefined);
    const readOnlyMaxStorageStates = new Proxy(
      {},
      {
        get: (_target, prop) => ({
          editable: prop !== "git_sync.max_mirror_storage_mb",
          databaseWritable: true,
          winningSource:
            prop === "git_sync.max_mirror_storage_mb" ? "ENV" : "DATABASE",
          requiresRestart: false,
          sensitive: false,
        }),
      },
    ) as GitSyncTabProps["configFieldStates"];

    function StatefulReadOnlyStorageTab() {
      const [gitSyncConfig, setGitSyncConfig] = useState<
        Record<string, unknown>
      >({
        repo_base_dir: "/data/git-mirrors",
        max_mirror_storage_mb: -5,
        min_free_disk_mb: 500,
      });
      const [updates, setUpdates] = useState<
        Record<string, { from: unknown; to: unknown }>
      >({});

      return (
        <StorageTab
          {...makeProps({
            appConfig: {
              git_sync: {
                repo_base_dir: "/data/git-mirrors",
                max_mirror_storage_mb: -5,
                min_free_disk_mb: 500,
              },
            },
            patchedAppConfig: { git_sync: gitSyncConfig },
            configFieldStates: readOnlyMaxStorageStates,
            updates,
            isGroupDirty: () => Object.keys(updates).length > 0,
            onSaveGroup,
            onUpdate: (path, value) => {
              onUpdateSpy(path, value);
              const key = path.split("/")[1];
              if (key) {
                setGitSyncConfig((prev) => ({ ...prev, [key]: value }));
                setUpdates((prev) => ({
                  ...prev,
                  [`git_sync.${key}`]: { from: gitSyncConfig[key], to: value },
                }));
              }
            },
          })}
        />
      );
    }

    renderWithFacade(<StatefulReadOnlyStorageTab />);

    const maxStorageField = screen.getByTestId(
      "field-git_sync/max_mirror_storage_mb",
    );
    const maxStorageInput = within(maxStorageField).getByRole(
      "spinbutton",
    ) as HTMLInputElement;
    expect(maxStorageInput.disabled).toBe(true);
    expect(maxStorageInput.getAttribute("aria-invalid")).toBe("true");
    expect(
      within(maxStorageField).getByText("Must be at least 0"),
    ).toBeInstanceOf(HTMLElement);

    const repoDirField = screen.getByTestId(
      "config-field-git_sync/repo_base_dir",
    );
    const repoDirInput = within(repoDirField).getByRole(
      "textbox",
    ) as HTMLInputElement;
    expect(repoDirInput.disabled).toBe(false);

    fireEvent.change(repoDirInput, { target: { value: "/srv/git-mirrors" } });
    expect(onUpdateSpy).toHaveBeenCalledWith(
      "git_sync/repo_base_dir",
      "/srv/git-mirrors",
    );

    const saveBtn = screen.getByRole("button", {
      name: "Save",
    }) as HTMLButtonElement;
    await waitFor(() => expect(saveBtn.disabled).toBe(false));
    expect(
      within(maxStorageField).getByText("Must be at least 0"),
    ).toBeInstanceOf(HTMLElement);

    fireEvent.click(saveBtn);
    expect(onSaveGroup).toHaveBeenCalledWith("git_sync");
  });
});
