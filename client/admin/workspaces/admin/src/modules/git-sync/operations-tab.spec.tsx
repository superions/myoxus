import type { ReactElement } from "react";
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

import { afterEach, describe, expect, test, vi } from "vitest";

import type { GitSyncTabProps } from "./index";
import { OperationsTab } from "./operations-tab";

function renderWithProvider(node: ReactElement) {
  return render(<MyoxusUIProvider>{node}</MyoxusUIProvider>);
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
        network_timeout_secs: 120,
        local_timeout_secs: 30,
        lock_ttl_seconds: 300,
        retention_days: 7,
        clone_depth: 1,
        push_max_retries: 1,
        commit_author_name: "Myoxus",
        commit_author_email: "sync@myoxus.local",
        parallel_conversion_threshold: 10,
        max_docs_per_sync: 0,
      },
    },
    patchedAppConfig: {
      git_sync: {
        network_timeout_secs: 120,
        local_timeout_secs: 30,
        lock_ttl_seconds: 300,
        retention_days: 7,
        clone_depth: 1,
        push_max_retries: 1,
        commit_author_name: "Myoxus",
        commit_author_email: "sync@myoxus.local",
        parallel_conversion_threshold: 10,
        max_docs_per_sync: 0,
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
                  path: "git_sync.retention_days",
                  key: "retention_days",
                  valueType: "Number",
                  databaseWritable: true,
                  min: 1,
                  max: 30,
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
    fieldErrorsByPath: {},
    configFieldStates: editableRuntimeFields,
    ...overrides,
  };
}

// Tests

describe("OperationsTab", () => {
  afterEach(() => {
    cleanup();
  });

  test("clicking Save calls onSaveGroup with gitSync module", () => {
    const onSaveGroup = vi.fn().mockResolvedValue(undefined);
    renderWithProvider(
      <OperationsTab
        {...makeProps({ isGroupDirty: () => true, onSaveGroup })}
      />,
    );
    fireEvent.click(screen.getByRole("button", { name: "Save" }));
    expect(onSaveGroup).toHaveBeenCalledWith("git_sync");
  });

  test("Cancel button appears when dirty and calls onResetGroup", () => {
    const onResetGroup = vi.fn();
    renderWithProvider(
      <OperationsTab
        {...makeProps({ isGroupDirty: () => true, onResetGroup })}
      />,
    );
    const cancelBtn = screen.getByRole("button", { name: "Cancel" });
    fireEvent.click(cancelBtn);
    expect(onResetGroup).toHaveBeenCalledWith("git_sync");
  });

  test("renders retention_days as a Number field with day suffix", () => {
    renderWithProvider(<OperationsTab {...makeProps()} />);
    const field = screen.getByTestId("config-field-git_sync/retention_days");
    expect(field).toBeInstanceOf(HTMLElement);
    const input = within(field).getByRole("textbox") as HTMLInputElement;
    expect(input.value).toBe("7 d");
  });

  test("disables Save and renders inline schema bound errors when retention_days is 0 or 99", async () => {
    const onUpdate = vi.fn();
    renderWithProvider(
      <OperationsTab
        {...makeProps({
          isGroupDirty: () => true,
          onUpdate,
        })}
      />,
    );
    const field = screen.getByTestId("config-field-git_sync/retention_days");
    const input = within(field).getByRole("textbox") as HTMLInputElement;
    const saveBtn = screen.getByRole("button", {
      name: "Save",
    }) as HTMLButtonElement;
    expect(saveBtn.disabled).toBe(false);

    fireEvent.change(input, { target: { value: "0" } });
    expect(within(field).getByText("Must be at least 1")).toBeInstanceOf(
      HTMLElement,
    );
    await waitFor(() => expect(saveBtn.disabled).toBe(true));

    fireEvent.change(input, { target: { value: "99" } });
    expect(within(field).getByText("Must be at most 30")).toBeInstanceOf(
      HTMLElement,
    );
    await waitFor(() => expect(saveBtn.disabled).toBe(true));

    fireEvent.change(input, { target: { value: "14" } });
    expect(within(field).queryByText("Must be at least 1")).toBeNull();
    expect(within(field).queryByText("Must be at most 30")).toBeNull();
    await waitFor(() => expect(saveBtn.disabled).toBe(false));
  });
});
