// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

import { GlobalDialogService } from "@myoxus/core/modules/dialogs";
import { EditorService } from "@myoxus/core/modules/editor";
import { AuthService, ServerService } from "@myoxus/core/modules/server";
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
  templateImport?: PublicTemplateImportSpec;
}

/** Opens the workspace template import flow when viewing a template share link. */
export function ImportTemplateAction({
  spec,
}: {
  spec: PublicTemplateImportSpec;
}) {
  const copy = useI18n();
  const dialogs = useService(GlobalDialogService);

  const launchImport = useCallback(() => {
    dialogs.open("import-template", {
      snapshotUrl: spec.snapshotUrl,
      templateMode: spec.mode,
      templateName: spec.name,
    });
  }, [dialogs, spec.mode, spec.name, spec.snapshotUrl]);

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
      onClick={() => activeEditor.togglePresentation()}
      prefix={<PresentationIcon />}
      variant={presenting ? "primary" : "secondary"}
    >
      {copy["com.myoxus.share-page.header.present"]()}
    </UI.Button>
  );
}

/** Sign-in CTA for anonymous visitors on a public share route. */
export function ShareSignInAction() {
  const copy = useI18n();
  const dialogs = useService(GlobalDialogService);
  const activeServerId = useService(ServerService).server.id;

  const triggerSignIn = useCallback(() => {
    dialogs.open("sign-in", { server: activeServerId });
  }, [activeServerId, dialogs]);

  return (
    <UI.Button
      data-testid="share-page-sign-in-button"
      onClick={triggerSignIn}
      variant="secondary"
    >
      {copy["com.myoxus.auth.sign.in"]()}
    </UI.Button>
  );
}

/** Authenticated visitor avatar and sign-out menu for public share headers. */
export function ShareUserAvatarMenu() {
  const copy = useI18n();
  const auth = useService(AuthService);
  const currentAccount = useLiveData(auth.session.account$);
  const sessionStatus = useLiveData(auth.session.status$);

  if (sessionStatus === "unauthenticated") {
    return <ShareSignInAction />;
  }

  if (!currentAccount) {
    return <UI.Skeleton height={32} variant="circular" width={32} />;
  }

  return (
    <UI.Menu
      items={
        <UI.MenuPanel>
          <UI.SidebarIdentitySummary>
            <UI.Avatar
              name={currentAccount.label}
              size="sm"
              url={currentAccount.avatar ?? undefined}
            />
            <UI.SidebarIdentityText>
              <UI.MyoxusText typographySlot="body-small">
                {currentAccount.label}
              </UI.MyoxusText>
              <UI.MyoxusText tone="secondary" typographySlot="caption">
                {currentAccount.email}
              </UI.MyoxusText>
            </UI.SidebarIdentityText>
          </UI.SidebarIdentitySummary>
          <UI.MenuSeparator />
          <UI.MenuItem
            data-testid="share-page-sign-out-option"
            onSelect={() => {
              void auth.signOut();
            }}
            prefixIcon={<SignOutIcon />}
            type="danger"
          >
            {copy["com.myoxus.workspace.cloud.account.logout"]()}
          </UI.MenuItem>
        </UI.MenuPanel>
      }
    >
      <UI.HeaderActionAvatarButton
        aria-label={currentAccount.label}
        data-testid="share-page-user-avatar"
      >
        <UI.Avatar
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
  mode,
  templateImport,
}: ShareHeaderActionsProps) {
  const canPresent = mode === "edgeless";
  const hasLeadingActions = Boolean(templateImport || canPresent);

  return (
    <UI.HeaderActionGroup data-myoxus-ui-role="share-header-actions">
      {templateImport ? (
        <UI.HeaderActionPrioritySlot priority="wide">
          <ImportTemplateAction spec={templateImport} />
        </UI.HeaderActionPrioritySlot>
      ) : null}
      {canPresent ? (
        <UI.HeaderActionPrioritySlot priority="wide">
          <PresentAction />
        </UI.HeaderActionPrioritySlot>
      ) : null}
      {hasLeadingActions ? <UI.HeaderActionDivider /> : null}
      <ShareUserAvatarMenu />
    </UI.HeaderActionGroup>
  );
}
