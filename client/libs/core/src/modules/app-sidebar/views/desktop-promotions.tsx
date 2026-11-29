// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

import { useAppUpdater } from "@myoxus/core/components/hooks/use-app-updater";
import {
  OpenInAppService,
  OpenLinkMode,
} from "@myoxus/core/modules/open-in-app";
import { useDownloadUrl } from "@myoxus/core/modules/open-in-app/get-download-url";
import { UrlService } from "@myoxus/core/modules/url";
import { Trans, useI18n } from "@myoxus/i18n";
import {
  CloseIcon,
  DownloadIcon,
  NewIcon,
  ResetIcon,
} from "@myoxus/icons/react";
import { useLiveData, useService } from "@myoxus/infra";
import { track } from "@myoxus/track";
import * as UI from "@myoxus/ui-facade";
import { SidebarPromoProductMark } from "@myoxus/ui-facade";
import { type CSSProperties, type ReactNode, Suspense, useState } from "react";

export type AppUpdaterButtonProps = {
  appQuitting: boolean;
  changelogUnread: boolean;
  className?: string;
  downloadProgress: number | null;
  onDismissChangelog: () => void;
  onDownloadUpdate: () => void;
  onOpenChangelog: () => void;
  onQuitAndInstall: () => void;
  style?: CSSProperties;
  updateAvailable: { allowAutoUpdate: boolean; version: string } | null;
  updateReady: boolean;
};

interface ResolvedBannerDescriptor {
  detail?: ReactNode;
  disabled: boolean;
  hoverLabel?: ReactNode;
  icon?: ReactNode;
  label: ReactNode;
  onTrigger: () => void;
  progress?: number | null;
}

function buildUpdaterDescriptor(
  props: AppUpdaterButtonProps,
  copy: ReturnType<typeof useI18n>,
  openExternalChangelog: () => void,
): ResolvedBannerDescriptor | null {
  const release = props.updateAvailable;
  if (props.updateReady) {
    return {
      detail: release?.version,
      disabled: props.appQuitting,
      hoverLabel: props.appQuitting
        ? copy["Loading"]()
        : copy["com.myoxus.appUpdater.installUpdate"](),
      icon: <ResetIcon aria-hidden />,
      label: copy["com.myoxus.appUpdater.updateAvailable"](),
      onTrigger: props.onQuitAndInstall,
    };
  }
  if (!release) return null;
  if (release.allowAutoUpdate && props.downloadProgress !== null) {
    return {
      detail: release.version,
      disabled: true,
      label: copy["com.myoxus.appUpdater.downloading"](),
      onTrigger: () => undefined,
      progress: props.downloadProgress,
    };
  }
  if (release.allowAutoUpdate) {
    return {
      detail: release.version,
      disabled: props.appQuitting,
      hoverLabel: copy["com.myoxus.appUpdater.downloadUpdate"](),
      icon: <DownloadIcon aria-hidden />,
      label: copy["com.myoxus.appUpdater.downloadUpdate"](),
      onTrigger: props.onDownloadUpdate,
    };
  }
  return {
    detail: release.version,
    disabled: props.appQuitting,
    hoverLabel: copy["com.myoxus.appUpdater.openDownloadPage"](),
    icon: <DownloadIcon aria-hidden />,
    label: copy["com.myoxus.appUpdater.updateAvailable"](),
    onTrigger: openExternalChangelog,
  };
}

/** Sidebar row linking to the desktop client download page. */
export function AppDownloadButton(props: {
  className?: string;
  style?: CSSProperties;
}) {
  const t = useI18n();
  const targetHref = useDownloadUrl();

  return (
    <UI.SidebarNavItem
      className={props.className}
      icon={<DownloadIcon />}
      onClick={() => {
        track.$.navigationPanel.bottomButtons.downloadApp();
        window.open(targetHref, "_blank", "noopener,noreferrer");
      }}
      style={props.style}
    >
      {t["com.myoxus.other-page.nav.download-app"]()}
    </UI.SidebarNavItem>
  );
}

