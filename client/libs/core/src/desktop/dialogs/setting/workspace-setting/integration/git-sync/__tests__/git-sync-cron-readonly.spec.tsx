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
} from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, test, vi } from "vitest";

import enJson from "../../../../../../../../../i18n/src/resources/en.json";

const en: Record<string, string> = enJson;
const mutationTriggers: Record<string, ReturnType<typeof vi.fn>> = {};
const profileMutate = vi.fn().mockResolvedValue(undefined);
const statusMutate = vi.fn().mockResolvedValue(undefined);
let configuredTrigger = GitSyncTriggerMode.Cron;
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
  useQuery: ({ query }: { query: { id: string } }) => {
    switch (query.id) {
      case "getGitSyncPoliciesQuery":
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
              gitSyncProfile: {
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
              },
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
          data: { workspace: { gitSyncConflicts: mockDocConflicts } },
          mutate: vi.fn(),
        };
      case "getGitSyncFileConflictsQuery":
        return {
          data: { workspace: { gitSyncFileConflicts: mockFileConflicts } },
          mutate: vi.fn(),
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
    mutationTriggers[mutation.id] ??= vi.fn().mockResolvedValue({});
    return { trigger: mutationTriggers[mutation.id], isMutating: false };
  },
}));

import { GitSyncSettingPanel } from "../setting-panel";

describe("Core Git Sync Cron compatibility", () => {
  beforeEach(() => {
    configuredTrigger = GitSyncTriggerMode.Cron;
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
    expect(mutationTriggers.updateGitSyncProfileMutation).toBeUndefined();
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
});
