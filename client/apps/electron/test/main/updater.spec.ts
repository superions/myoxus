// SPDX-License-Identifier: AGPL-3.0-or-later

import { Buffer } from "node:buffer";

import type { AppUpdater } from "electron-updater";
import { describe, expect, it, vi } from "vitest";
import { stringify } from "yaml";

import { resolveDesktopUpdater } from "../../src/main/updater/desktop-updater-port";
import {
  defaultReleaseFeedForChannel,
  findUpdateManifestAsset,
  FORGEJO_RELEASE_FEED,
  GITHUB_RELEASE_FEED,
  parseFeedRepository,
  parseUpdateManifest,
  selectDesktopRelease,
  UpdateContractError,
} from "../../src/main/updater/update-manifest";

const sha512 = Buffer.alloc(64, 23).toString("base64");

function assetUrl(tag: string, name: string): string {
  return `https://git.blume29.de/myoxus/packages/releases/download/${tag}/${encodeURIComponent(name)}`;
}

function release(
  version: string,
  options: {
    draft?: boolean;
    prerelease?: boolean;
    files?: Array<{ name: string; size?: number }>;
    tag?: string;
  } = {},
) {
  const tag = options.tag ?? `desktop-v${version}`;
  const files = options.files ?? [
    { name: `myoxus-${version}-stable-windows-x64.exe` },
    { name: "latest.yml" },
  ];
  return {
    tag_name: tag,
    name: `Myoxus Desktop ${version}`,
    body: `Release ${version}`,
    draft: options.draft ?? false,
    prerelease: options.prerelease ?? version.includes("-"),
    published_at: "2026-07-22T00:00:00.000Z",
    assets: files.map(({ name, size = 1024 }) => ({
      name,
      size,
      browser_download_url: assetUrl(tag, name),
    })),
  };
}

function manifest(
  version: string,
  files: Array<{ name: string; size?: number; digest?: string }>,
): string {
  return stringify({
    version,
    files: files.map(({ name, size = 1024, digest = sha512 }) => ({
      url: name,
      sha512: digest,
      size,
    })),
    releaseDate: "2026-07-22T00:00:00.000Z",
  });
}

function expectContractError(
  action: () => unknown,
  code: UpdateContractError["code"],
): void {
  try {
    action();
    throw new Error("Expected update contract validation to fail");
  } catch (error) {
    expect(error).toBeInstanceOf(UpdateContractError);
    expect((error as UpdateContractError).code).toBe(code);
  }
}

