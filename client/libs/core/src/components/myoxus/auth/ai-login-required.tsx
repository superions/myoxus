import { GlobalDialogService } from "@myoxus/core/modules/dialogs";
import { useI18n } from "@myoxus/i18n";
import { LiveData, useLiveData, useService } from "@myoxus/infra";
import { useConfirmModal } from "@myoxus/ui-facade";
import { useCallback, useEffect } from "react";

export const showAILoginRequired$ = new LiveData(false);

export const AiLoginRequiredModal = () => {
  const t = useI18n();
  const open = useLiveData(showAILoginRequired$);
  const setOpen = useCallback((next: boolean) => {
    showAILoginRequired$.next(next);
  }, []);
  const globalDialogService = useService(GlobalDialogService);
  const { openConfirmModal, closeConfirmModal } = useConfirmModal();

  const openSignIn = useCallback(() => {
    globalDialogService.open("sign-in", {});
  }, [globalDialogService]);

  useEffect(() => {
    if (open) {
      openConfirmModal({
        title: t["com.myoxus.ai.login-required.dialog-title"](),
        description: t["com.myoxus.ai.login-required.dialog-content"](),
        onConfirm: () => {
          setOpen(false);
          openSignIn();
        },
        confirmText: t["com.myoxus.ai.login-required.dialog-confirm"](),
        confirmButtonOptions: {
          variant: "primary",
        },
        cancelText: t["com.myoxus.ai.login-required.dialog-cancel"](),
        onOpenChange: setOpen,
      });
    } else {
      closeConfirmModal();
    }
  }, [closeConfirmModal, open, openConfirmModal, openSignIn, setOpen, t]);

  return null;
};
