// SPDX-License-Identifier: AGPL-3.0-or-later
import { execFileSync } from "node:child_process";
import { createHash } from "node:crypto";
import { constants, createReadStream } from "node:fs";
import {
  copyFile,
  lstat,
  mkdir,
  mkdtemp,
  readFile,
  readdir,
  rename,
  rm,
} from "node:fs/promises";
import { createRequire } from "node:module";
import { homedir } from "node:os";
import path from "node:path";

async function verified(file, expected) {
  try {
    if (!(await lstat(file)).isFile()) return false;
    const hash = createHash("sha256");
    for await (const data of createReadStream(file)) hash.update(data);
    return hash.digest("hex") === expected;
  } catch (error) {
    if (error.code === "ENOENT") return false;
    throw error;
  }
}

// Never start a timed-out transfer again at byte zero. curl must receive a
// successful Range response for each continuation. Bound the total number of
// segments and require measurable progress as well as a final pinned digest.
export async function fetchArchive(url, file, download = execFileSync) {
  let offset = 0;
  for (let segment = 0; ; segment++) {
    try {
      download(
        "curl",
        [
          "--disable",
          "--http1.1",
          "--fail",
          "--silent",
          "--show-error",
          "--location",
          "--max-redirs",
          "3",
          "--connect-timeout",
          "20",
          "--max-time",
          "300",
          "--proto",
          "=https",
          "--proto-redir",
          "=https",
          "--continue-at",
          String(offset),
          "--output",
          file,
          url,
        ],
        { stdio: "inherit" },
      );
      return;
    } catch (error) {
      if (![18, 28, 56].includes(error.status) || segment >= 3) throw error;
      const size = (await lstat(file)).size;
      if (size <= offset) throw error;
      console.log("Continuing interrupted Electron archive from byte", size);
      offset = size;
    }
  }
}

export async function prepareMacRuntime(sourceRoot, directory, architectures) {
  const require = createRequire(
    path.join(sourceRoot, "client/apps/electron/package.json"),
  );
  const version = require("./package.json").devDependencies.electron;
  if (
    !/^\d+\.\d+\.\d+$/.test(version) ||
    require("electron/package.json").version !== version
  )
    throw new Error("Unpinned Electron runtime");
  const pinned = require("electron/checksums.json");
  const cache = path.join(homedir(), "Library/Caches/electron");
  await mkdir(cache, { recursive: true });
  await mkdir(directory, { recursive: true });
  const release =
    "https://github.com/electron/electron/releases/download/v" + version;
  for (const arch of architectures) {
    if (!["arm64", "x64"].includes(arch))
      throw new Error("Unexpected Mac architecture");
    const archive = `electron-v${version}-darwin-${arch}.zip`;
    const digest = pinned[archive];
    if (!/^[a-f0-9]{64}$/.test(digest))
      throw new Error("Missing locked Electron checksum");
    const output = path.join(directory, archive);
    // Also reuse the existing @electron/get cache populated by yarn install.
    const bucket = path.join(cache, "myoxus-" + digest);
    await mkdir(bucket, { recursive: true });
    const entries = await readdir(cache, { withFileTypes: true });
    const candidates = [
      bucket,
      ...entries
        .filter((e) => e.isDirectory() && /^[a-f0-9]{64}$/.test(e.name))
        .map((e) => path.join(cache, e.name)),
    ];
    let hit = false;
    for (const entry of candidates) {
      const cached = path.join(entry, archive);
      if (!(await verified(cached, digest))) continue;
      await copyFile(cached, output, constants.COPYFILE_EXCL);
      hit = true;
      break;
    }
    if (!hit) {
      const staging = await mkdtemp(path.join(bucket, ".download-"));
      try {
        const file = path.join(staging, archive);
        const sums = path.join(staging, "SHASUMS256.txt");
        await fetchArchive(release + "/SHASUMS256.txt", sums);
        const rows = (await readFile(sums, "utf8"))
          .split("\n")
          .map((line) => line.trim().split(/\s+\*?/))
          .filter((row) => row[1] === archive);
        if (rows.length !== 1 || rows[0][0] !== digest)
          throw new Error(
            "Upstream Electron checksum differs from installed pin",
          );
        await fetchArchive(release + "/" + archive, file);
        if (!(await verified(file, digest)))
          throw new Error("Electron download digest mismatch: " + archive);
        await rename(file, path.join(bucket, archive));
        await copyFile(
          path.join(bucket, archive),
          output,
          constants.COPYFILE_EXCL,
        );
      } finally {
        await rm(staging, { recursive: true, force: true });
      }
    }
    if (!(await verified(output, digest)))
      throw new Error("Electron runtime digest mismatch: " + archive);
    console.log(
      "Verified " + archive + (hit ? " from cache" : " from upstream"),
    );
  }
  return directory;
}
if (import.meta.main)
  await prepareMacRuntime(
    process.cwd(),
    process.argv[2],
    process.argv.slice(3),
  );