describe("Forgejo desktop release selection", () => {
  it("selects the highest matching version independently of API order", () => {
    const candidates = [
      release("0.42.0"),
      release("0.43.0-beta.1", { prerelease: true }),
      release("0.41.9"),
      release("0.44.0", { draft: true }),
      release("0.45.0-alpha.1", { prerelease: true }),
    ];

    for (const ordered of [
      candidates,
      [...candidates].reverse(),
      [
        candidates[2],
        candidates[0],
        candidates[4],
        candidates[1],
        candidates[3],
      ],
    ]) {
      expect(
        selectDesktopRelease(
          JSON.stringify(ordered),
          "stable",
          new URL(FORGEJO_RELEASE_FEED),
        ).tag_name,
      ).toBe("desktop-v0.42.0");
      expect(
        selectDesktopRelease(JSON.stringify(ordered), "beta").tag_name,
      ).toBe("desktop-v0.43.0-beta.1");
    }
  });

  it("selects Linux-client releases only for Linux and prefers them at equal version", () => {
    const desktop = release("0.42.0");
    const linux = release("0.42.0", {
      files: [
        { name: "myoxus-0.42.0-stable-linux-x64.deb" },
        { name: "latest.yml" },
      ],
      tag: "linux-client-v0.42.0",
    });
    const target = {
      platform: "linux",
      arch: "x64",
      backend: "deb",
    } as const;

    expect(
      selectDesktopRelease(
        JSON.stringify([desktop, linux]),
        "stable",
        new URL(FORGEJO_RELEASE_FEED),
        target,
      ).tag_name,
    ).toBe("linux-client-v0.42.0");
    expect(
      selectDesktopRelease(
        JSON.stringify([linux, desktop]),
        "stable",
        new URL(FORGEJO_RELEASE_FEED),
      ).tag_name,
    ).toBe("desktop-v0.42.0");
  });

  it("selects Windows-client releases only for Windows and prefers them at equal version", () => {
    const desktop = release("0.42.0");
    const windows = release("0.42.0", {
      files: [
        { name: "myoxus-0.42.0-stable-windows-x64.exe" },
        { name: "latest.yml" },
      ],
      tag: "windows-client-v0.42.0",
    });
    const target = {
      platform: "win32",
      arch: "x64",
      backend: "nsis",
    } as const;

    expect(
      selectDesktopRelease(
        JSON.stringify([desktop, windows]),
        "stable",
        new URL(FORGEJO_RELEASE_FEED),
        target,
      ).tag_name,
    ).toBe("windows-client-v0.42.0");
    expect(
      selectDesktopRelease(
        JSON.stringify([windows, desktop]),
        "stable",
        new URL(FORGEJO_RELEASE_FEED),
      ).tag_name,
    ).toBe("desktop-v0.42.0");
  });

  it("selects macOS-client releases for both Mac architectures without affecting other platforms", () => {
    const desktop = release("0.42.0");
    const macos = release("0.42.0", {
      files: [
        { name: "myoxus-0.42.0-stable-macos-x64.zip" },
        { name: "myoxus-0.42.0-stable-macos-arm64.zip" },
        { name: "latest.yml" },
      ],
      tag: "macos-client-v0.42.0",
    });
    for (const arch of ["x64", "arm64"] as const) {
      for (const rows of [
        [desktop, macos],
        [macos, desktop],
      ]) {
        expect(
          selectDesktopRelease(
            JSON.stringify(rows),
            "stable",
            new URL(FORGEJO_RELEASE_FEED),
            { platform: "darwin", arch, backend: "macos" },
          ).tag_name,
        ).toBe("macos-client-v0.42.0");
      }
    }
    for (const target of [
      { platform: "linux", arch: "x64", backend: "deb" },
      { platform: "win32", arch: "x64", backend: "nsis" },
    ] as const) {
      expect(
        selectDesktopRelease(
          JSON.stringify([macos, desktop]),
          "stable",
          new URL(FORGEJO_RELEASE_FEED),
          target,
        ).tag_name,
      ).toBe("desktop-v0.42.0");
    }
  });

  it("rejects ambiguous versions and malformed Forgejo payloads", () => {
    expectContractError(
      () =>
        selectDesktopRelease(
          JSON.stringify([release("0.42.0"), release("0.42.0")]),
          "stable",
          new URL(FORGEJO_RELEASE_FEED),
        ),
      "ERR_UPDATE_RELEASE_AMBIGUOUS",
    );
    expectContractError(
      () =>
        selectDesktopRelease(
          JSON.stringify({ releases: [] }),
          "stable",
          new URL(FORGEJO_RELEASE_FEED),
        ),
      "ERR_UPDATE_FEED_CONTRACT",
    );
  });

  it("pins the real repository path and Forgejo asset field", () => {
    const candidate = release("0.42.0");
    expect(findUpdateManifestAsset(candidate).browser_download_url).toBe(
      "https://git.blume29.de/myoxus/packages/releases/download/desktop-v0.42.0/latest.yml",
    );
    expectContractError(
      () =>
        selectDesktopRelease(
          JSON.stringify([candidate]),
          "stable",
          new URL(
            "https://git.blume29.de/api/v1/repos/Roekvar-Lab/affine-fork/releases",
          ),
        ),
      "ERR_UPDATE_FEED_CONTRACT",
    );
    expectContractError(
      () =>
        selectDesktopRelease(
          JSON.stringify([candidate]),
          "stable",
          new URL(`${FORGEJO_RELEASE_FEED}&channel=stable`),
        ),
      "ERR_UPDATE_FEED_CONTRACT",
    );
  });
});

