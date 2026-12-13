// SPDX-License-Identifier: AGPL-3.0-or-later
//! Authoritative Git-Sync bootstrap planning, application, and resume output.

use std::collections::BTreeMap;
use std::path::Path;

use anyhow::Context;
use myoxus_application::git_sync::GitRepositoryPort;
use myoxus_application::git_sync::bootstrap::{
  BootstrapAttempt, BootstrapAttemptPhase, BootstrapFile, BootstrapPlan, BootstrapReport, BootstrapResumeAction,
  classify_bootstrap_resume, plan_bootstrap,
};
use myoxus_application::git_sync::remote_commit::{CommitTrailers, commit_and_push};
use myoxus_infrastructure::git_sync::{Git2Adapter, SqlxGitSyncStore};
use serde::Serialize;
use uuid::Uuid;

use crate::output::print_json;
use crate::services::Services;

use super::args::BootstrapArgs;
use super::{acquire_cli_repository_ownership, load_stored_auth, parse_uuid};

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct BootstrapOutput {
  attempt: Option<BootstrapAttempt>,
  report: BootstrapReport,
  next_action: String,
  backup_command: String,
}

pub(super) async fn bootstrap(args: BootstrapArgs, services: &Services, json: bool) -> anyhow::Result<()> {
  let profile_id = parse_uuid(&args.profile_id, "profile")?;
  let resume_id = args
    .resume
    .as_deref()
    .map(|value| parse_uuid(value, "resume attempt"))
    .transpose()?;
  if args.apply && resume_id.is_none() && args.expected_remote_oid.is_none() {
    anyhow::bail!("--apply requires --expected-remote-oid from the reviewed dry-run");
  }

  let store = SqlxGitSyncStore::new(services.pool.clone());
  if let Some(attempt_id) = resume_id
    && !args.apply
  {
    let attempt = store.get_bootstrap_attempt(attempt_id).await?;
    if attempt.profile_id != profile_id {
      anyhow::bail!("bootstrap attempt does not belong to the requested profile");
    }
    let next_action = match attempt.phase {
      BootstrapAttemptPhase::Prepared => {
        "Re-run with --resume and --apply; remote truth will be authenticated before any action."
      }
      BootstrapAttemptPhase::RemoteApplied => {
        "Re-run with --resume and --apply to complete the guarded SQL finalization."
      }
      BootstrapAttemptPhase::Completed => "No action required; the attempt is complete.",
      BootstrapAttemptPhase::Failed => "Create a new dry-run after resolving the reported pre-push failure.",
    };
    return print_bootstrap_output(
      BootstrapOutput {
        report: attempt.report.clone(),
        attempt: Some(attempt),
        next_action: next_action.into(),
        backup_command: postgres_backup_instruction(),
      },
      json,
    );
  }

  let initial_profile = store.get_profile(profile_id).await.context("load Git-Sync profile")?;
  let ownership = acquire_cli_repository_ownership(services, &store, &initial_profile).await?;
  let profile = store
    .get_profile(profile_id)
    .await
    .context("re-read profile after ownership")?;
  store
    .assert_profile_scope_unambiguous(&profile)
    .await
    .context("bootstrap scope preflight")?;
  if profile.enabled {
    anyhow::bail!("Git-Sync profile must be disabled before bootstrap");
  }
  let runtime = services.git_sync_runtime().await?;
  // Bootstrap is a trusted local recovery operation for an existing disabled
  // profile. Reapplying create/enable policy here would make recovery depend on
  // later policy changes. The transport adapter still enforces the effective
  // TLS, SSH host-key and certificate-host policies below.
  let auth = load_stored_auth(&store, &runtime.crypto_private_key, &profile).await?;
  let repository = Git2Adapter::with_config(
    runtime.network_timeout_secs,
    runtime.local_timeout_secs,
    runtime.clone_depth,
  )
  .with_ssh_host_key_policy(
    services.pool.clone(),
    runtime.ssh_host_key_policy,
    "cli_git_sync_bootstrap",
    None,
  )
  .with_https_certificate_policy(
    runtime.https_certificate_policy,
    runtime.lifecycle_policy.allowed_hosts.clone(),
  );
  repository
    .retain_operation_guard(ownership.clone())
    .await
    .context("retain branch ownership through native bootstrap work")?;
  let observed_oid = repository
    .probe_remote(&profile.repo_url, Some(&profile.branch), &auth)
    .await
    .context("authenticate and inspect bootstrap branch")?
    .observed_remote_oid
    .context("remote branch probe returned no OID")?;

  let temp = tempfile::tempdir().context("create bootstrap worktree")?;
  repository
    .clone_repo_full(&profile.repo_url, temp.path(), &profile.branch, &auth)
    .await
    .context("clone complete bootstrap worktree")?;
  let cloned_oid = repository.head_oid().await.context("read cloned bootstrap HEAD")?;
  if cloned_oid != observed_oid {
    anyhow::bail!(
      "remote branch moved while the bootstrap snapshot was cloned: probed {}, cloned {}",
      observed_oid,
      cloned_oid
    );
  }
  let remote_files = read_worktree(temp.path())?;
  let plan = build_bootstrap_plan(services, &store, &profile, &observed_oid, remote_files).await?;

  if !args.apply {
    return print_bootstrap_output(
      BootstrapOutput {
        report: plan.report,
        attempt: None,
        next_action: format!(
          "Back up PostgreSQL, review every path, then run with --apply --expected-remote-oid {}.",
          observed_oid
        ),
        backup_command: postgres_backup_instruction(),
      },
      json,
    );
  }

  let (attempt, remote_already_applied) = if let Some(attempt_id) = resume_id {
    let attempt = store.get_bootstrap_attempt(attempt_id).await?;
    if attempt.profile_id != profile_id {
      anyhow::bail!("bootstrap attempt does not belong to the requested profile");
    }
    if attempt.desired_tree_fingerprint != plan.report.desired_tree_fingerprint {
      anyhow::bail!("authoritative Myoxus state changed since the bootstrap attempt was prepared");
    }
    match classify_bootstrap_resume(&attempt, &observed_oid, plan.report.no_op) {
      BootstrapResumeAction::AlreadyCompleted => {
        return print_bootstrap_output(
          BootstrapOutput {
            report: attempt.report.clone(),
            attempt: Some(attempt),
            next_action: "No action required; the attempt is complete.".into(),
            backup_command: postgres_backup_instruction(),
          },
          json,
        );
      }
      BootstrapResumeAction::FailedTerminal => anyhow::bail!("failed bootstrap attempts cannot be resumed"),
      BootstrapResumeAction::FinalizeSql => (attempt, true),
      BootstrapResumeAction::Push => (attempt, false),
      BootstrapResumeAction::AdoptObservedRemote => {
        let attempt = store.mark_bootstrap_remote_applied(attempt.id, &observed_oid).await?;
        (attempt, true)
      }
      BootstrapResumeAction::Diverged => {
        anyhow::bail!("remote branch moved to an unrelated tree; bootstrap cannot resume safely")
      }
    }
  } else {
    let expected = args.expected_remote_oid.as_deref().expect("validated above");
    if observed_oid != expected {
      anyhow::bail!(
        "remote branch moved: expected {}, authenticated observation is {}",
        expected,
        observed_oid
      );
    }
    let attempt = store
      .create_bootstrap_attempt(Uuid::new_v4(), profile_id, expected, &plan.report)
      .await?;
    (attempt, false)
  };

  let attempt = if remote_already_applied {
    attempt
  } else if plan.report.no_op {
    store.mark_bootstrap_remote_applied(attempt.id, &observed_oid).await?
  } else {
    ownership
      .ensure_owned()
      .await
      .context("bootstrap branch ownership before push")?;
    let pre_push_oid = repository
      .remote_branch_oid(&profile.branch, &auth)
      .await
      .context("re-probe bootstrap branch immediately before push")?;
    if pre_push_oid != attempt.expected_remote_oid {
      store
        .record_bootstrap_error(
          attempt.id,
          "RemoteMoved",
          "remote branch moved after bootstrap admission and before push",
        )
        .await?;
      anyhow::bail!(
        "remote branch moved after bootstrap admission: expected {}, observed {}",
        attempt.expected_remote_oid,
        pre_push_oid
      );
    }
    if let Err(error) = apply_bootstrap_tree(&repository, &plan).await {
      store
        .record_bootstrap_error(
          attempt.id,
          "WorktreeWrite",
          "planned worktree mutation failed before commit",
        )
        .await?;
      return Err(error);
    }
    let receipt = match commit_and_push(
      &repository,
      &profile,
      &auth,
      "Myoxus Git Sync",
      "git-sync@myoxus.invalid",
      0,
      &CommitTrailers {
        workspace_id: profile.workspace_id,
        run_id: attempt.id,
        profile_id: profile.id,
        direction: "Bootstrap".into(),
        docs_pushed: plan.report.documents as u32,
        docs_pulled: 0,
        files_pushed: plan.report.files as u32,
        files_pulled: 0,
      },
    )
    .await
    {
      Ok(Some(receipt)) => receipt,
      Ok(None) => {
        store
          .record_bootstrap_error(
            attempt.id,
            "InternalError",
            "planned bootstrap changes produced no commit",
          )
          .await?;
        anyhow::bail!("bootstrap plan changed files but produced no commit");
      }
      Err(error) => {
        let class = if matches!(
          error,
          myoxus_application::git_sync::remote_commit::RemoteCommitError::OutcomeUnknown { .. }
        ) {
          "RemoteOutcomeUnknown"
        } else {
          "RemoteCommit"
        };
        store
          .record_bootstrap_error(
            attempt.id,
            class,
            "guarded bootstrap commit/push did not return authenticated success",
          )
          .await?;
        return Err(error).context("guarded bootstrap commit/push");
      }
    };
    ownership
      .ensure_owned()
      .await
      .context("bootstrap branch ownership after authenticated push")?;
    store
      .mark_bootstrap_remote_applied(attempt.id, &receipt.observed_remote_oid)
      .await?
  };
  let remote_oid = attempt
    .observed_remote_oid
    .as_deref()
    .context("remote-applied bootstrap attempt has no observed OID")?;
  let final_plan = build_bootstrap_plan(services, &store, &profile, remote_oid, read_worktree(temp.path())?).await?;
  ownership
    .ensure_owned()
    .await
    .context("bootstrap branch ownership before SQL finalization")?;
  if final_plan.report.desired_tree_fingerprint != attempt.desired_tree_fingerprint || !final_plan.report.no_op {
    store
      .record_bootstrap_error(
        attempt.id,
        "AuthoritativeStateMoved",
        "Myoxus state changed across the remote mutation; resume requires a fresh exact projection",
      )
      .await?;
    anyhow::bail!(
      "authoritative Myoxus state changed during bootstrap; profile remains disabled \
       (prepared fingerprint {}, reloaded fingerprint {}, writes {:?}, deletes {:?})",
      attempt.desired_tree_fingerprint,
      final_plan.report.desired_tree_fingerprint,
      final_plan.report.writes,
      final_plan.report.deletes
    );
  }
  let completed = match store.complete_bootstrap(attempt.id, remote_oid, &final_plan).await {
    Ok(completed) => completed,
    Err(error) => {
      store
        .record_bootstrap_error(
          attempt.id,
          "SqlFinalization",
          "remote is applied but the guarded SQL finalization failed",
        )
        .await?;
      return Err(error).context("finalize bootstrap normal state");
    }
  };

  let verified_oid = repository.remote_branch_oid(&profile.branch, &auth).await?;
  if verified_oid != remote_oid {
    anyhow::bail!("remote branch moved during bootstrap closeout; profile remains disabled");
  }
  let verify_temp = tempfile::tempdir().context("create bootstrap verification worktree")?;
  let verifier = Git2Adapter::with_config(
    runtime.network_timeout_secs,
    runtime.local_timeout_secs,
    runtime.clone_depth,
  )
  .with_ssh_host_key_policy(
    services.pool.clone(),
    runtime.ssh_host_key_policy,
    "cli_git_sync_bootstrap_verify",
    None,
  )
  .with_https_certificate_policy(runtime.https_certificate_policy, runtime.lifecycle_policy.allowed_hosts);
  verifier.retain_operation_guard(ownership.clone()).await?;
  verifier
    .clone_repo_full(&profile.repo_url, verify_temp.path(), &profile.branch, &auth)
    .await?;
  let verify = build_bootstrap_plan(
    services,
    &store,
    &profile,
    remote_oid,
    read_worktree(verify_temp.path())?,
  )
  .await?;
  if !verify.report.no_op {
    anyhow::bail!("post-bootstrap verification produced a non-empty plan; profile remains disabled");
  }
  ownership
    .ensure_owned()
    .await
    .context("bootstrap repository ownership lost before receipt readback")?;

  print_bootstrap_output(
    BootstrapOutput {
      report: verify.report,
      attempt: Some(completed),
      next_action: "Bootstrap completed and independently reloaded as an exact no-op. Profile remains disabled.".into(),
      backup_command: postgres_backup_instruction(),
    },
    json,
  )
}