/** Dismissible browser-web handoff card inviting users to open or download the desktop app. */
export function OpenInAppCard() {
  const copy = useI18n();
  const handoff = useService(OpenInAppService);
  const bannerVisible = useLiveData(handoff.showOpenInAppBanner$);
  const targetHref = useDownloadUrl();
  const [savePreference, setSavePreference] = useState(false);

  const dismissLabel = copy["com.myoxus.open-in-app.card.button.dismiss"]();
  const handleDismiss = () => {
    handoff.dismissBanner(
      savePreference ? OpenLinkMode.OPEN_IN_WEB : undefined,
    );
  };
  const handleLaunch = () => {
    handoff.showOpenInAppPage();
    if (savePreference) {
      handoff.dismissBanner(OpenLinkMode.OPEN_IN_DESKTOP_APP);
    }
  };

  return (
    <UI.SidebarPromoCard
      actions={
        <>
          <UI.Button
            data-myoxus-ui-role="button:compact"
            onClick={handleDismiss}
            variant="secondary"
          >
            {dismissLabel}
          </UI.Button>
          <UI.Button
            data-myoxus-ui-role="button:compact"
            onClick={handleLaunch}
            variant="primary"
          >
            {copy["com.myoxus.open-in-app.card.button.open"]()}
          </UI.Button>
        </>
      }
      closeAction={
        <UI.IconButton
          aria-label={dismissLabel}
          data-myoxus-ui-role="button:icon-only:promo-dismiss"
          icon={<CloseIcon aria-hidden />}
          onClick={handleDismiss}
          size="xs"
          variant="plain"
        />
      }
      controls={
        <UI.Checkbox
          checked={savePreference}
          label={copy["com.myoxus.open-in-app.card.remember"]()}
          onChange={() => setSavePreference((flag) => !flag)}
        />
      }
      data-myoxus-ui-role="sidebar-promo-card"
      data-testid="open-in-app-card"
      hidden={!bannerVisible}
      hideOnErrorStatus
      icon={<SidebarPromoProductMark />}
      title={copy["com.myoxus.open-in-app.card.title"]()}
    >
      <Trans i18nKey="com.myoxus.open-in-app.card.subtitle">
        Don&apos;t have the app?
        <UI.InlineLink href={targetHref} rel="noreferrer" target="_blank">
          Click to download
        </UI.InlineLink>
        .
      </Trans>
    </UI.SidebarPromoCard>
  );
}

/** Electron desktop sidebar banner surfacing available updates or unread release notes. */
export function AppUpdaterButton(props: AppUpdaterButtonProps) {
  const copy = useI18n();
  const urlService = useService(UrlService);

  if (!props.updateAvailable && !props.changelogUnread) {
    return null;
  }

  if (!props.updateAvailable && props.changelogUnread) {
    const dismissButton = (
      <UI.IconButton
        aria-label={copy["common.hide"]()}
        icon={<CloseIcon aria-hidden />}
        onClick={props.onDismissChangelog}
        size="xs"
        variant="plain"
      />
    );
    return (
      <UI.SidebarNavItem
        actions={dismissButton}
        actionsInteractive
        className={props.className}
        icon={<NewIcon aria-hidden />}
        label={copy["com.myoxus.appUpdater.whatsNew"]()}
        onClick={props.onOpenChangelog}
        style={props.style}
      />
    );
  }

  const descriptor = buildUpdaterDescriptor(props, copy, () =>
    urlService.openPopupWindow(BUILD_CONFIG.changelogUrl),
  );
  if (!descriptor) return null;

  const promoNode = (
    <UI.SidebarPromoAction
      className={props.className}
      data-has-update={Boolean(props.updateAvailable)}
      data-myoxus-ui-role="sidebar-promo-action"
      detail={descriptor.detail}
      disabled={descriptor.disabled}
      hoverLabel={descriptor.hoverLabel}
      icon={descriptor.icon}
      label={descriptor.label}
      onClick={descriptor.onTrigger}
      progressValue={descriptor.progress}
      style={props.style}
      updating={props.appQuitting}
    />
  );

  return props.updateAvailable?.version ? (
    <UI.Tooltip content={props.updateAvailable.version} side="top">
      {promoNode}
    </UI.Tooltip>
  ) : (
    promoNode
  );
}

function DesktopUpdaterSlot() {
  const copy = useI18n();
  const updater = useAppUpdater();
  const autoEnabled = updater.nativeUpdatesEnabled;

  return (
    <>
      {updater.externalMacosInstall ? (
        <UI.Tooltip
          content={copy[
            "com.myoxus.aboutMyoxus.checkUpdate.subtitle.external-macos-install"
          ]()}
          side="top"
        >
          <UI.SidebarNavItem
            icon={<DownloadIcon aria-hidden />}
            label={copy["com.myoxus.appUpdater.openDownloadPage"]()}
            onClick={updater.openDownloadPage}
          />
        </UI.Tooltip>
      ) : null}
      <AppUpdaterButton
        appQuitting={updater.appQuitting}
        changelogUnread={updater.changelogUnread}
        downloadProgress={autoEnabled ? updater.downloadProgress : null}
        onDismissChangelog={updater.dismissChangelog}
        onDownloadUpdate={updater.downloadUpdate}
        onOpenChangelog={updater.openChangelog}
        onQuitAndInstall={updater.quitAndInstall}
        updateAvailable={autoEnabled ? updater.updateAvailable : null}
        updateReady={autoEnabled && Boolean(updater.updateReady)}
      />
    </>
  );
}

/** Suspense-wrapped Electron desktop updater banner mounted in the sidebar footer. */
export function UpdaterButton() {
  return (
    <Suspense>
      <DesktopUpdaterSlot />
    </Suspense>
  );
}
