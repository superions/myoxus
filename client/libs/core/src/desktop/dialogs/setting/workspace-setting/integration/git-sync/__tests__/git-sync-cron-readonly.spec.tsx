/**
 * @vitest-environment happy-dom
 */
import {
  GitSyncConflictResolution,
  GitSyncFileDiagnosticKind,
  GitSyncOfficeSyncMode,
  GitSyncSourceFormat,
  GitSyncStandaloneFileMode,
  GitSyncTriggerMode,
} from "@myoxus/graphql";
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

import enJson from "../../../../../../../../../i18n/src/resources/en.json";

const en: Record<string, string> = enJson;
const mutationTriggers: Record<string, ReturnType<typeof vi.fn>> = {};
const revalidateQueryMock = vi.fn().mockResolvedValue(undefined);
const policiesQueryCalls = vi.fn();
const profileMutate = vi.fn().mockResolvedValue(undefined);
const statusMutate = vi.fn().mockResolvedValue(undefined);
const docConflictsMutate = vi.fn().mockResolvedValue(undefined);
const fileConflictsMutate = vi.fn().mockResolvedValue(undefined);
let configuredTrigger = GitSyncTriggerMode.Cron;
let mockHasProfile = true;
let mockDocConflictsError: Error | undefined;
let mockFileConflictsError: Error | undefined;
let mockPolicies: {
  enabled: boolean;
  autoSyncAllowed: boolean;
  webhookAllowed: boolean;
  defaultBranch: string;
  defaultOfficeSyncMode: GitSyncOfficeSyncMode;
  defaultStandaloneFileMode: GitSyncStandaloneFileMode;
  allowWorkspaceFileHandlingOverride?: boolean;
} = {
  enabled: true,
  autoSyncAllowed: true,
  webhookAllowed: true,
  defaultBranch: "main",
  defaultOfficeSyncMode: GitSyncOfficeSyncMode.ConvertDocumentsOnly,
  defaultStandaloneFileMode: GitSyncStandaloneFileMode.AttachmentPages,
  allowWorkspaceFileHandlingOverride: true,
};
let mockProfileOverride: {
  officeSyncMode: GitSyncOfficeSyncMode | null;
  standaloneFileMode: GitSyncStandaloneFileMode | null;
  effectiveOfficeSyncMode: GitSyncOfficeSyncMode;
  effectiveStandaloneFileMode: GitSyncStandaloneFileMode;
} | null = null;
let mockDocConflicts: Array<Record<string, unknown>> = [];
let mockFileConflicts: Array<Record<string, unknown>> = [];
let mockRuns: Array<Record<string, unknown>> = [];
let mockDocBindings: Array<Record<string, unknown>> = [];
let mockFileBindings: Array<Record<string, unknown>> = [];

vi.mock("@myoxus/i18n", async (importOriginal) => ({
  ...(await importOriginal<Record<string, unknown>>()),
  useI18n: () =>
    new Proxy(
      { language: "en" },
      {
        get(target, property) {
          if (property === "language") return target.language;
          return (options?: Record<string, unknown>) => {
            let text = en[String(property)] ?? String(property);
            for (const [name, value] of Object.entries(options ?? {})) {
              text = text.replace(
                new RegExp(`\\{\\{${name}\\}\\}`, "g"),
                String(value),
              );
            }
            return text;
          };
        },
      },
    ),
}));

vi.mock("@myoxus/infra", async (importOriginal) => ({
  ...(await importOriginal<Record<string, unknown>>()),
  useService: () => ({ workspace: { id: "workspace-1" } }),
}));

