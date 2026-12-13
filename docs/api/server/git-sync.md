# Git Sync via API

[Documentation](../../README.md) / [API](../README.md) / [Server API](./README.md)

Create and inspect Git Sync profiles, runs, conflicts and file bindings through
the existing authenticated workspace and Admin operations.

For request handling, see [Calling GraphQL](./README.md#calling-graphql).
For validation, state transitions and recovery, use the
[operator guide](../../ops/integrations/git-sync.md).

<details>
<summary>On this page</summary>

- [Create a Profile (via GraphQL)](#create-a-profile-via-graphql)
- [Repository manifest contract](#repository-manifest-contract)
- [Manual Sync](#manual-sync)
- [Viewing Conflicts](#viewing-conflicts)
- [Resolving Conflicts](#resolving-conflicts)
- [Configure via Admin GraphQL](#configure-via-admin-graphql)
- [GraphQL Inspection](#graphql-inspection)

</details>

## Create a Profile (via GraphQL)

`officeSyncMode` and `standaloneFileMode` on `GitSyncProfileInput` are optional
(`null` or omitted inherits the live Admin defaults from
`serverConfig.gitSync`: `defaultOfficeSyncMode`, `defaultStandaloneFileMode`,
and `allowWorkspaceFileHandlingOverride`). On `updateGitSyncProfile`, omitting
either field keeps the current value, passing `null` resets to live server
inheritance (even while overrides are locked), and passing an explicit enum
sets a workspace override when `allowWorkspaceFileHandlingOverride` is `true`.

```graphql
mutation CreateGitSyncProfile($workspaceId: String!, $input: GitSyncProfileInput!) {
  createGitSyncProfile(workspaceId: $workspaceId, input: $input) {
    id
    enabled
    officeSyncMode
    standaloneFileMode
    effectiveOfficeSyncMode
    effectiveStandaloneFileMode
  }
}
```

## Repository manifest contract

The existing schema-1 `.myoxus/git-sync-manifest.json` retains its document and
folder identities. Each folder record carries `repoDir` to preserve original Git
directory casing across bidirectional moves. Its workspace record and each
folder record may additionally contain `overview: { repoPath, contentHash }`. Output paths and hashes describe the
materialized Git result, including verified retained paths in partial runs.
Overview-only changes participate in the same guarded commit without adding
document counts, bindings or SQL path-ledger entries. Missing values are omitted,
including unchanged legacy roundtrips. These descriptors are derived output,
not API document IDs, bindings or additional document counters. Invalid or
colliding ownership fails preflight; it does not grant access to workspace
content. This is a repository-output contract, not a new GraphQL endpoint.

## Manual Sync

```graphql
mutation {
  triggerGitSync(workspaceId: "...") {
    id
    status
  }
}
```

## Viewing Conflicts

Conflict records include structural path fields (`myoxusRepoPath`,
`gitRepoPath`, `baselineRepoPath`), `sourceFormat`, and server-authoritative
`allowedResolutions`. `conflictType` covers `BothModified`, `DeleteVsModify`,
`ModifyVsDelete`, `RenameVsRename`, and `RenameVsModify`.

```graphql
query {
  workspace(id: "...") {
    gitSyncStatus {
      openConflicts
      openDocConflicts
      openFileConflicts
    }
    gitSyncConflicts {
      id
      repoPath
      baselineRepoPath
      myoxusRepoPath
      gitRepoPath
      sourceFormat
      conflictType
      allowedResolutions
      myoxusContent
      gitContent
    }
  }
}
```

## Resolving Conflicts

Clients must render only the actions returned in `allowedResolutions`.
`ManualMerge` is valid only for non-`RenameVsRename` `Markdown` document
conflicts; structural `RenameVsRename`, non-Markdown document bindings
(`Docx`, `Odt`, `Pptx`, `BinaryDocument`), and file conflicts reject
`ManualMerge`.

```graphql
mutation {
  resolveGitSyncConflict(
    input: {
      conflictId: "..."
      resolution: MyoxusWins # or GitWins, ManualMerge, Dismissed
      mergedContent: "..." # only for allowed Markdown ManualMerge
    }
  )
}
```

## Configure via Admin GraphQL

Use `adminUpdateConfig` with `module: "git_sync"` to update runtime policy keys
including MIME policy (`mime_allowlist_admin`, `mime_blocklist_admin`,
`mime_validation_mode`) and inheritable file-handling defaults
(`default_office_sync_mode`, `default_standalone_file_mode`,
`allow_workspace_file_handling_override`):

```graphql
mutation UpdateGitSyncPolicy($updates: [UpdateAppConfigInput!]!) {
  admin {
    adminUpdateConfig(updates: $updates) {
      applied
      fieldErrors {
        path
        message
      }
    }
  }
}
```

## GraphQL Inspection

```graphql
query GitSyncState($workspaceId: String!) {
  serverConfig {
    gitSync {
      defaultOfficeSyncMode
      defaultStandaloneFileMode
      allowWorkspaceFileHandlingOverride
    }
  }
  workspace(id: $workspaceId) {
    gitSyncStatus {
      openConflicts
      openDocConflicts
      openFileConflicts
      totalBindings
      totalDocBindings
      totalFileBindings
    }
    gitSyncRuns(take: 10) {
      id
      status
      docsCreated
      docsUpdated
      docsDeleted
      conflictsFound
      filesPulled
      filesPushed
      filesDeleted
      filesDenied
      filesWarned
      foldersSynced
      fileDiagnostics {
        repoPath
        kind
        detectedMime
        message
      }
    }
    gitSyncBindings {
      id
      repoPath
      baselineRepoPath
      sourceFormat
      tombstone
    }
    gitSyncFileConflicts(resolved: false) {
      id
      bindingId
      blobKey
      repoPath
      conflictType
      resolution
      allowedResolutions
      gitHash
      myoxusHash
      baselineHash
    }
    gitSyncFileBindings {
      id
      blobKey
      repoPath
      contentHash
      mimeType
      fileSize
      tombstoned
    }
  }
}
```

```graphql
mutation ResolveFileConflict($input: ResolveFileConflictInput!) {
  resolveGitSyncFileConflict(input: $input)
}
```
