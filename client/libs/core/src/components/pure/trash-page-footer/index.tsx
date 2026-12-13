import { useAsyncCallback } from "../../hooks/myoxus-async-hooks";
import { useGuard } from "@myoxus/core/components/guard";
import type { DocRecord } from "@myoxus/core/modules/doc";
import { WorkspaceService } from "@myoxus/core/modules/workspace";
import { useI18n } from "@myoxus/i18n";
import { ArchiveRestoreIcon, DeleteIcon } from "@myoxus/icons/react";
import { useService } from "@myoxus/infra";
import {
  ConfirmModal,
  Group,
  IconButton,
  MyoxusText,
  notify,
} from "@myoxus/ui-facade";
import { useCallback, useState } from "react";

import { useDocumentOperations } from "../../../components/hooks/myoxus/use-document-operations";
import { useNavigateHelper } from "../../../components/hooks/use-navigate-helper";

export const TrashPageFooter = ({
  doc,
}: {
  doc: Pick<DocRecord, "id" | "meta$">;
}) => {
  const workspace = useService(WorkspaceService).workspace;
  const t = useI18n();
  const { jumpToPage } = useNavigateHelper();
  const { permanentlyDeletePage, restoreFromTrash } = useDocumentOperations();
  const [open, setOpen] = useState(false);
  const canRestore = useGuard("Doc_Restore", doc.id);
  const canDelete = useGuard("Doc_Delete", doc.id);
  const hintText = t["com.myoxus.cmdk.editor.trash-footer-hint"]();

  const onRestore = useAsyncCallback(async () => {
    await restoreFromTrash(doc.id);
    notify({
      title: t["com.myoxus.toastMessage.restored"]({
        title: doc.meta$.value.title || "Untitled",
      }),
    });
  }, [doc.id, doc.meta$.value.title, restoreFromTrash, t]);

  const onConfirmDelete = useCallback(async () => {
    jumpToPage(workspace.id, "all");
    await permanentlyDeletePage(doc.id);
    notify({ title: t["com.myoxus.toastMessage.permanentlyDeleted"]() });
  }, [jumpToPage, workspace.id, permanentlyDeletePage, doc.id, t]);

  const onDelete = useCallback(() => {
    setOpen(true);
  }, []);

  return (
    <Group
      align="center"
      data-myoxus-ui-role="trash-page-footer"
      gap="md"
      justify="space-between"
      miw={0}
      py="2xs"
      w="100%"
      wrap="nowrap"
    >
      <MyoxusText
        data-myoxus-ui-role="trash-page-footer-hint"
        flex="1 1 auto"
        miw={0}
        tone="secondary"
        truncate
        typographySlot="card-title"
      >
        {hintText}
      </MyoxusText>
      <Group
        align="center"
        data-myoxus-ui-role="trash-page-footer-actions"
        flex="0 0 auto"
        gap="sm"
        justify="flex-end"
        wrap="nowrap"
      >
        <IconButton
          tooltip={t["com.myoxus.trashOperation.restoreIt"]()}
          data-testid="page-restore-button"
          variant="primary"
          disabled={!canRestore}
          onClick={onRestore}
          icon={<ArchiveRestoreIcon />}
        />
        <IconButton
          tooltip={t["com.myoxus.trashOperation.deletePermanently"]()}
          variant="error"
          disabled={!canDelete}
          onClick={onDelete}
          icon={<DeleteIcon />}
        />
      </Group>
      <ConfirmModal
        title={t["com.myoxus.trashOperation.delete.title"]()}
        cancelText={t["com.myoxus.confirmModal.button.cancel"]()}
        description={t["com.myoxus.trashOperation.delete.description"]()}
        confirmText={t["com.myoxus.trashOperation.delete"]()}
        confirmButtonOptions={{
          variant: "error",
        }}
        open={open}
        onConfirm={onConfirmDelete}
        onOpenChange={setOpen}
      />
    </Group>
  );
};