vi.mock("@myoxus/core/components/hooks/use-query", () => ({
  useQuery: (options?: { query: { id: string } }) => {
    if (!options) {
      return { data: undefined, mutate: vi.fn() };
    }
    switch (options.query.id) {
      case "getGitSyncPoliciesQuery":
        policiesQueryCalls();
        return {
          data: {
            serverConfig: {
              gitSync: mockPolicies,
            },
          },
          mutate: vi.fn(),
        };
      case "getGitSyncProfileQuery":
        return {
          data: {
            workspace: {
              gitSyncProfile: mockHasProfile
                ? {
                    id: "profile-1",
                    repoUrl: "https://git.example.test/team/workspace.git",
                    branch: "main",
                    rootPath: "content/",
                    manifestPath: ".myoxus/git-sync-manifest.json",
                    credentialInherited: false,
                    syncDirection: "Bidirectional",
                    triggerMode: configuredTrigger,
                    pollingIntervalSecs: null,
                    cronExpression: "0 * * * *",
                    cronTimezone: "Europe/Berlin",
                    cronMisfirePolicy: "RunOnce",
                    cronNextScheduledAt: "2026-10-25T00:30:00Z",
                    cronPendingMisfireScheduledFor: "2026-10-25T01:30:00Z",
                    authMethod: "HttpsToken",
                    enabled: true,
                    maxMirrorStorageMb: null,
                    officeSyncMode: mockProfileOverride?.officeSyncMode ?? null,
                    standaloneFileMode:
                      mockProfileOverride?.standaloneFileMode ?? null,
                    effectiveOfficeSyncMode:
                      mockProfileOverride?.effectiveOfficeSyncMode ??
                      mockPolicies.defaultOfficeSyncMode,
                    effectiveStandaloneFileMode:
                      mockProfileOverride?.effectiveStandaloneFileMode ??
                      mockPolicies.defaultStandaloneFileMode,
                    createdAt: "2026-01-01T00:00:00Z",
                    updatedAt: "2026-01-01T00:00:00Z",
                    credentialExpiresAt: null,
                  }
                : null,
            },
          },
          mutate: profileMutate,
        };
      case "getGitSyncStatusQuery":
        return {
          data: {
            workspace: {
              gitSyncStatus: {
                lastRun: mockRuns[0] ?? {
                  id: "run-1",
                  status: "Completed",
                  startedAt: "2026-10-25T00:30:02Z",
                  docsCreated: 0,
                  docsUpdated: 0,
                  docsDeleted: 0,
                  conflictsFound: 0,
                  filesPulled: 0,
                  filesPushed: 0,
                  filesDeleted: 0,
                  filesDenied: 0,
                  filesWarned: 0,
                  foldersSynced: 0,
                  fileDiagnostics: [],
                  errorMessage: null,
                },
                openConflicts:
                  mockDocConflicts.length + mockFileConflicts.length,
                totalBindings: mockDocBindings.length + mockFileBindings.length,
              },
            },
          },
          mutate: statusMutate,
        };
      case "getGitSyncRunsQuery":
        return {
          data: { workspace: { gitSyncRuns: mockRuns } },
          mutate: vi.fn(),
        };
      case "getGitSyncConflictsQuery":
        return {
          data: mockDocConflictsError
            ? undefined
            : { workspace: { gitSyncConflicts: mockDocConflicts } },
          error: mockDocConflictsError,
          mutate: docConflictsMutate,
        };
      case "getGitSyncFileConflictsQuery":
        return {
          data: mockFileConflictsError
            ? undefined
            : { workspace: { gitSyncFileConflicts: mockFileConflicts } },
          error: mockFileConflictsError,
          mutate: fileConflictsMutate,
        };
      case "getGitSyncBindingsQuery":
        return {
          data: { workspace: { gitSyncBindings: mockDocBindings } },
          mutate: vi.fn(),
        };
      case "getGitSyncFileBindingsQuery":
        return {
          data: { workspace: { gitSyncFileBindings: mockFileBindings } },
          mutate: vi.fn(),
        };
      default:
        return { data: undefined, mutate: vi.fn() };
    }
  },
}));

vi.mock("@myoxus/core/components/hooks/use-mutation", () => ({
  useMutation: ({ mutation }: { mutation: { id: string } }) => {
    mutationTriggers[mutation.id] ??= vi.fn().mockResolvedValue(
      mutation.id === "getGitSyncProfileDeleteImpactMutation"
        ? {
            gitSyncProfileDeleteImpact: {
              profileId: "profile-1",
              runs: 4,
              documentBindings: 12,
              fileBindings: 3,
              openConflicts: 1,
              credentials: 1,
            },
          }
        : {},
    );
    return { trigger: mutationTriggers[mutation.id], isMutating: false };
  },
  useMutateQueryResource: () => revalidateQueryMock,
}));

import { GitSyncSettingPanel } from "../setting-panel";