describe("latest.yml contract", () => {
  const version = "0.42.0";
  const files = [
    { name: `myoxus-${version}-stable-windows-x64.exe` },
    { name: `myoxus-${version}-stable-windows-arm64.exe` },
    { name: `myoxus-${version}-stable-macos-x64.zip` },
    { name: `myoxus-${version}-stable-macos-x64.dmg` },
    { name: `myoxus-${version}-stable-macos-arm64.zip` },
    { name: `myoxus-${version}-stable-macos-arm64.dmg` },
    { name: `myoxus-${version}-stable-linux-x64.deb` },
    { name: `myoxus-${version}-stable-linux-x64.rpm` },
  ];
  const candidate = release(version, {
    files: [...files, { name: "latest.yml" }],
  });
  const payload = manifest(version, files);

  it.each([
    [{ platform: "win32", arch: "x64", backend: "nsis" }, ".exe"],
    [{ platform: "darwin", arch: "arm64", backend: "macos" }, ".zip"],
    [{ platform: "linux", arch: "x64", backend: "deb" }, ".deb"],
    [{ platform: "linux", arch: "x64", backend: "rpm" }, ".rpm"],
  ] as const)("resolves exactly one %o update asset", (target, extension) => {
    const parsed = parseUpdateManifest(
      payload,
      candidate,
      "stable",
      target,
      new URL(FORGEJO_RELEASE_FEED),
    );
    expect(parsed.version).toBe(version);
    expect(parsed.files).toHaveLength(1);
    expect(parsed.files[0].url).toMatch(
      new RegExp(`${extension.replace(".", "\\.")}$`),
    );
    expect(parsed.files[0].sha512).toBe(sha512);
  });

  it("accepts the Linux-client tag for a matching Linux target", () => {
    const linuxCandidate = release(version, {
      files: [
        { name: `myoxus-${version}-stable-linux-x64.deb` },
        { name: `myoxus-${version}-stable-linux-x64.rpm` },
        { name: "latest.yml" },
      ],
      tag: `linux-client-v${version}`,
    });
    const linuxPayload = manifest(version, [
      { name: `myoxus-${version}-stable-linux-x64.deb` },
      { name: `myoxus-${version}-stable-linux-x64.rpm` },
    ]);

    expect(
      parseUpdateManifest(
        linuxPayload,
        linuxCandidate,
        "stable",
        {
          platform: "linux",
          arch: "x64",
          backend: "deb",
        },
        new URL(FORGEJO_RELEASE_FEED),
      ).tag,
    ).toBe(`linux-client-v${version}`);
  });

  it("accepts the Windows-client tag for a matching Windows target", () => {
    const windowsCandidate = release(version, {
      files: [
        { name: `myoxus-${version}-stable-windows-x64.exe` },
        { name: "latest.yml" },
      ],
      tag: `windows-client-v${version}`,
    });

    expect(
      parseUpdateManifest(
        manifest(version, [
          { name: `myoxus-${version}-stable-windows-x64.exe` },
        ]),
        windowsCandidate,
        "stable",
        { platform: "win32", arch: "x64", backend: "nsis" },
        new URL(FORGEJO_RELEASE_FEED),
      ).tag,
    ).toBe(`windows-client-v${version}`);
  });

  it("rejects tag divergence, bad integrity, missing assets and duplicate files", () => {
    const forgejoFeed = new URL(FORGEJO_RELEASE_FEED);
    expectContractError(
      () =>
        parseUpdateManifest(
          manifest("0.42.1", files),
          candidate,
          "stable",
          {
            platform: "win32",
            arch: "x64",
            backend: "nsis",
          },
          forgejoFeed,
        ),
      "ERR_UPDATE_MANIFEST_CONTRACT",
    );
    expectContractError(
      () =>
        parseUpdateManifest(
          manifest(version, [{ ...files[0], digest: "not-a-digest" }]),
          candidate,
          "stable",
          { platform: "win32", arch: "x64", backend: "nsis" },
          forgejoFeed,
        ),
      "ERR_UPDATE_MANIFEST_CONTRACT",
    );
    expectContractError(
      () =>
        parseUpdateManifest(
          manifest(version, [
            { name: `myoxus-${version}-stable-windows-x64.exe` },
            { name: `myoxus-${version}-stable-windows-x64.exe` },
          ]),
          candidate,
          "stable",
          { platform: "win32", arch: "x64", backend: "nsis" },
          forgejoFeed,
        ),
      "ERR_UPDATE_MANIFEST_CONTRACT",
    );
    expectContractError(
      () =>
        parseUpdateManifest(
          manifest(version, [
            { name: `myoxus-${version}-stable-linux-arm64.deb` },
          ]),
          candidate,
          "stable",
          { platform: "linux", arch: "arm64", backend: "deb" },
          forgejoFeed,
        ),
      "ERR_UPDATE_ASSET_CONTRACT",
    );
  });

  it("rejects every Squirrel release marker before selecting an installer", () => {
    for (const name of [
      "RELEASES",
      "Update.exe",
      "myoxus-0.42.0-full.nupkg",
      "squirrel.exe",
    ]) {
      const poisoned = release(version, {
        files: [...files, { name: "latest.yml" }, { name }],
      });
      expectContractError(
        () =>
          selectDesktopRelease(
            JSON.stringify([poisoned]),
            "stable",
            new URL(FORGEJO_RELEASE_FEED),
          ),
        "ERR_UPDATE_ASSET_CONTRACT",
      );
    }
  });
});

