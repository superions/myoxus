import type { ReactElement } from "react";
/** @vitest-environment happy-dom */
import { MyoxusUIProvider } from "@myoxus/ui-facade/provider";
import {
  cleanup,
  fireEvent,
  render,
  screen,
  waitFor,
} from "@testing-library/react";
import userEvent from "@testing-library/user-event";

import { afterEach, beforeEach, describe, expect, test, vi } from "vitest";

// Mocks

// Track config field render calls to verify which fields are rendered and with
// what props.
const configFieldCalls: Array<Record<string, unknown>> = [];
const useQueryMock = vi.fn();
const mutationTriggers: Record<string, ReturnType<typeof vi.fn>> = {};
const revalidateMock = vi.fn().mockResolvedValue(undefined);

vi.mock("../settings/config-form-fields", () => {
  const field = (type: string) => (props: Record<string, unknown>) => {
    configFieldCalls.push({ ...props, type });
    return (
      <div data-testid={`field-${props.field}`} data-type={type}>
        {String(props.field)}
      </div>
    );
  };
  return {
    ConfigTextField: field("String"),
    ConfigNumberField: field("Number"),
    ConfigBooleanField: field("Boolean"),
    ConfigSelectField: field("Enum"),
    ConfigMultiSelectField: field("Array"),
    ConfigArrayField: field("Array"),
    ConfigJsonField: field("JSON"),
    ConfigCheckboxGroupField: field("CheckboxGroup"),
    ConfigRadioSelectField: field("RadioSelect"),
    ConfigColorField: field("Color"),
    YamlOnlyBanner: () => null,
  };
});

vi.mock("../settings/sensitive", () => ({
  isSensitiveConfigField: () => false,
}));

vi.mock("../../use-query", () => ({
  useQuery: (options?: { query?: { id: string } }) => useQueryMock(options),
}));

vi.mock("../../use-mutation", () => ({
  useMutation: ({ mutation }: { mutation: { id: string } }) => {
    if (!mutationTriggers[mutation.id]) {
      mutationTriggers[mutation.id] = vi.fn().mockResolvedValue({});
    }
    return { trigger: mutationTriggers[mutation.id], isMutating: false };
  },
  useMutateQueryResource: () => revalidateMock,
}));

// Import after mocks

import type { GitSyncTabProps } from "./index";
import { MIME_ALLOWLIST_SUGGESTIONS, PolicyTab } from "./policy-tab";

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
        enabled: true,
        mime_allowlist_admin: ["image/png"],
        mime_blocklist_admin: ["application/x-executable"],
        mime_validation_mode: "strict",
        ssh_host_key_policy: "accept_new",
        default_office_sync_mode: "convert_documents_only",
        default_standalone_file_mode: "attachment_pages",
        allow_workspace_file_handling_override: true,
      },
    },
    patchedAppConfig: {
      git_sync: {
        enabled: true,
        mime_allowlist_admin: ["image/png"],
        mime_blocklist_admin: ["application/x-executable"],
        mime_validation_mode: "strict",
        ssh_host_key_policy: "accept_new",
        https_certificate_policy: "strict",
        https_ca_bundle_path: "",
        allowed_hosts: [],
        default_office_sync_mode: "convert_documents_only",
        default_standalone_file_mode: "attachment_pages",
        allow_workspace_file_handling_override: true,
      },
    },
    schema: null,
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