describe("Core Git Sync Cron compatibility", () => {
  beforeEach(() => {
    configuredTrigger = GitSyncTriggerMode.Cron;
    mockHasProfile = true;
    mockDocConflictsError = undefined;
    mockFileConflictsError = undefined;
    policiesQueryCalls.mockClear();
    revalidateQueryMock.mockClear();
    docConflictsMutate.mockClear();
    fileConflictsMutate.mockClear();
    mockPolicies = {
      enabled: true,
      autoSyncAllowed: true,
      webhookAllowed: true,
      defaultBranch: "main",
      defaultOfficeSyncMode: GitSyncOfficeSyncMode.ConvertDocumentsOnly,
      defaultStandaloneFileMode: GitSyncStandaloneFileMode.AttachmentPages,
      allowWorkspaceFileHandlingOverride: true,
    };
    mockProfileOverride = null;
    mockDocConflicts = [];
    mockFileConflicts = [];
    mockRuns = [];
    mockDocBindings = [];
    mockFileBindings = [];
    for (const id of Object.keys(mutationTriggers)) {
      delete mutationTriggers[id];
    }
  });
  afterEach(() => {
    cleanup();
    vi.clearAllMocks();
  });

  test("renders server-owned Cron state and manual sync cannot edit or delete the profile", async () => {
    render(
      <MyoxusUIProvider>
        <GitSyncSettingPanel />
      </MyoxusUIProvider>,
    );

    // Schedule values must be read-only facts, never editable profile controls.
    for (const value of [
      "0 * * * *",
      "Europe/Berlin",
      "Run the most recent missed occurrence once",
    ]) {
      expect(screen.getByText(value).closest("dd")?.textContent).toBe(value);
      expect(screen.queryByDisplayValue(value)).toBeNull();
    }
    expect(
      screen.getByText(
        "Cron schedules are managed in the Admin console. Manual sync remains available here.",
      ).textContent,
    ).toContain("Manual sync remains available here.");
    expect(screen.queryByRole("button", { name: "Delete Profile" })).toBeNull();

    fireEvent.click(screen.getByRole("button", { name: "Sync Now" }));
    await waitFor(() =>
      expect(mutationTriggers.triggerGitSyncMutation).toHaveBeenCalledWith({
        workspaceId: "workspace-1",
      }),
    );
    expect(mutationTriggers.deleteGitSyncProfileMutation).toBeUndefined();
    expect(
      mutationTriggers.getGitSyncProfileDeleteImpactMutation,
    ).toBeUndefined();
    expect(mutationTriggers.updateGitSyncProfileMutation).toBeUndefined();
    expect(screen.getByText("Personal Access Token")).toBeInstanceOf(
      HTMLElement,
    );
    expect(screen.queryByText("HttpsToken")).toBeNull();
  });

  test("edits an existing trigger without credentials and retains a failed selection for retry", async () => {
    configuredTrigger = GitSyncTriggerMode.Manual;
    render(
      <MyoxusUIProvider>
        <GitSyncSettingPanel />
      </MyoxusUIProvider>,
    );

    fireEvent.click(screen.getByRole("button", { name: "Edit trigger" }));
    fireEvent.click(screen.getByRole("combobox"));
    fireEvent.click(
      await screen.findByRole("option", { name: "On new version" }),
    );
    mutationTriggers.updateGitSyncProfileMutation.mockRejectedValueOnce(
      new Error("save rejected"),
    );
    fireEvent.click(screen.getByRole("button", { name: "Save trigger" }));
    await waitFor(() =>
      expect(
        mutationTriggers.updateGitSyncProfileMutation,
      ).toHaveBeenCalledWith({
        profileId: "profile-1",
        input: {
          triggerMode: GitSyncTriggerMode.HistoryCapture,
          pollingIntervalSecs: null,
        },
      }),
    );
    expect(screen.getByRole("combobox").getAttribute("value")).toBe(
      "On new version",
    );

    fireEvent.click(screen.getByRole("button", { name: "Save trigger" }));
    await waitFor(() =>
      expect(
        mutationTriggers.updateGitSyncProfileMutation,
      ).toHaveBeenCalledTimes(2),
    );
    expect(profileMutate).toHaveBeenCalled();
    const input =
      mutationTriggers.updateGitSyncProfileMutation.mock.calls[1][0].input;
    expect(input).not.toHaveProperty("token");
    expect(input).not.toHaveProperty("repoUrl");
    expect(input).not.toHaveProperty("syncDirection");
  });

  test("supports inherited file-handling overrides, reset-to-default, and locked Admin policy state", async () => {
    configuredTrigger = GitSyncTriggerMode.Manual;
    render(
      <MyoxusUIProvider>
        <GitSyncSettingPanel />
      </MyoxusUIProvider>,
    );

    expect(screen.getAllByText("Inherited")).toHaveLength(2);
    fireEvent.click(screen.getByTestId("git-sync-file-handling-edit"));
    fireEvent.click(
      screen.getByRole("combobox", {
        name: "Office files (.docx, .odt, .pptx)",
      }),
    );
    fireEvent.click(
      await screen.findByRole("option", {
        name: "Convert all (.docx, .odt, .pptx)",
      }),
    );
    fireEvent.click(screen.getByTestId("git-sync-file-handling-save"));
    await waitFor(() =>
      expect(
        mutationTriggers.updateGitSyncProfileMutation,
      ).toHaveBeenCalledWith({
        profileId: "profile-1",
        input: {
          officeSyncMode: GitSyncOfficeSyncMode.ConvertAll,
        },
      }),
    );

    // Locked Admin policy renders read-only notice, hides edit, and still allows resetting stored overrides.
    cleanup();
    mutationTriggers.updateGitSyncProfileMutation.mockClear();
    mockPolicies = {
      ...mockPolicies,
      allowWorkspaceFileHandlingOverride: false,
    };
    mockProfileOverride = {
      officeSyncMode: GitSyncOfficeSyncMode.ConvertAll,
      standaloneFileMode: GitSyncStandaloneFileMode.RawFiles,
      effectiveOfficeSyncMode: GitSyncOfficeSyncMode.ConvertDocumentsOnly,
      effectiveStandaloneFileMode: GitSyncStandaloneFileMode.AttachmentPages,
    };
    render(
      <MyoxusUIProvider>
        <GitSyncSettingPanel />
      </MyoxusUIProvider>,
    );
    expect(
      screen.getByTestId("git-sync-file-handling-locked").textContent,
    ).toContain("server administrator");
    expect(screen.queryByTestId("git-sync-file-handling-edit")).toBeNull();
    fireEvent.click(screen.getByTestId("git-sync-file-handling-reset"));
    await waitFor(() =>
      expect(
        mutationTriggers.updateGitSyncProfileMutation,
      ).toHaveBeenCalledWith({
        profileId: "profile-1",
        input: {
          officeSyncMode: null,
          standaloneFileMode: null,
        },
      }),
    );

    // Missing/unloaded policy metadata must fail closed without showing a false locked banner.
    cleanup();
    mockPolicies = {
      ...mockPolicies,
      allowWorkspaceFileHandlingOverride: undefined,
    };
    render(
      <MyoxusUIProvider>
        <GitSyncSettingPanel />
      </MyoxusUIProvider>,
    );
    expect(screen.queryByTestId("git-sync-file-handling-edit")).toBeNull();
    expect(screen.queryByTestId("git-sync-file-handling-locked")).toBeNull();
  });

  test("renders server-authoritative conflict allowedResolutions, file diagnostics, and bindings", async () => {
    configuredTrigger = GitSyncTriggerMode.Manual;
    mockRuns = [
      {
        id: "run-diag",
        direction: "Bidirectional",
        triggerSource: "Manual",
        scheduledFor: null,
        status: "Completed",
        startedAt: "2026-10-25T00:30:02Z",
        finishedAt: "2026-10-25T00:30:10Z",
        docsCreated: 2,
        docsUpdated: 1,
        docsDeleted: 0,
        conflictsFound: 2,
        filesPulled: 3,
        filesPushed: 1,
        filesDeleted: 0,
        filesDenied: 1,
        filesWarned: 1,
        foldersSynced: 4,
        fileDiagnostics: [
          {
            repoPath: "content/Team/Locked.docx",
            kind: GitSyncFileDiagnosticKind.PasswordProtected,
            detectedMime:
              "application/vnd.openxmlformats-officedocument.wordprocessingml.document",
            message: "Password-protected Office files cannot be converted.",
          },
        ],
        errorMessage: null,
        errorClass: null,
      },
    ];
    mockDocConflicts = [
      {
        id: "conf-rename",
        repoPath: "content/Team/Moved.md",
        conflictType: "RenameVsRename",
        resolution: "Open",
        myoxusContent: null,
        gitContent: null,
        myoxusRepoPath: "content/TeamA/Moved.md",
        gitRepoPath: "content/TeamB/Moved.md",
        baselineRepoPath: "content/Moved.md",
        sourceFormat: GitSyncSourceFormat.Markdown,
        allowedResolutions: [
          GitSyncConflictResolution.MyoxusWins,
          GitSyncConflictResolution.GitWins,
          GitSyncConflictResolution.Dismissed,
        ],
        createdAt: "2026-10-25T00:31:00Z",
      },
      {
        id: "conf-md",
        repoPath: "content/Notes.md",
        conflictType: "BothModified",
        resolution: "Open",
        myoxusContent: "Local workspace note",
        gitContent: "Remote git note",
        myoxusRepoPath: null,
        gitRepoPath: null,
        baselineRepoPath: "content/Notes.md",
        sourceFormat: GitSyncSourceFormat.Markdown,
        allowedResolutions: [
          GitSyncConflictResolution.MyoxusWins,
          GitSyncConflictResolution.GitWins,
          GitSyncConflictResolution.ManualMerge,
          GitSyncConflictResolution.Dismissed,
        ],
        createdAt: "2026-10-25T00:32:00Z",
      },
    ];
    mockFileConflicts = [
      {
        id: "fconf-1",
        runId: "run-diag",
        bindingId: null,
        blobKey: "blob-1",
        repoPath: "content/assets/logo.png",
        conflictType: "BothModified",
        resolution: "Open",
        gitHash: "git-1",
        myoxusHash: "myoxus-1",
        baselineHash: "base-1",
        allowedResolutions: [
          GitSyncConflictResolution.MyoxusWins,
          GitSyncConflictResolution.GitWins,
          GitSyncConflictResolution.Dismissed,
        ],
        createdAt: "2026-10-25T00:31:00Z",
        resolvedAt: null,
        resolvedBy: null,
      },
    ];
    mockDocBindings = [
      {
        id: "b-1",
        docId: "doc-1",
        syncId: "sync-1",
        repoPath: "content/Briefing.docx",
        sourceFormat: GitSyncSourceFormat.Docx,
        baselineRepoPath: "content/Briefing.docx",
        tombstone: false,
      },
    ];
    mockFileBindings = [
      {
        id: "fb-1",
        blobKey: "blob-1",
        repoPath: "content/assets/logo.png",
        contentHash: "h1",
        mimeType: "image/png",
        fileSize: 2048,
        tombstoned: false,
        createdAt: "2026-10-25T00:30:00Z",
        updatedAt: "2026-10-25T00:30:00Z",
      },
    ];

    render(
      <MyoxusUIProvider>
        <GitSyncSettingPanel />
      </MyoxusUIProvider>,
    );

    expect(
      screen.getAllByText(
        /Files: \+3 pulled, 1 pushed, -0 deleted · Folders: 4/,
      ).length,
    ).toBeGreaterThanOrEqual(1);
    fireEvent.click(
      screen.getAllByRole("button", { name: "File diagnostics (1)" })[0],
    );
    expect(
      (await screen.findAllByText("content/Team/Locked.docx")).length,
    ).toBeGreaterThanOrEqual(1);
    expect(
      screen.getAllByText("Password protected").length,
    ).toBeGreaterThanOrEqual(1);

    fireEvent.click(screen.getByRole("button", { name: "Conflicts" }));
    expect(
      (await screen.findByText("content/TeamA/Moved.md")).textContent,
    ).toBe("content/TeamA/Moved.md");
    expect(screen.getByText("content/TeamB/Moved.md").textContent).toBe(
      "content/TeamB/Moved.md",
    );
    expect(screen.getByText("Local workspace note").textContent).toBe(
      "Local workspace note",
    );
    expect(screen.getByText("Remote git note").textContent).toBe(
      "Remote git note",
    );
    expect(
      screen.getAllByRole("button", { name: "Apply manual merge" }),
    ).toHaveLength(1);
    const keepGitButtons = screen.getAllByRole("button", { name: "Keep Git" });
    fireEvent.click(keepGitButtons[2]);
    await waitFor(() =>
      expect(
        mutationTriggers.resolveGitSyncFileConflictMutation,
      ).toHaveBeenCalledWith({
        input: {
          conflictId: "fconf-1",
          resolution: GitSyncConflictResolution.GitWins,
        },
      }),
    );

    fireEvent.click(screen.getByRole("button", { name: "Document Bindings" }));
    expect((await screen.findByText("content/Briefing.docx")).textContent).toBe(
      "content/Briefing.docx",
    );
    expect(screen.getByText("DOCX").textContent).toBe("DOCX");
    expect(screen.getByText("image/png").textContent).toBe("image/png");
  });

  test("allows clearing and retyping Branch, surfaces polling validation error, and reuses policies prop", async () => {
    mockHasProfile = false;
    render(
      <MyoxusUIProvider>
        <GitSyncSettingPanel />
      </MyoxusUIProvider>,
    );

    fireEvent.click(screen.getByTestId("git-sync-create-profile"));
    // Only the parent panel should query getGitSyncPoliciesQuery, never ProfileForm.
    expect(policiesQueryCalls).toHaveBeenCalledTimes(1);

    const branchInput = screen.getByLabelText("Branch") as HTMLInputElement;
    expect(branchInput.value).toBe("main");
    fireEvent.change(branchInput, { target: { value: "" } });
    expect(branchInput.value).toBe("");
    fireEvent.change(branchInput, { target: { value: "release/v2" } });
    expect(branchInput.value).toBe("release/v2");

    fireEvent.change(screen.getByLabelText("Repository URL"), {
      target: { value: "https://git.example.test/team/workspace.git" },
    });
    fireEvent.change(screen.getByLabelText("Token / Key"), {
      target: { value: "secret-token" },
    });
    fireEvent.click(screen.getByRole("combobox", { name: "Trigger Mode" }));
    fireEvent.click(await screen.findByRole("option", { name: "Polling" }));
    fireEvent.change(screen.getByLabelText("Polling"), {
      target: { value: "0" },
    });
    expect(screen.queryByText("Enter a positive polling interval.")).toBeNull();
    fireEvent.click(screen.getByRole("button", { name: "Create Profile" }));

    expect(
      screen.getByText("Enter a positive polling interval."),
    ).toBeInstanceOf(HTMLElement);
    expect(
      mutationTriggers.createGitSyncProfileMutation,
    ).not.toHaveBeenCalled();

    fireEvent.change(screen.getByLabelText("Polling"), {
      target: { value: "60" },
    });
    expect(screen.queryByText("Enter a positive polling interval.")).toBeNull();
  });

  test("delete profile modal loads live cascade impact and cancels without deleting", async () => {
    configuredTrigger = GitSyncTriggerMode.Manual;
    render(
      <MyoxusUIProvider>
        <GitSyncSettingPanel />
      </MyoxusUIProvider>,
    );

    fireEvent.click(screen.getByRole("button", { name: "Delete Profile" }));
    await waitFor(() =>
      expect(
        mutationTriggers.getGitSyncProfileDeleteImpactMutation,
      ).toHaveBeenCalledWith({ profileId: "profile-1" }),
    );
    const impactList = await screen.findByTestId("git-sync-delete-impact");
    expect(impactList.textContent).toContain("12");
    expect(impactList.textContent).toContain("4");

    const dialog = screen.getByRole("dialog");
    fireEvent.click(within(dialog).getByRole("button", { name: "Cancel" }));
    expect(
      mutationTriggers.deleteGitSyncProfileMutation,
    ).not.toHaveBeenCalled();
    await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());

    fireEvent.click(screen.getByRole("button", { name: "Delete Profile" }));
    await screen.findByTestId("git-sync-delete-impact");
    const confirmDialog = screen.getByRole("dialog");
    fireEvent.click(
      within(confirmDialog).getByRole("button", { name: "Delete Profile" }),
    );
    await waitFor(() =>
      expect(
        mutationTriggers.deleteGitSyncProfileMutation,
      ).toHaveBeenCalledWith({ profileId: "profile-1" }),
    );
  });

  test("renders independent conflict errors and expands long conflict content for ManualMerge prefill", async () => {
    configuredTrigger = GitSyncTriggerMode.Manual;
    const longMyoxus = `LOCAL_START ${"a".repeat(260)} LOCAL_END`;
    const longGit = `REMOTE_START ${"b".repeat(260)} REMOTE_END`;
    mockDocConflicts = [
      {
        id: "conf-long",
        repoPath: "content/Long.md",
        conflictType: "BothModified",
        resolution: "Open",
        myoxusContent: longMyoxus,
        gitContent: longGit,
        myoxusRepoPath: null,
        gitRepoPath: null,
        baselineRepoPath: "content/Long.md",
        sourceFormat: GitSyncSourceFormat.Markdown,
        allowedResolutions: [
          GitSyncConflictResolution.MyoxusWins,
          GitSyncConflictResolution.GitWins,
          GitSyncConflictResolution.ManualMerge,
        ],
        createdAt: "2026-10-25T00:32:00Z",
      },
    ];
    mockFileConflictsError = new Error("file conflicts unavailable");

    render(
      <MyoxusUIProvider>
        <GitSyncSettingPanel />
      </MyoxusUIProvider>,
    );

    fireEvent.click(screen.getByRole("button", { name: "Conflicts" }));
    // File query failure must not hide working document conflicts.
    expect(await screen.findByText("content/Long.md")).toBeInstanceOf(
      HTMLElement,
    );
    expect(screen.getByText("Both modified")).toBeInstanceOf(HTMLElement);
    expect(screen.queryByText("BothModified")).toBeNull();
    expect(screen.getByTestId("git-sync-file-conflicts-error")).toBeInstanceOf(
      HTMLElement,
    );

    expect(screen.queryByText(/LOCAL_END/)).toBeNull();
    fireEvent.click(
      screen.getByTestId("git-sync-conflict-toggle-content-conf-long"),
    );
    expect(screen.getByText(/LOCAL_END/)).toBeInstanceOf(HTMLElement);
    expect(screen.getByText(/REMOTE_END/)).toBeInstanceOf(HTMLElement);

    fireEvent.click(screen.getByTestId("git-sync-conflict-copy-git-conf-long"));
    const textarea = screen.getByLabelText(
      "Manual merge content",
    ) as HTMLTextAreaElement;
    expect(textarea.value).toBe(longGit);
  });

  test("revalidates status, runs, conflicts, and bindings after manual sync and cancels timer on unmount", async () => {
    vi.useFakeTimers();
    try {
      configuredTrigger = GitSyncTriggerMode.Manual;
      const view = render(
        <MyoxusUIProvider>
          <GitSyncSettingPanel />
        </MyoxusUIProvider>,
      );

      fireEvent.click(screen.getByRole("button", { name: "Sync Now" }));
      await vi.advanceTimersByTimeAsync(0);
      expect(mutationTriggers.triggerGitSyncMutation).toHaveBeenCalledWith({
        workspaceId: "workspace-1",
      });
      await vi.advanceTimersByTimeAsync(2000);
      expect(statusMutate).toHaveBeenCalled();
      expect(revalidateQueryMock).toHaveBeenCalledTimes(5);
      for (const [, filter] of revalidateQueryMock.mock.calls) {
        expect(filter({ workspaceId: "workspace-1" })).toBe(true);
        expect(filter({ workspaceId: "workspace-other" })).toBe(false);
      }

      // Unmounting while a triggerSync request is in flight must not schedule a post-unmount timer.
      statusMutate.mockClear();
      revalidateQueryMock.mockClear();
      let resolvePendingSync!: (value: unknown) => void;
      mutationTriggers.triggerGitSyncMutation.mockImplementationOnce(
        () =>
          new Promise((resolve) => {
            resolvePendingSync = resolve;
          }),
      );
      fireEvent.click(screen.getByRole("button", { name: "Sync Now" }));
      view.unmount();
      resolvePendingSync({});
      await vi.advanceTimersByTimeAsync(2500);
      expect(statusMutate).not.toHaveBeenCalled();
      expect(revalidateQueryMock).not.toHaveBeenCalled();
    } finally {
      vi.useRealTimers();
    }
  });
});