describe("public updater backend selection", () => {
  const updater = {} as AppUpdater;
  const factories = {
    deb: vi.fn(() => updater),
    nsis: vi.fn(() => updater),
    rpm: vi.fn(() => updater),
  };

  it.each([
    ["win32", "nsis", {}, false, "nsis"],
    ["linux", "deb", {}, false, "deb"],
    ["linux", "rpm", {}, false, "rpm"],
  ] as const)(
    "selects the public %s backend without private updater classes",
    (platform, packageMarker, environment, flatpakInfoExists, backend) => {
      const result = resolveDesktopUpdater(
        {
          platform,
          arch: "x64",
          packageMarker,
          environment,
          flatpakInfoExists,
        },
        factories,
      );
      expect(result.state).toBe("enabled");
      if (result.state === "enabled") {
        expect(result.target.backend).toBe(backend);
      }
    },
  );

  it.each([
    ["darwin", null, {}, false, "external-macos-install"],
    ["win32", null, {}, false, "portable"],
    ["linux", null, {}, false, "missing-package-marker"],
    [
      "linux",
      "flatpak",
      { FLATPAK_ID: "org.myoxus.Myoxus" },
      false,
      "externally-managed",
    ],
    ["linux", "deb", {}, true, "externally-managed"],
    ["linux", "appimage", {}, false, "unsupported-package-marker"],
  ] as const)(
    "fails closed for %s/%s as %s",
    (platform, packageMarker, environment, flatpakInfoExists, reason) => {
      const result = resolveDesktopUpdater(
        {
          platform,
          arch: "x64",
          packageMarker,
          environment,
          flatpakInfoExists,
        },
        factories,
      );
      expect(result).toEqual({ state: "disabled", reason });
    },
  );
});

