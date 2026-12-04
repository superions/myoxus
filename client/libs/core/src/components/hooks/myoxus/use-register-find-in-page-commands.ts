import {
  PreconditionStrategy,
  registerMyoxusCommand,
} from "@myoxus/core/commands";
import { FindInPageService } from "@myoxus/core/modules/find-in-page/services/find-in-page";
import { shouldIgnoreFindHotkey } from "@myoxus/core/modules/find-replace";
import { GlobalContextService } from "@myoxus/core/modules/global-context";
import { useServiceOptional } from "@myoxus/infra";
import { track } from "@myoxus/track";
import { createMyoxusHotkeyHandler } from "@myoxus/ui-facade";
import { useCallback, useEffect } from "react";

export function useRegisterFindInPageCommands() {
  const findInPage = useServiceOptional(FindInPageService)?.findInPage;
  const globalContext = useServiceOptional(GlobalContextService)?.globalContext;
  const showFindInPage = useCallback(() => {
    // get the selected text in page
    const selection = window.getSelection();
    const selectedText = selection?.toString();

    findInPage?.findInPage(selectedText);
  }, [findInPage]);

  useEffect(() => {
    if (!BUILD_CONFIG.isElectron) {
      return;
    }
    const unsubs: Array<() => void> = [];
    unsubs.push(
      registerMyoxusCommand({
        preconditionStrategy: PreconditionStrategy.Never,
        id: `affine:find-in-page`,
        keyBinding: {
          binding: "$mod+f",
          skipRegister: true,
        },
        icon: null,
        label: "",
        run() {
          track.$.cmdk.general.findInPage();
          showFindInPage();
        },
      }),
    );

    // Yield on active non-trashed document routes (where Document Find & Replace
    // owns `$mod+f`) and inside dialogs / PDF viewers so Electron never opens
    // duplicate find bars.
    const hotkeyListener = createMyoxusHotkeyHandler([
      [
        "$mod+f",
        (event) => {
          if (globalContext?.isDoc.get() && !globalContext?.isTrashDoc.get()) {
            return;
          }
          if (shouldIgnoreFindHotkey(event)) {
            return;
          }
          event.preventDefault();
          track.$.cmdk.general.findInPage();
          showFindInPage();
        },
      ],
    ]);

    window.addEventListener("keydown", hotkeyListener);
    unsubs.push(() => {
      window.removeEventListener("keydown", hotkeyListener);
    });

    return () => {
      unsubs.forEach((unsub) => unsub());
    };
  }, [findInPage, globalContext, showFindInPage]);
}