async fn build_bootstrap_plan(
  services: &Services,
  store: &SqlxGitSyncStore,
  profile: &myoxus_domain::git_sync::GitSyncProfile,
  remote_oid: &str,
  remote_files: BTreeMap<String, Vec<u8>>,
) -> anyhow::Result<BootstrapPlan> {
  let scope = store.writer_scope(profile).await?;
  let prepared = crate::export_docs::prepare_git_export(
    services,
    profile.workspace_id,
    Some(profile.id),
    &profile.root_path,
    &profile.manifest_path,
    &remote_files,
  )
  .await?;
  prepared.ensure_complete()?;

  let document_bindings = store.get_bindings_by_profile(profile.id).await?;
  let file_bindings = store.get_file_bindings_by_profile(profile.id).await?;
  let storage = services.blob_storage()?;
  let mut files = Vec::with_capacity(file_bindings.len());
  for binding in &file_bindings {
    let key = myoxus_application::ports::blob::BlobKey::parse(&binding.blob_key)
      .map_err(anyhow::Error::msg)?
      .storage_key(profile.workspace_id);
    let blob = match storage.read_blob(&key).await {
      Ok(blob) => blob,
      // Preserve the runner's bounded read of deployed pre-publication bindings.
      Err(myoxus_application::ports::PortError::NotFound(_)) => storage.read_blob(&binding.blob_key).await?,
      Err(error) => return Err(error.into()),
    };
    files.push(BootstrapFile {
      binding: binding.clone(),
      bytes: blob.data.to_vec(),
    });
  }
  plan_bootstrap(
    profile,
    &scope,
    remote_oid,
    prepared.documents,
    prepared.manifest.organizer_revision.clone(),
    prepared.manifest.folders.clone(),
    document_bindings,
    file_bindings,
    files,
    remote_files,
    chrono::Utc::now(),
    move |manifest, files| {
      if manifest.documents.iter().any(|doc| {
        !prepared.manifest.documents.iter().any(|expected| {
          expected.doc_id == doc.doc_id
            && expected.repo_path == doc.repo_path
            && expected.content_hash == doc.content_hash
        })
      }) || manifest.documents.len() != prepared.manifest.documents.len()
      {
        return Err("bootstrap ordinary result differs from its shared projection".into());
      }
      for output in prepared.manifest.overview_outputs() {
        files.insert(
          output.repo_path.clone(),
          prepared
            .files
            .get(&output.repo_path)
            .ok_or("missing prepared overview")?
            .clone(),
        );
      }
      // Referenced assets packaged by normal directory export share the same
      // final destinations as bound files; they are projection bytes, not Docs.
      for (path, bytes) in prepared.files {
        if path != profile.manifest_path {
          if let Some(existing) = files.get(&path) {
            if *existing != bytes {
              return Err("bootstrap file differs from shared projection".into());
            }
          } else {
            files.insert(path, bytes);
          }
        }
      }
      *manifest = prepared.manifest;
      Ok(prepared.retired)
    },
  )
  .map_err(anyhow::Error::new)
}