describe("complete paginated release inventory", () => {
  it("defaults stable to GitHub and selects the highest release on a later page before requesting its manifest", async () => {
    const { MyoxusUpdateProvider } =
      await import("../../src/main/updater/myoxus-update-provider");
    const onBeforeRequest = vi.fn();
    const updater = { netSession: { webRequest: { onBeforeRequest } } };
    const latestManifest = manifest("0.99.0", [
      { name: "myoxus-0.99.0-stable-windows-x64.exe" },
    ]);
    const githubRelease = (
      version: string,
      manifestSize = Buffer.byteLength(latestManifest),
    ) => {
      const item = release(version, {
        files: [
          { name: `myoxus-${version}-stable-windows-x64.exe` },
          { name: "latest.yml", size: manifestSize },
        ],
      });
      for (const asset of item.assets) {
        asset.browser_download_url = `https://github.com/superions/myoxus/releases/download/${item.tag_name}/${asset.name}`;
      }
      return item;
    };
    const provider = new MyoxusUpdateProvider(
      MyoxusUpdateProvider.configFeed({
        channel: "stable",
        target: { platform: "win32", arch: "x64", backend: "nsis" },
      }),
      updater as unknown as AppUpdater,
      { executor: {} } as never,
    );
    expect(provider.feedUrl.href).toBe(GITHUB_RELEASE_FEED);
    const request = vi
      .spyOn(provider as any, "httpRequest")
      .mockImplementation(async (url: any) => {
        if (url.pathname.endsWith("latest.yml")) return latestManifest;
        if (url.searchParams.get("page") === "1")
          return JSON.stringify(
            Array.from({ length: 50 }, () => githubRelease("0.42.0")),
          );
        return JSON.stringify([githubRelease("0.99.0")]);
      });
    await expect(provider.getLatestVersion()).resolves.toMatchObject({
      version: "0.99.0",
    });
    expect(request).toHaveBeenCalledTimes(3);
  });

  it("keeps beta on Forgejo and fails a broken later page rather than accepting the first page", async () => {
    const { MyoxusUpdateProvider } =
      await import("../../src/main/updater/myoxus-update-provider");
    const provider = new MyoxusUpdateProvider(
      MyoxusUpdateProvider.configFeed({
        channel: "beta",
        target: { platform: "win32", arch: "x64", backend: "nsis" },
      }),
      {} as never,
      { executor: {} } as never,
    );
    expect(provider.feedUrl.href).toBe(FORGEJO_RELEASE_FEED);
    const request = vi
      .spyOn(provider as any, "httpRequest")
      .mockResolvedValueOnce(
        JSON.stringify(
          Array.from({ length: 50 }, () =>
            release("0.42.0-beta.1", { prerelease: true }),
          ),
        ),
      )
      .mockResolvedValueOnce("invalid");
    await expect(provider.getLatestVersion()).rejects.toThrow();
    expect(request).toHaveBeenCalledTimes(2);
  });
});