describe("PolicyTab — MIME Policy fields (M1-D1)", () => {
  beforeEach(() => {
    configFieldCalls.length = 0;
    useQueryMock.mockImplementation((options?: { query?: { id: string } }) => {
      if (options?.query?.id === "getGitSyncSshHostKeysQuery") {
        return {
          data: {
            gitSyncSshHostKeys: [
              {
                host: "git.example.test",
                port: 22,
                keyType: "ssh-ed25519",
                fingerprintSha256: "SHA256:known-host-fingerprint",
                firstSeenAt: "2026-06-05T08:00:00Z",
                lastSeenAt: "2026-06-05T09:00:00Z",
                source: "accept_new",
                createdBy: null,
                enabled: true,
              },
            ],
          },
          isLoading: false,
        };
      }
      return { data: {}, isLoading: false };
    });
    revalidateMock.mockClear();
    for (const key of Object.keys(mutationTriggers))
      delete mutationTriggers[key];
  });

  afterEach(() => {
    cleanup();
  });

  // P80-FE-01/02: allowlist and blocklist now rendered as chip inputs, not config field JSON fields

  test("clicking Save calls onSaveGroup with gitSync module", () => {
    const onSaveGroup = vi.fn().mockResolvedValue(undefined);
    renderWithProvider(
      <PolicyTab {...makeProps({ isGroupDirty: () => true, onSaveGroup })} />,
    );
    fireEvent.click(screen.getByRole("button", { name: "Save" }));
    expect(onSaveGroup).toHaveBeenCalledWith("git_sync");
  });

  test("Cancel button appears when dirty and calls onResetGroup", () => {
    const onResetGroup = vi.fn();
    renderWithProvider(
      <PolicyTab {...makeProps({ isGroupDirty: () => true, onResetGroup })} />,
    );
    const cancelBtn = screen.getByRole("button", { name: "Cancel" });
    fireEvent.click(cancelBtn);
    expect(onResetGroup).toHaveBeenCalledWith("git_sync");
  });

  test("renders ssh_host_key_policy as an enum field with safe options", () => {
    renderWithProvider(<PolicyTab {...makeProps()} />);
    expect(
      screen.getByTestId("field-git_sync/ssh_host_key_policy").dataset.type,
    ).toBe("Enum");
    const policyCall = configFieldCalls.find(
      (c) => c.field === "git_sync/ssh_host_key_policy",
    );
    expect(policyCall?.options).toEqual([
      "accept_new",
      "strict",
      "insecure_no_verify",
    ]);
    expect(policyCall?.labels).toEqual({
      accept_new: "Accept new and pin",
      strict: "Strict pins only",
      insecure_no_verify: "Insecure: no verification",
    });
  });

  test("retains HTTPS policy and links to global read-only trust", () => {
    renderWithProvider(<PolicyTab {...makeProps()} />);

    const policyCall = configFieldCalls.find(
      (call) => call.field === "git_sync/https_certificate_policy",
    );
    expect(policyCall).toMatchObject({
      type: "Enum",
      options: ["strict", "insecure_no_verify"],
      labels: {
        strict: "Strict verification",
        insecure_no_verify: "Insecure: no verification",
      },
    });
    expect(
      configFieldCalls.find(
        (call) => call.field === "git_sync/https_ca_bundle_path",
      ),
    ).toBeUndefined();
    expect(
      screen
        .getByRole("link", { name: "Global TLS trust" })
        .getAttribute("href"),
    ).toBe("/adminfrontend/security?tab=auth#global-tls");
  });

  test("legacy writable schema cannot restore the Git CA editor", () => {
    renderWithProvider(
      <PolicyTab
        {...makeProps({
          schema: {
            modules: [
              {
                module: "git_sync",
                groups: [
                  {
                    fields: [
                      {
                        key: "https_ca_bundle_path",
                        restart_required: true,
                        databaseWritable: true,
                      },
                    ],
                  },
                ],
              },
            ],
          } as never,
        })}
      />,
    );
    expect(
      configFieldCalls.find(
        (call) => call.field === "git_sync/https_ca_bundle_path",
      ),
    ).toBeUndefined();
  });

  test("insecure HTTPS policy requires allowed hosts and blocks saving", () => {
    renderWithProvider(
      <PolicyTab
        {...makeProps({
          isGroupDirty: () => true,
          patchedAppConfig: {
            git_sync: {
              enabled: true,
              allowed_hosts: [],
              mime_allowlist_admin: ["image/png"],
              mime_blocklist_admin: ["application/x-executable"],
              mime_validation_mode: "strict",
              ssh_host_key_policy: "accept_new",
              https_certificate_policy: "insecure_no_verify",
              https_ca_bundle_path: "",
            },
          },
        })}
      />,
    );
    expect(
      screen.getAllByRole("alert").map((alert) => alert.textContent),
    ).toContain(
      "HTTPS certificate verification can only be disabled when Allowed Git hosts contains at least one explicit host. Saving is blocked until the allowlist is configured.",
    );
    expect(
      (screen.getByRole("button", { name: "Save" }) as HTMLButtonElement)
        .disabled,
    ).toBe(true);
  });

  test("insecure ssh host-key policy renders a persistent warning", () => {
    renderWithProvider(
      <PolicyTab
        {...makeProps({
          patchedAppConfig: {
            git_sync: {
              enabled: true,
              mime_allowlist_admin: ["image/png"],
              mime_blocklist_admin: ["application/x-executable"],
              mime_validation_mode: "strict",
              ssh_host_key_policy: "insecure_no_verify",
            },
          },
        })}
      />,
    );
    screen.getByText(
      "SSH host-key verification is disabled. Use only for short diagnostics and return to Accept new and pin or Strict afterwards.",
    );
  });

  test("known host key actions call server mutations and revalidate", async () => {
    renderWithProvider(<PolicyTab {...makeProps()} />);
    fireEvent.click(screen.getByRole("button", { name: "Disable" }));
    expect(
      mutationTriggers.disableGitSyncSshHostKeyMutation,
    ).toHaveBeenCalledWith({
      host: "git.example.test",
      port: 22,
      keyType: "ssh-ed25519",
    });
    await waitFor(() => {
      expect(revalidateMock).toHaveBeenCalledWith(
        expect.objectContaining({ id: "getGitSyncSshHostKeysQuery" }),
      );
    });

    fireEvent.click(screen.getByRole("button", { name: "Delete" }));
    expect(
      mutationTriggers.deleteGitSyncSshHostKeyMutation,
    ).toHaveBeenCalledWith({
      host: "git.example.test",
      port: 22,
      keyType: "ssh-ed25519",
    });
  });

  // P80-FE-01/02: chips render values from config

  // P80-FE-04: chip removal calls onUpdate
  test("clicking remove button on allowlist chip calls onUpdate with chip removed", () => {
    const onUpdate = vi.fn();
    renderWithProvider(<PolicyTab {...makeProps({ onUpdate })} />);
    const removeBtn = screen.getByRole("button", { name: "Remove image/png" });
    fireEvent.click(removeBtn);
    expect(onUpdate).toHaveBeenCalledWith("git_sync/mime_allowlist_admin", []);
  });

  // P80-FE-04: adding a chip via Enter
  test("pressing Enter in allowlist input adds chip and calls onUpdate", async () => {
    const onUpdate = vi.fn();
    renderWithProvider(<PolicyTab {...makeProps({ onUpdate })} />);
    const input = screen.getByTestId("input-git_sync/mime_allowlist_admin");
    await userEvent.setup().type(input, "text/plain{Enter}");
    expect(onUpdate).toHaveBeenCalledWith("git_sync/mime_allowlist_admin", [
      "image/png",
      "text/plain",
    ]);
  });

  // P80-FE-03: conflict warning shown when same MIME is in both lists
  test("conflict warning shown when allowlist and blocklist share a MIME type", () => {
    const conflictProps = makeProps({
      patchedAppConfig: {
        git_sync: {
          enabled: true,
          mime_allowlist_admin: ["image/png", "text/plain"],
          mime_blocklist_admin: ["text/plain"],
          mime_validation_mode: "strict",
        },
      },
    });
    renderWithProvider(<PolicyTab {...conflictProps} />);
    for (const field of ["mime_allowlist_admin", "mime_blocklist_admin"]) {
      const warning = screen.getByTestId(`conflict-warning-git_sync/${field}`);
      expect(warning.textContent).toContain("text/plain");
    }
  });

  test("wires immediate_apply enabled switch to onSaveField and scopes dirty bar to policy fields", () => {
    const onSaveField = vi.fn().mockResolvedValue(undefined);
    renderWithProvider(
      <PolicyTab
        {...makeProps({
          onSaveField,
          isGroupDirty: () => true,
          updates: { "git_sync.repo_base_dir": { from: "/a", to: "/b" } },
          schema: {
            modules: [
              {
                module: "git_sync",
                groups: [
                  {
                    fields: [
                      {
                        path: "git_sync.enabled",
                        key: "enabled",
                        valueType: "Boolean",
                        immediate_apply: true,
                        databaseWritable: true,
                      },
                    ],
                  },
                ],
              },
            ],
          } as never,
        })}
      />,
    );

    const saveBar = document.querySelector(
      '[data-myoxus-ui-role="config-page-save-actions"]',
    );
    expect(saveBar?.getAttribute("data-elevated")).toBe("false");

    const enabledCall = configFieldCalls.find(
      (call) => call.field === "git_sync/enabled",
    );
    expect(enabledCall).toMatchObject({
      type: "Boolean",
      immediateApply: true,
      onSave: onSaveField,
    });
  });

  test("renders inheritable file handling defaults and override lock fields", () => {
    renderWithProvider(<PolicyTab {...makeProps()} />);

    const officeCall = configFieldCalls.find(
      (call) => call.field === "git_sync/default_office_sync_mode",
    );
    expect(officeCall).toMatchObject({
      type: "Enum",
      options: ["convert_documents_only", "convert_all", "attachment_page"],
      defaultValue: "convert_documents_only",
    });

    const standaloneCall = configFieldCalls.find(
      (call) => call.field === "git_sync/default_standalone_file_mode",
    );
    expect(standaloneCall).toMatchObject({
      type: "Enum",
      options: ["attachment_pages", "documents_only", "raw_files"],
      defaultValue: "attachment_pages",
    });

    const overrideCall = configFieldCalls.find(
      (call) =>
        call.field === "git_sync/allow_workspace_file_handling_override",
    );
    expect(overrideCall).toMatchObject({
      type: "Boolean",
      defaultValue: true,
    });
  });

  test("shows shared MIME policy scope notice and Office/audio allowlist suggestions", () => {
    renderWithProvider(<PolicyTab {...makeProps()} />);
    const notice = screen.getByTestId("git-sync-mime-scope-notice");
    expect(notice.textContent).toContain("workspace uploads");
    expect(notice.textContent).toContain("Strict");
    expect(notice.textContent).toContain("Warn");

    for (const mime of [
      "application/vnd.openxmlformats-officedocument.wordprocessingml.document",
      "application/vnd.openxmlformats-officedocument.presentationml.presentation",
      "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet",
      "application/vnd.oasis.opendocument.text",
      "application/vnd.oasis.opendocument.spreadsheet",
      "application/vnd.oasis.opendocument.presentation",
      "application/msword",
      "application/rtf",
      "text/csv",
      "application/xml",
      "text/html",
      "audio/mpeg",
      "audio/wav",
      "audio/ogg",
      "audio/mp4",
      "audio/flac",
      "audio/webm",
      "audio/aac",
      "audio/opus",
      "image/gif",
      "video/mp4",
      "video/webm",
      "video/quicktime",
      "video/ogg",
    ]) {
      expect(MIME_ALLOWLIST_SUGGESTIONS).toContain(mime);
    }
  });

  test("surfaces server errors on allowed_hosts and MIME fields, blocks save on conflicts/invalid draft, and clears draft on Reset", async () => {
    const view = renderWithProvider(
      <PolicyTab
        {...makeProps({
          isGroupDirty: () => true,
          fieldErrorsByPath: {
            "git_sync/allowed_hosts": { message: "Invalid host pattern" },
            "git_sync/mime_allowlist_admin": {
              message: "Invalid allowlist MIME",
            },
            "git_sync/mime_blocklist_admin": {
              message: "Invalid blocklist MIME",
            },
          },
          patchedAppConfig: {
            git_sync: {
              enabled: true,
              allowed_hosts: ["bad host"],
              mime_allowlist_admin: ["image/png", "text/plain"],
              mime_blocklist_admin: ["text/plain"],
              mime_validation_mode: "strict",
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
                        path: "git_sync.mime_validation_mode",
                        key: "mime_validation_mode",
                        valueType: "Enum",
                        databaseWritable: true,
                        restart_required: true,
                      },
                    ],
                  },
                ],
              },
            ],
          } as never,
        })}
      />,
    );

    expect(screen.getByText("Invalid host pattern")).toBeInstanceOf(
      HTMLElement,
    );
    expect(screen.getByText("Invalid allowlist MIME")).toBeInstanceOf(
      HTMLElement,
    );
    expect(screen.getByText("Invalid blocklist MIME")).toBeInstanceOf(
      HTMLElement,
    );
    // Conflict between allowlist and blocklist disables Save.
    expect(
      (screen.getByRole("button", { name: "Save" }) as HTMLButtonElement)
        .disabled,
    ).toBe(true);
    const mimeModeCall = configFieldCalls.find(
      (call) => call.field === "git_sync/mime_validation_mode",
    );
    expect(mimeModeCall).toMatchObject({
      databaseWritable: true,
      restartRequired: true,
    });

    // Unsubmitted invalid MIME draft disables Save and clears when version increments on Reset.
    view.rerender(
      <MyoxusUIProvider>
        <PolicyTab
          {...makeProps({
            isGroupDirty: () => true,
            getGroupVersion: () => 1,
          })}
        />
      </MyoxusUIProvider>,
    );
    const saveBtn = screen.getByRole("button", {
      name: "Save",
    }) as HTMLButtonElement;
    expect(saveBtn.disabled).toBe(false);
    const allowInput = screen.getByTestId(
      "input-git_sync/mime_allowlist_admin",
    ) as HTMLInputElement;
    await userEvent.setup().type(allowInput, "not-a-mime");
    await waitFor(() => expect(saveBtn.disabled).toBe(true));

    view.rerender(
      <MyoxusUIProvider>
        <PolicyTab
          {...makeProps({
            isGroupDirty: () => true,
            getGroupVersion: () => 2,
          })}
        />
      </MyoxusUIProvider>,
    );
    const resetInput = screen.getByTestId(
      "input-git_sync/mime_allowlist_admin",
    ) as HTMLInputElement;
    expect(resetInput.value).toBe("");
    await waitFor(() =>
      expect(
        (screen.getByRole("button", { name: "Save" }) as HTMLButtonElement)
          .disabled,
      ).toBe(false),
    );
  });

  test("accepts image/* wildcard patterns normalized to lowercase and allows saving", async () => {
    const onUpdate = vi.fn();
    const onSaveGroup = vi.fn().mockResolvedValue(undefined);
    renderWithProvider(
      <PolicyTab
        {...makeProps({
          isGroupDirty: () => true,
          onUpdate,
          onSaveGroup,
        })}
      />,
    );

    const input = screen.getByTestId(
      "input-git_sync/mime_allowlist_admin",
    ) as HTMLInputElement;
    const user = userEvent.setup();
    await user.type(input, "IMAGE/*{Enter}");

    expect(onUpdate).toHaveBeenCalledWith("git_sync/mime_allowlist_admin", [
      "image/png",
      "image/*",
    ]);
    expect(
      screen.queryByText(
        "Not a valid MIME type pattern (expected type/subtype or type/*, e.g. image/*).",
      ),
    ).toBeNull();
    const saveBtn = screen.getByRole("button", {
      name: "Save",
    }) as HTMLButtonElement;
    expect(saveBtn.disabled).toBe(false);
    fireEvent.click(saveBtn);
    expect(onSaveGroup).toHaveBeenCalledWith("git_sync");
  });

  test("rejects bare */* and non-MIME input across Enter, comma, and paste while keeping Save disabled", async () => {
    const expectedError =
      "Not a valid MIME type pattern (expected type/subtype or type/*, e.g. image/*).";
    const onUpdate = vi.fn();
    const view = renderWithProvider(
      <PolicyTab
        {...makeProps({
          isGroupDirty: () => true,
          onUpdate,
        })}
      />,
    );

    const user = userEvent.setup();
    const input = screen.getByTestId(
      "input-git_sync/mime_allowlist_admin",
    ) as HTMLInputElement;
    const saveBtn = screen.getByRole("button", {
      name: "Save",
    }) as HTMLButtonElement;

    // 1. Bare */* rejected on Enter without wiping draft
    await user.type(input, "*/*{Enter}");
    expect(onUpdate).not.toHaveBeenCalled();
    expect(input.value).toBe("*/*");
    expect(screen.getByText(expectedError)).toBeInstanceOf(HTMLElement);
    await waitFor(() => expect(saveBtn.disabled).toBe(true));

    // 2. "not-a-mime" rejected on comma (splitChars) without wiping draft
    await user.clear(input);
    await user.type(input, "not-a-mime,");
    expect(onUpdate).not.toHaveBeenCalled();
    expect(input.value).toBe("not-a-mime");
    expect(screen.getByText(expectedError)).toBeInstanceOf(HTMLElement);
    await waitFor(() => expect(saveBtn.disabled).toBe(true));

    // 3. Bare */* and "not-a-mime" rejected on paste while keeping draft visible
    await user.clear(input);
    fireEvent.paste(input, {
      clipboardData: {
        getData: () => "*/*",
      },
    });
    expect(onUpdate).not.toHaveBeenCalled();
    expect(input.value).toBe("*/*");
    expect(screen.getByText(expectedError)).toBeInstanceOf(HTMLElement);
    await waitFor(() => expect(saveBtn.disabled).toBe(true));

    await user.clear(input);
    fireEvent.paste(input, {
      clipboardData: {
        getData: () => "not-a-mime",
      },
    });
    expect(onUpdate).not.toHaveBeenCalled();
    expect(input.value).toBe("not-a-mime");
    expect(screen.getByText(expectedError)).toBeInstanceOf(HTMLElement);
    await waitFor(() => expect(saveBtn.disabled).toBe(true));

    // 4. Pre-existing invalid committed chip disables Save yet can still be removed
    view.rerender(
      <MyoxusUIProvider>
        <PolicyTab
          {...makeProps({
            isGroupDirty: () => true,
            getGroupVersion: () => 1,
            onUpdate,
            patchedAppConfig: {
              git_sync: {
                enabled: true,
                mime_allowlist_admin: ["image/png", "*/*"],
                mime_blocklist_admin: ["application/x-executable"],
                mime_validation_mode: "strict",
              },
            },
          })}
        />
      </MyoxusUIProvider>,
    );
    expect(screen.getByText(expectedError)).toBeInstanceOf(HTMLElement);
    await waitFor(() =>
      expect(
        (screen.getByRole("button", { name: "Save" }) as HTMLButtonElement)
          .disabled,
      ).toBe(true),
    );
    fireEvent.click(screen.getByRole("button", { name: "Remove */*" }));
    expect(onUpdate).toHaveBeenCalledWith("git_sync/mime_allowlist_admin", [
      "image/png",
    ]);
  });

  test("mixed paste commits valid MIME tokens while preserving invalid draft, multi-token draft commits via comma once fixed, and disabled invalid chips do not block saving unrelated edits", async () => {
    const expectedError =
      "Not a valid MIME type pattern (expected type/subtype or type/*, e.g. image/*).";
    const onUpdate = vi.fn();
    const onSaveGroup = vi.fn().mockResolvedValue(undefined);
    const view = renderWithProvider(
      <PolicyTab
        {...makeProps({
          isGroupDirty: () => true,
          onUpdate,
          onSaveGroup,
        })}
      />,
    );

    const user = userEvent.setup();
    const input = screen.getByTestId(
      "input-git_sync/mime_allowlist_admin",
    ) as HTMLInputElement;
    const saveBtn = screen.getByRole("button", {
      name: "Save",
    }) as HTMLButtonElement;

    // 1. Mixed valid + invalid paste commits image/* and keeps not-a-mime draft & disabled Save
    fireEvent.paste(input, {
      clipboardData: {
        getData: () => "image/*, not-a-mime",
      },
    });
    expect(onUpdate).toHaveBeenCalledWith("git_sync/mime_allowlist_admin", [
      "image/png",
      "image/*",
    ]);
    expect(input.value).toBe("not-a-mime");
    expect(screen.getByText(expectedError)).toBeInstanceOf(HTMLElement);
    await waitFor(() => expect(saveBtn.disabled).toBe(true));

    // 2. Multi-token rejected draft edited in place to valid tokens commits via comma
    onUpdate.mockClear();
    await user.clear(input);
    fireEvent.paste(input, {
      clipboardData: {
        getData: () => "bad-one, bad-two",
      },
    });
    expect(input.value).toBe("bad-one, bad-two");
    expect(onUpdate).not.toHaveBeenCalled();
    await waitFor(() => expect(saveBtn.disabled).toBe(true));

    fireEvent.change(input, { target: { value: "video/*, audio/*" } });
    fireEvent.keyDown(input, { key: "," });
    expect(onUpdate).toHaveBeenCalledWith("git_sync/mime_allowlist_admin", [
      "image/png",
      "video/*",
      "audio/*",
    ]);
    expect(input.value).toBe("");
    expect(screen.queryByText(expectedError)).toBeNull();
    await waitFor(() => expect(saveBtn.disabled).toBe(false));

    // 3. Disabled MIME field with pre-existing invalid chip shows warning without locking out Save
    const readOnlyAllowlistStates = new Proxy(
      {},
      {
        get: (_target, prop) => ({
          editable: prop !== "git_sync.mime_allowlist_admin",
          databaseWritable: true,
          winningSource:
            prop === "git_sync.mime_allowlist_admin" ? "ENV" : "DATABASE",
          requiresRestart: false,
          sensitive: false,
        }),
      },
    ) as GitSyncTabProps["configFieldStates"];

    view.rerender(
      <MyoxusUIProvider>
        <PolicyTab
          {...makeProps({
            isGroupDirty: () => true,
            getGroupVersion: () => 2,
            onSaveGroup,
            configFieldStates: readOnlyAllowlistStates,
            patchedAppConfig: {
              git_sync: {
                enabled: true,
                default_branch: "release",
                mime_allowlist_admin: ["image/png", "*/*"],
                mime_blocklist_admin: ["application/x-executable"],
                mime_validation_mode: "strict",
              },
            },
          })}
        />
      </MyoxusUIProvider>,
    );

    const disabledInput = screen.getByTestId(
      "input-git_sync/mime_allowlist_admin",
    ) as HTMLInputElement;
    expect(disabledInput.disabled).toBe(true);
    expect(screen.getByText(expectedError)).toBeInstanceOf(HTMLElement);
    const unlockedSaveBtn = screen.getByRole("button", {
      name: "Save",
    }) as HTMLButtonElement;
    await waitFor(() => expect(unlockedSaveBtn.disabled).toBe(false));
    fireEvent.click(unlockedSaveBtn);
    expect(onSaveGroup).toHaveBeenCalledWith("git_sync");
  });
});

