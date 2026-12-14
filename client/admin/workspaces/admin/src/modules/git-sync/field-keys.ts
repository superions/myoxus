// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

/**
 * Field-key partitions for the shared `git_sync` server configuration module.
 *
 * Kept outside tab components so page-level dirty badges and unit tests that
 * mock tab components share the exact same disjoint field ownership.
 */

export const POLICY_FIELD_KEYS: readonly string[] = [
  "enabled",
  "allowed_directions",
  "allowed_auth_methods",
  "auto_sync_allowed",
  "webhook_allowed",
  "allowed_hosts",
  "default_branch",
  "ssh_host_key_policy",
  "https_certificate_policy",
  "default_office_sync_mode",
  "default_standalone_file_mode",
  "allow_workspace_file_handling_override",
  "mime_validation_mode",
  "mime_allowlist_admin",
  "mime_blocklist_admin",
];

export const STORAGE_FIELD_KEYS: readonly string[] = [
  "repo_base_dir",
  "max_mirror_storage_mb",
  "min_free_disk_mb",
];

export const OPERATIONS_FIELD_KEYS: readonly string[] = [
  "network_timeout_secs",
  "local_timeout_secs",
  "lock_ttl_seconds",
  "retention_days",
  "clone_depth",
  "push_max_retries",
  "commit_author_name",
  "commit_author_email",
  "parallel_conversion_threshold",
  "max_docs_per_sync",
];