describe("public GitHub desktop copies", () => {
  const target = { platform: "win32", arch: "x64", backend: "nsis" } as const;
  const version = "0.99.0";
  const tag = `windows-client-v${version}`;
  const name = `myoxus-${version}-stable-windows-x64.exe`;
  const copied = manifest(version, [{ name: assetUrl(tag, name) }]);
  const feed = new URL(GITHUB_RELEASE_FEED);
  const github = release(version, {
    tag,
    files: [{ name }, { name: "latest.yml", size: Buffer.byteLength(copied) }],
  });
  for (const asset of github.assets) {
    asset.browser_download_url = `https://github.com/superions/myoxus/releases/download/${tag}/${asset.name}`;
  }

  it("uses only the selected public release after anonymous pagination and verifies the unchanged manifest", async () => {
    const { MyoxusUpdateProvider } =
      await import("../../src/main/updater/myoxus-update-provider");
    const onBeforeRequest = vi.fn();
    const updater = { netSession: { webRequest: { onBeforeRequest } } };
    const request = vi
      .fn()
      .mockResolvedValueOnce(
        JSON.stringify(
          Array.from({ length: 50 }, () => release("4.1.0", { tag: "v4.1.0" })),
        ),
      )
      .mockResolvedValueOnce(
        JSON.stringify([
          release("1.0.0", { draft: true }),
          release("2.0.0-beta.1"),
          release("3.0.0", { tag: "linux-client-v3.0.0" }),
          github,
        ]),
      )
      .mockResolvedValueOnce(copied);
    const provider = new MyoxusUpdateProvider(
      MyoxusUpdateProvider.configFeed({
        channel: "stable",
        target,
        feedUrl: feed.href,
      }),
      updater as unknown as AppUpdater,
      { executor: { request } } as never,
    );
    provider.setRequestHeaders({
      "x-user-staging-id": "private",
      authorization: "private",
    });
    const result = await provider.getLatestVersion();
    expect(request.mock.calls.map(([options]) => options.path)).toEqual([
      "/repos/superions/myoxus/releases?page=1&per_page=50",
      "/repos/superions/myoxus/releases?page=2&per_page=50",
      new URL(github.assets[1].browser_download_url).pathname,
    ]);
    expect(JSON.stringify(request.mock.calls)).not.toContain("private");
    const file = provider.resolveFiles(result)[0];
    expect(file.url.href).toBe(github.assets[0].browser_download_url);
    expect(file.info).toMatchObject({ sha512, size: 1024 });
    const guard = onBeforeRequest.mock.calls[0][0];
    for (const [url, cancel] of [
      [file.url.href, false],
      [
        "https://release-assets.githubusercontent.com/github-production-release-asset/1339606307/abc?sig=test",
        false,
      ],
      [
        "https://release-assets.githubusercontent.com/github-production-release-asset/77/abc?sig=test",
        true,
      ],
      [assetUrl(tag, name), true],
      [file.url.href + "?other", true],
    ]) {
      const decision = vi.fn();
      guard({ url }, decision);
      expect(decision).toHaveBeenCalledWith({ cancel });
    }
    request
      .mockResolvedValueOnce(JSON.stringify([github]))
      .mockResolvedValueOnce(copied + " ");
    await expect(provider.getLatestVersion()).rejects.toThrow(/size or digest/);
  });

  it("accepts plain names and rejects mismatched source, destination and size", () => {
    const parse = (payload: string, candidate = github) =>
      parseUpdateManifest(payload, candidate, "stable", target, feed);
    expect(parse(manifest(version, [{ name }])).files).toEqual(
      parse(copied).files,
    );
    for (const url of [
      assetUrl("desktop-v" + version, name),
      assetUrl(tag, name).replace("/myoxus/packages/", "/other/packages/"),
      assetUrl(tag, name) + "?download=1",
      assetUrl(tag, name).replace("https:", "http:"),
      assetUrl(tag, name).replace(name, "../" + name),
      github.assets[0].browser_download_url,
    ])
      expect(() => parse(manifest(version, [{ name: url }]))).toThrow(
        UpdateContractError,
      );
    expect(() => parse(manifest(version, [{ name, size: 1025 }]))).toThrow(
      UpdateContractError,
    );
    const foreign = structuredClone(github);
    foreign.assets[0].browser_download_url =
      foreign.assets[0].browser_download_url.replace("superions", "other");
    expect(() => parse(copied, foreign)).toThrow(UpdateContractError);
  });

  it("routes only stable to GitHub by default and accepts HTTPS loopback GitHub E2E feeds", () => {
    expect(defaultReleaseFeedForChannel("stable")).toBe(GITHUB_RELEASE_FEED);
    expect(defaultReleaseFeedForChannel("beta")).toBe(FORGEJO_RELEASE_FEED);
    expect(defaultReleaseFeedForChannel("internal")).toBe(FORGEJO_RELEASE_FEED);

    const loopbackFeed = new URL(
      "https://127.0.0.1:44000/repos/superions/myoxus/releases?page=1&per_page=50",
    );
    expect(parseFeedRepository(loopbackFeed)).toEqual({
      github: true,
      pageSize: "per_page",
      downloadRoot:
        "https://127.0.0.1:44000/superions/myoxus/releases/download",
    });
    const loopbackRelease = structuredClone(github);
    for (const asset of loopbackRelease.assets) {
      asset.browser_download_url = `https://127.0.0.1:44000/superions/myoxus/releases/download/${tag}/${asset.name}`;
    }
    expect(
      parseUpdateManifest(
        manifest(version, [{ name }]),
        loopbackRelease,
        "stable",
        target,
        loopbackFeed,
      ).files[0].url,
    ).toBe(loopbackRelease.assets[0].browser_download_url);
  });
});
