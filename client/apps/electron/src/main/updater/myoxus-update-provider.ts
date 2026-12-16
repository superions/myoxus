// SPDX-License-Identifier: AGPL-3.0-or-later

import { Buffer } from "node:buffer";
import { createHash } from "node:crypto";
import type { OutgoingHttpHeaders } from "node:http";

import type { CustomPublishOptions } from "builder-util-runtime";
import {
  type AppUpdater,
  Provider,
  type ResolvedUpdateFileInfo,
} from "electron-updater";

import {
  defaultReleaseFeedForChannel,
  type DesktopReleaseChannel,
  type DesktopUpdateTarget,
  findUpdateManifestAsset,
  type MyoxusUpdateInfo,
  parseUpdateManifest,
  parseReleasePayload,
  parseFeedRepository,
  selectDesktopRelease,
} from "./update-manifest";

type CustomProviderArguments = ConstructorParameters<
  NonNullable<CustomPublishOptions["updateProvider"]>
>;

type MyoxusProviderOptions = CustomPublishOptions & {
  channel: DesktopReleaseChannel;
  feedUrl: string;
  target: DesktopUpdateTarget;
};

export class MyoxusUpdateProvider extends Provider<MyoxusUpdateInfo> {
  static configFeed({
    channel,
    feedUrl = defaultReleaseFeedForChannel(channel),
    target,
  }: {
    channel: DesktopReleaseChannel;
    feedUrl?: string;
    target: DesktopUpdateTarget;
  }): CustomPublishOptions {
    return {
      provider: "custom",
      channel,
      feedUrl,
      target,
      updateProvider: MyoxusUpdateProvider,
    };
  }

  private readonly repository: ReturnType<typeof parseFeedRepository>;
  private readonly allowedAssets = new Set<string>();
  private readonly options: MyoxusProviderOptions;

  constructor(
    options: CustomPublishOptions,
    updater: AppUpdater,
    runtimeOptions: CustomProviderArguments[2],
  ) {
    super(runtimeOptions);
    this.options = options as MyoxusProviderOptions;
    this.repository = parseFeedRepository(this.feedUrl);
    if (this.repository.github) {
      // The publisher provides full packages, not blockmaps. Constrain every
      // hop in electron-updater's dedicated session, including binary downloads.
      updater.disableDifferentialDownload = true;
      // 1339606307 is the public superions/myoxus repository ID. Refuse
      // storage redirects for other repositories even on GitHub's CDN.
      updater.netSession.webRequest.onBeforeRequest(({ url }, callback) => {
        callback({
          cancel:
            !this.allowedAssets.has(url) &&
            !/^https:\/\/release-assets\.githubusercontent\.com\/github-production-release-asset\/1339606307\/[a-f0-9-]+\?/.test(
              url,
            ),
        });
      });
    }
  }

  override setRequestHeaders(headers: OutgoingHttpHeaders | null) {
    // The staging UUID belongs to the original update service.
    super.setRequestHeaders(this.repository.github ? null : headers);
  }

  get feedUrl(): URL {
    return new URL(this.options.feedUrl);
  }

  async getLatestVersion(): Promise<MyoxusUpdateInfo> {
    const releases: ReturnType<typeof parseReleasePayload> = [];
    // Exhaust the same repository before selecting by semver, not API order.
    for (let page = 1; ; page++) {
      if (page > 100) throw new Error("Desktop release feed exceeds 100 pages");
      const url = this.feedUrl;
      url.searchParams.set("page", String(page));
      url.searchParams.set(this.repository.pageSize, "50");
      if (this.repository.github) this.allowedAssets.add(url.href);
      const payload = await this.httpRequest(url, {
        accept: "application/json",
        "cache-control": "no-cache",
      });
      if (!payload) throw new Error("Desktop release feed returned no data");
      const entries = parseReleasePayload(payload);
      releases.push(...entries);
      if (entries.length < 50) break;
    }

    const release = selectDesktopRelease(
      releases,
      this.options.channel,
      this.feedUrl,
      this.options.target,
    );
    const manifestAsset = findUpdateManifestAsset(release);
    const manifestUrl = new URL(manifestAsset.browser_download_url);
    if (this.repository.github) this.allowedAssets.add(manifestUrl.href);
    const manifestPayload = await this.httpRequest(manifestUrl, {
      accept: "application/yaml, text/yaml, text/plain",
      "cache-control": "no-cache",
    });
    if (!manifestPayload) {
      throw new Error(`Update manifest ${manifestUrl} returned no data`);
    }

    if (this.repository.github) {
      const digest = `sha256:${createHash("sha256").update(manifestPayload).digest("hex")}`;
      if (
        Buffer.byteLength(manifestPayload) !== manifestAsset.size ||
        (manifestAsset.digest != null && digest !== manifestAsset.digest)
      )
        throw new Error("GitHub update manifest size or digest differs");
    }
    const result = parseUpdateManifest(
      manifestPayload,
      release,
      this.options.channel,
      this.options.target,
      this.feedUrl,
    );
    if (this.repository.github)
      for (const file of result.files) this.allowedAssets.add(file.url);
    return result;
  }

  resolveFiles(updateInfo: MyoxusUpdateInfo): ResolvedUpdateFileInfo[] {
    return updateInfo.files.map((file) => ({
      url: new URL(file.url),
      info: file,
    }));
  }
}
