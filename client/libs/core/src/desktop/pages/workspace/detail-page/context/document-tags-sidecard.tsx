// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

import { useNavigateHelper } from "@myoxus/core/components/hooks/use-navigate-helper";
import {
  InlineTagList,
  type TagLike,
  WorkspaceTagsInlineEditor,
} from "@myoxus/core/components/tags";
import { TagService } from "@myoxus/core/modules/tag";
import { WorkspaceService } from "@myoxus/core/modules/workspace";
import { useI18n } from "@myoxus/i18n";
import { PlusIcon } from "@myoxus/icons/react";
import { useLiveData, useService } from "@myoxus/infra";
import { Button, Divider, EmptyState, Group, Stack } from "@myoxus/ui-facade";
import { useCallback, useMemo } from "react";

export function DocumentTagsSidecard({
  docId,
  readonly,
}: {
  docId: string;
  readonly: boolean;
}) {
  const t = useI18n();
  const tagService = useService(TagService);
  const workspace = useService(WorkspaceService).workspace;
  const navigator = useNavigateHelper();
  const catalogState = useLiveData(tagService.tagList.catalogState$);
  const assignmentState = useLiveData(
    tagService.tagList.assignmentState$(docId),
  );
  const tagMetas = useLiveData(tagService.tagList.tagMetas$);
  const selectedTags = useLiveData(tagService.tagList.tagIdsByPageId$(docId));

  const selectedEntries = useMemo<TagLike[]>(() => {
    const byId = new Map(tagMetas.map((entry) => [entry.id, entry]));
    const matched: TagLike[] = [];
    for (const id of selectedTags) {
      const meta = byId.get(id);
      if (meta) {
        matched.push({
          archived: meta.archived,
          color: meta.color,
          description: meta.description ?? undefined,
          id: meta.id,
          name: meta.name,
        });
      }
    }
    return matched;
  }, [selectedTags, tagMetas]);

  const commit = useCallback(
    (nextIds: string[]) => tagService.tagList.setPageTags(docId, nextIds),
    [docId, tagService.tagList],
  );
  const jumpToTag = useCallback(
    (tagId: string) => {
      navigator.jumpToTag(workspace.id, tagId);
    },
    [navigator, workspace.id],
  );

  const ready =
    catalogState.status === "ready" && assignmentState.status === "ready";
  const hasVisibleTags = selectedEntries.length > 0;

  const addButton =
    !readonly && ready ? (
      <Button
        aria-haspopup="menu"
        data-myoxus-ui-role="document-tags-add-action"
        data-testid="document-tags-add"
        prefix={<PlusIcon />}
        variant="primary"
      >
        {t["com.myoxus.tags.assignment.add"]()}
      </Button>
    ) : null;

  return (
    <Stack
      data-myoxus-ui-role="document-tags-sidecard"
      data-testid="document-tags-sidecard"
      pt="sm"
    >
      {!ready ? (
        <WorkspaceTagsInlineEditor
          commit={commit}
          assignmentState={assignmentState}
          jumpToTag={jumpToTag}
          readonly
          menuPanelWidth="display"
          selectedTags={selectedTags}
          tagMode="inline-tag"
        />
      ) : (
        <>
          {hasVisibleTags ? (
            <>
              <InlineTagList tagMode="inline-tag" tags={selectedEntries} />
              {!readonly ? <Divider /> : null}
            </>
          ) : (
            <EmptyState
              title={
                readonly
                  ? t["com.myoxus.tags.assignment.readonly-empty"]()
                  : t["com.myoxus.tags.assignment.empty"]()
              }
              cta={null}
              data-testid="document-tags-empty"
            />
          )}
          {!readonly && addButton ? (
            <Group
              justify={hasVisibleTags ? "flex-end" : "center"}
              data-myoxus-ui-role={
                hasVisibleTags ? "document-tags-actions" : undefined
              }
            >
              <WorkspaceTagsInlineEditor
                commit={commit}
                assignmentState={assignmentState}
                jumpToTag={jumpToTag}
                readonly={false}
                menuPanelWidth="display"
                selectedTags={selectedTags}
                tagMode="inline-tag"
                trigger={addButton}
              />
            </Group>
          ) : null}
        </>
      )}
    </Stack>
  );
}
