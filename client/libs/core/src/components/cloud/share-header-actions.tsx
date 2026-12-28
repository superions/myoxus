// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

import { useAsyncCallback } from "@myoxus/core/components/hooks/myoxus-async-hooks";
import { useNavigateHelper } from "@myoxus/core/components/hooks/use-navigate-helper";
import { GlobalDialogService } from "@myoxus/core/modules/dialogs";
import { EditorService } from "@myoxus/core/modules/editor";
import { AuthService } from "@myoxus/core/modules/server";
import { useI18n } from "@myoxus/i18n";
import { PresentationIcon, SignOutIcon } from "@myoxus/icons/react";
import { useLiveData, useService } from "@myoxus/infra";
import * as UI from "@myoxus/ui-facade";
import type { DocMode } from "@virgultum/editor/model";
import { useCallback } from "react";

export interface PublicTemplateImportSpec {
  name: string;
  snapshotUrl: string;
  mode: DocMode;
}

export interface ShareHeaderActionsProps {
  mode: DocMode;
  isTemplate?: boolean;
  templateImport?: PublicTemplateImportSpec;
}

/** Navigates to the template import route when viewing a template share link. */
export function ImportTemplateAction({
  spec,
}: {
  spec: PublicTemplateImportSpec;
}) {
  const copy = useI18n();
  const { jumpToImportTemplate } = useNavigateHelper();

  const launchImport = useCallback(() => {
    jumpToImportTemplate(spec.name, spec.snapshotUrl);
  }, [jumpToImportTemplate, spec.name, spec.snapshotUrl]);

  return (
    <UI.Button onClick={launchImport} variant="primary">
      {copy["com.myoxus.share-page.header.import-template"]()}
    </UI.Button>
  );
}

/** Toggles edgeless presentation mode on a shared edgeless canvas. */
export function PresentAction() {
  const copy = useI18n();
  const activeEditor = useService(EditorService).editor;
  const presenting = useLiveData(activeEditor.isPresenting$);

  return (
    <UI.Button
      disabled={presenting}
      onClick={() => activeEditor.togglePresentation()}
      prefix={<PresentationIcon />}
      variant="primary"
    >
      {copy["com.myoxus.share-page.header.present"]()}
    </UI.Button>
  );
}

/** Sign-in CTA for anonymous visitors on a public share route. */
export function ShareSignInAction() {
  const copy = useI18n();
  const dialogs = useService(GlobalDialogService);

  const triggerSignIn = useCallback(() => {
    dialogs.open("sign-in", {});
  }, [dialogs]);

  return (
    <UI.Button
      data-testid="share-page-sign-in-button"
      onClick={triggerSignIn}
      variant="secondary"
    >
      {copy["com.myoxus.share-page.header.login"]()}
    </UI.Button>
  );
}

/** Authenticated visitor avatar and sign-out menu for public share headers. */
export function ShareUserAvatarMenu() {
  const copy = useI18n();
  const auth = useService(AuthService);
  const navigateHelper = useNavigateHelper();
  const currentAccount = useLiveData(auth.session.account$);
  const sessionStatus = useLiveData(auth.session.status$);

  const handleSignOut = useAsyncCallback(async () => {
    await auth.signOut();
    navigateHelper.jumpToSignIn();
  }, [auth, navigateHelper]);

  if (sessionStatus === "unauthenticated") {
    return <ShareSignInAction />;
  }

  if (!currentAccount) {
    return <UI.Skeleton height="2rem" variant="circular" width="2rem" />;
  }

  return (
    <UI.Menu
      contentOptions={{ align: "end" }}
      items={
        <>
          <UI.MenuPanel panelPadding="comfortable">
            <UI.SidebarIdentitySummary>
              <UI.Avatar
                colorfulFallback
                name={currentAccount.label}
                size="md"
                url={currentAccount.avatar ?? undefined}
              />
              <UI.SidebarIdentityText>
                <UI.MyoxusText
                  component="span"
                  tone="primary"
                  truncate
                  typographySlot="nav"
                >
                  {currentAccount.label}
                </UI.MyoxusText>
                <UI.MyoxusText
                  component="span"
                  tone="secondary"
                  truncate
                  typographySlot="body-small"
                >
                  {currentAccount.email}
                </UI.MyoxusText>
              </UI.SidebarIdentityText>
            </UI.SidebarIdentitySummary>
          </UI.MenuPanel>
          <UI.MenuSeparator />
          <UI.MenuItem
            data-testid="share-page-sign-out-option"
            onSelect={handleSignOut}
            prefixIcon={<SignOutIcon />}
            type="danger"
          >
            {copy["com.myoxus.workspace.cloud.account.logout"]()}
          </UI.MenuItem>
        </>
      }
    >
      <UI.HeaderActionAvatarButton
        aria-label={currentAccount.label}
        data-testid="share-page-user-avatar"
      >
        <UI.Avatar
          colorfulFallback
          name={currentAccount.label}
          size="sm"
          url={currentAccount.avatar ?? undefined}
        />
      </UI.HeaderActionAvatarButton>
    </UI.Menu>
  );
}

/** Right-aligned header action strip for public share pages. */
export function ShareHeaderActions({
  isTemplate,
  mode,
  templateImport,
}: ShareHeaderActionsProps) {
  if (isTemplate || templateImport) {
    const spec: PublicTemplateImportSpec = templateImport ?? {
      mode,
      name: "",
      snapshotUrl: "",
    };
    return (
      <UI.HeaderActionGroup data-myoxus-ui-role="share-header-actions">
        <ImportTemplateAction spec={spec} />
      </UI.HeaderActionGroup>
    );
  }

  const canPresent = mode === "edgeless";

  return (
    <UI.HeaderActionGroup data-myoxus-ui-role="share-header-actions">
      {canPresent ? (
        <>
          <UI.HeaderActionPrioritySlot priority="wide">
            <PresentAction />
          </UI.HeaderActionPrioritySlot>
          <UI.HeaderActionDivider priority="wide" />
        </>
      ) : null}
      <ShareUserAvatarMenu />
    </UI.HeaderActionGroup>
  );
}
