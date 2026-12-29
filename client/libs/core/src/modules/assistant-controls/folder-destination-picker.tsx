// SPDX-License-Identifier: AGPL-3.0-or-later
// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors

import { OrganizeService } from "@myoxus/core/modules/organize";
import {
  type GlobalState,
  GlobalStateService,
} from "@myoxus/core/modules/storage";
import { WorkspaceService } from "@myoxus/core/modules/workspace";
import { useI18n } from "@myoxus/i18n";
import { useLiveData, useService, useServiceOptional } from "@myoxus/infra";
import { FormSelect, Input, Stack } from "@myoxus/ui-facade";
import { useEffect, useMemo, useRef } from "react";

const ROOT_VALUE = "__root__";
const NEW_FOLDER_VALUE = "__new__";

export function assistantFolderStorageKey(
  workspaceId: string,
  scopeKey: string,
): string {
  return `myoxus:assistant-folder:${workspaceId}:${scopeKey}`;
}

export function rememberAssistantFolder(
  globalState: GlobalState | null | undefined,
  workspaceId: string,
  scopeKey: string,
  folderId: string | null | undefined,
): void {
  if (!globalState) return;
  const key = assistantFolderStorageKey(workspaceId, scopeKey);
  if (folderId) {
    globalState.set(key, folderId);
  } else {
    globalState.del(key);
  }
}

export interface FolderDestinationValue {
  folderId: string | null;
  newFolderName: string;
  /** True when the user explicitly selected "+ Create new folder…". */
  creatingNew?: boolean;
}

export interface FolderDestinationPickerProps {
  /** Scope identifier for remembering last-used folder per workspace. */
  scopeKey: string;
  value: FolderDestinationValue;
  onChange: (next: FolderDestinationValue) => void;
  /** When false, skips restoring the remembered folder on mount (e.g. editing or after user selection). */
  restoreRemembered?: boolean;
  label?: string;
  disabled?: boolean;
  error?: string | null;
  testId?: string;
}

interface FolderOption {
  id: string;
  pathLabel: string;
}

function buildFolderOptions(
  rows: readonly {
    id: string;
    parentId: string | null;
    type: string;
    data: string;
  }[],
): FolderOption[] {
  const byId = new Map(rows.map((row) => [row.id, row]));
  const options: FolderOption[] = [];

  for (const row of rows) {
    if (row.type !== "folder" || !row.data.trim()) continue;
    const segments: string[] = [];
    const visited = new Set<string>();
    let current: typeof row | undefined = row;
    let valid = true;
    while (current) {
      if (visited.has(current.id)) {
        valid = false;
        break;
      }
      visited.add(current.id);
      if (current.type === "workspace-root") break;
      if (current.type !== "folder" || !current.data.trim()) {
        valid = false;
        break;
      }
      segments.unshift(current.data.trim());
      current = current.parentId ? byId.get(current.parentId) : undefined;
    }
    if (valid && segments.length > 0) {
      options.push({
        id: row.id,
        pathLabel: segments.join(" / "),
      });
    }
  }

  return options.sort((a, b) => a.pathLabel.localeCompare(b.pathLabel));
}

export function resolveFolderPathLabel(
  rows: readonly {
    id: string;
    parentId: string | null;
    type: string;
    data: string;
  }[],
  folderId: string | null | undefined,
): string | null {
  if (!folderId) return null;
  return (
    buildFolderOptions(rows).find((option) => option.id === folderId)
      ?.pathLabel ?? null
  );
}

/**
 * Reusable workspace Organizer folder destination picker with per-scope last
 * used folder recall and inline atomic "New folder" entry.
 */
export function FolderDestinationPicker({
  scopeKey,
  value,
  onChange,
  restoreRemembered = true,
  label,
  disabled = false,
  error = null,
  testId = "folder-destination-picker",
}: FolderDestinationPickerProps) {
  const t = useI18n();
  const organizeService = useService(OrganizeService);
  const workspace = useService(WorkspaceService).workspace;
  const globalState = useServiceOptional(GlobalStateService)?.globalState;
  const rows = useLiveData(organizeService.folderTree.allFolderRows$);
  const restoredRef = useRef(false);

  const folders = useMemo(() => buildFolderOptions(rows), [rows]);
  const isCreatingNew = Boolean(
    value.creatingNew || value.newFolderName.trim().length > 0,
  );

  // Restore last-used folder for this workspace + scope once folders hydrate.
  useEffect(() => {
    if (
      !restoreRemembered ||
      restoredRef.current ||
      isCreatingNew ||
      value.folderId !== null ||
      !globalState ||
      folders.length === 0
    ) {
      return;
    }
    restoredRef.current = true;
    const saved = globalState.get<string>(
      assistantFolderStorageKey(workspace.id, scopeKey),
    );
    if (saved && folders.some((folder) => folder.id === saved)) {
      onChange({ folderId: saved, newFolderName: "", creatingNew: false });
    }
  }, [
    folders,
    globalState,
    isCreatingNew,
    onChange,
    restoreRemembered,
    scopeKey,
    value.folderId,
    workspace.id,
  ]);

  const selectValue = isCreatingNew
    ? NEW_FOLDER_VALUE
    : (value.folderId ?? ROOT_VALUE);

  const selectData = useMemo(
    () => [
      {
        value: ROOT_VALUE,
        label: t["com.myoxus.assistant-controls.folder.root"](),
      },
      ...folders.map((folder) => ({
        value: folder.id,
        label: folder.pathLabel,
      })),
      {
        value: NEW_FOLDER_VALUE,
        label: t["com.myoxus.assistant-controls.folder.new-option"](),
      },
    ],
    [folders, t],
  );

  return (
    <Stack
      gap="xs"
      data-testid={testId}
      data-myoxus-ui-role="folder-destination-picker"
    >
      <FormSelect
        label={label ?? t["com.myoxus.assistant-controls.folder.label"]()}
        searchable
        disabled={disabled}
        value={selectValue}
        data={selectData}
        onChange={(nextValue) => {
          if (!nextValue || nextValue === ROOT_VALUE) {
            onChange({ folderId: null, newFolderName: "", creatingNew: false });
            return;
          }
          if (nextValue === NEW_FOLDER_VALUE) {
            onChange({
              folderId: null,
              newFolderName: value.newFolderName,
              creatingNew: true,
            });
            return;
          }
          onChange({
            folderId: nextValue,
            newFolderName: "",
            creatingNew: false,
          });
        }}
        data-testid={`${testId}-select`}
      />

      {isCreatingNew ? (
        <Input
          label={t["com.myoxus.assistant-controls.folder.new-name-label"]()}
          value={value.newFolderName}
          disabled={disabled}
          placeholder={t[
            "com.myoxus.assistant-controls.folder.new-name-placeholder"
          ]()}
          error={error ?? undefined}
          status={error ? "error" : "default"}
          onChange={(nextName) =>
            onChange({
              folderId: null,
              newFolderName: nextName,
              creatingNew: true,
            })
          }
          data-testid={`${testId}-new-name-input`}
        />
      ) : null}
    </Stack>
  );
}