async fn apply_bootstrap_tree(repository: &dyn GitRepositoryPort, plan: &BootstrapPlan) -> anyhow::Result<()> {
  for path in &plan.deletes {
    repository
      .delete_file(path)
      .await
      .with_context(|| format!("delete planned Git-only Markdown {path}"))?;
  }
  for path in &plan.report.writes {
    let bytes = plan
      .desired_files
      .get(path)
      .context("bootstrap write missing from desired tree")?;
    repository
      .write_file(path, bytes)
      .await
      .with_context(|| format!("write bootstrap path {path}"))?;
  }
  Ok(())
}

pub(crate) fn read_worktree(root: &Path) -> anyhow::Result<BTreeMap<String, Vec<u8>>> {
  fn visit(base: &Path, current: &Path, files: &mut BTreeMap<String, Vec<u8>>) -> anyhow::Result<()> {
    for entry in std::fs::read_dir(current)? {
      let entry = entry?;
      let path = entry.path();
      if path.file_name().is_some_and(|name| name == ".git") {
        continue;
      }
      if entry.file_type()?.is_symlink() {
        anyhow::bail!("output tree contains a symlink: {}", path.display());
      }
      if path.is_dir() {
        visit(base, &path, files)?;
      } else if path.is_file() {
        let relative = path
          .strip_prefix(base)?
          .to_string_lossy()
          .replace(std::path::MAIN_SEPARATOR, "/");
        files.insert(relative, std::fs::read(path)?);
      }
    }
    Ok(())
  }
  anyhow::ensure!(
    !std::fs::symlink_metadata(root)?.file_type().is_symlink(),
    "output root is a symlink"
  );
  let mut files = BTreeMap::new();
  visit(root, root, &mut files)?;
  Ok(files)
}

pub(super) fn postgres_backup_instruction() -> String {
  "myoxus-cli --database-url-file /etc/myoxus/database-url backup create --output ./myoxus-before-git-sync-bootstrap"
    .into()
}

fn print_bootstrap_output(output: BootstrapOutput, json: bool) -> anyhow::Result<()> {
  if json {
    print_json(&output);
  } else {
    println!("Profile: {}", output.report.profile_id);
    println!("Expected remote OID: {}", output.report.expected_remote_oid);
    println!("Documents: {}", output.report.documents);
    println!("Files: {}", output.report.files);
    println!("Writes: {}", output.report.writes.join(", "));
    println!("Deletes: {}", output.report.deletes.join(", "));
    println!("No-op: {}", output.report.no_op);
    if let Some(attempt) = &output.attempt {
      println!("Attempt: {} ({})", attempt.id, attempt.phase.as_str());
    }
    println!("Next action: {}", output.next_action);
    println!("Backup command: {}", output.backup_command);
  }
  Ok(())
}
