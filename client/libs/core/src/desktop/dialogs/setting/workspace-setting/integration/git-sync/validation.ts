// SPDX-License-Identifier: AGPL-3.0-or-later

/**
 * Validates that a Git Sync repository URL is either SCP-style SSH
 * (`git@host:path`) or an `http:`, `https:`, or `ssh:` URL with a non-root path.
 */
export function isValidGitSyncRepoUrl(url: string): boolean {
  const trimmed = url.trim();
  if (/^git@[^:/\s]+:[^\s]+$/.test(trimmed)) return true;
  try {
    const parsed = new URL(trimmed);
    return (
      ["http:", "https:", "ssh:"].includes(parsed.protocol) &&
      parsed.hostname.length > 0 &&
      parsed.pathname !== "/"
    );
  } catch {
    return false;
  }
}

/**
 * Validates an optional Git branch name against safe ref characters and
 * rejects leading dashes that could be parsed as CLI flags.
 */
export function isValidGitSyncBranch(branch: string): boolean {
  if (!branch) return true;
  return /^[a-zA-Z0-9_\-/.]+$/.test(branch) && !branch.startsWith("-");
}