// P100-H-02c: allowed_hosts chip input

describe("PolicyTab — allowed_hosts chip input (P100-H-02c)", () => {
  afterEach(() => {
    cleanup();
  });

  function makeHostProps(hosts: string[]): GitSyncTabProps {
    return {
      appConfig: { git_sync: { allowed_hosts: hosts } },
      patchedAppConfig: { git_sync: { allowed_hosts: hosts } },
      onUpdate: vi.fn(),
      onSaveGroup: vi.fn().mockResolvedValue(undefined),
      onResetGroup: vi.fn(),
      isGroupDirty: vi.fn().mockReturnValue(false),
      isGroupSaving: vi.fn().mockReturnValue(false),
      getGroupVersion: vi.fn().mockReturnValue(0),
      fieldErrorsByPath: {},
      configFieldStates: editableRuntimeFields,
    };
  }

  test("test_allowed_hosts_add_chip", async () => {
    const onUpdate = vi.fn();
    renderWithProvider(<PolicyTab {...{ ...makeHostProps([]), onUpdate }} />);
    const input = screen.getByTestId("input-git_sync/allowed_hosts");
    await userEvent.setup().type(input, "bitbucket.org{Enter}");
    expect(onUpdate).toHaveBeenCalledWith("git_sync/allowed_hosts", [
      "bitbucket.org",
    ]);
  });

  test("test_allowed_hosts_remove_chip", () => {
    const onUpdate = vi.fn();
    renderWithProvider(
      <PolicyTab {...{ ...makeHostProps(["github.com"]), onUpdate }} />,
    );
    const removeBtn = screen.getByRole("button", { name: "Remove github.com" });
    fireEvent.click(removeBtn);
    expect(onUpdate).toHaveBeenCalledWith("git_sync/allowed_hosts", []);
  });
});
