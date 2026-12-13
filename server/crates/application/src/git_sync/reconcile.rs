// SPDX-License-Identifier: AGPL-3.0-or-later
//! Reconcile engine: dual-baseline `(content x structure)` 3-way comparison
//! between Myoxus, Git, and persisted baselines.
//!
//! Determines content and structural actions (including `RenameVsRename` and
//! `RenameVsModify` conflicts) by comparing both content hashes (`M_L` / `M_G`)
//! and dual structural path baselines (`baseline_myoxus_path` /
//! `baseline_repo_path`), including legacy pre-1131 upgrade healing when
//! `baseline_myoxus_path` is `None`.

use super::hierarchy::canonical_paths_equivalent;
use myoxus_domain::git_sync::{ConflictType, SyncDirection};
use tracing::{debug, info, instrument};

/// The state of a document on one side (Myoxus or Git).
#[derive(Debug, Clone)]
pub struct SideState {
  pub exists: bool,
  pub content_hash: Option<String>,
  pub content: Option<String>, // Markdown content for conflict display
}

/// The baseline (last known common state).
#[derive(Debug, Clone)]
pub struct BaselineState {
  pub content_hash: String,
}

/// Dual-baseline structural inputs (`M_L_path` vs `M_G_path`) for unified
/// content × structure 3-way reconciliation.
#[derive(Debug, Clone, Default)]
pub struct StructuralContext<'a> {
  /// Current normalized outbound path planned from Myoxus Organizer + title.
  pub myoxus_path: Option<&'a str>,
  /// Current exact path observed in the Git working tree.
  pub git_path: Option<&'a str>,
  /// Last synchronized normalized Myoxus path (`binding.baseline_myoxus_path`).
  /// `None` on upgraded pre-`1131` bindings until first structural observation.
  pub baseline_myoxus_path: Option<&'a str>,
  /// Last observed Git path (`binding.repo_path` / `binding.baseline_repo_path`).
  pub baseline_git_path: Option<&'a str>,
  /// `true` when an upgraded pre-`1131` binding (`baseline_myoxus_path.is_none()`)
  /// sits at Organizer root while `baseline_git_path` lives in a subfolder under
  /// `profile.root_path`, indicating its Organizer placement should be healed.
  pub needs_legacy_subfolder_heal: bool,
}

/// Detailed result of [`reconcile_binding_full`] pairing the chosen
/// [`ReconcileAction`] with structural flags needed for execution and baseline
/// seeding.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReconcileOutcome {
  pub action: ReconcileAction,
  /// `true` when Myoxus moved/renamed the document relative to `baseline_myoxus_path`
  /// (so outbound `PushToGit` should write to `planned_repo_path` and retire old `repo_path`).
  pub myoxus_moved: bool,
  /// `true` when a `NoChange` binding needs its structural path baselines updated
  /// in PostgreSQL without touching Git (pre-`1131` baseline seeding or converged bilateral move).
  pub seed_structural_baseline: bool,
}

/// Result of reconciling a single document.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ReconcileAction {
  /// No changes on either side.
  NoChange,
  /// Only Myoxus changed (content, structure, or both) — push to Git.
  PushToGit,
  /// Only Git changed content — pull to Myoxus.
  PullToMyoxus,
  /// Only Git moved/renamed the document (content unchanged) — update Organizer
  /// placement and binding paths atomically.
  MoveInMyoxus,
  /// Git both modified content AND moved/renamed the document — pull content
  /// and update Organizer placement atomically.
  PullAndMoveInMyoxus,
  /// New document in Myoxus — create in Git.
  CreateInGit,
  /// New document in Git — create in Myoxus.
  CreateInMyoxus,
  /// Deleted in Myoxus — delete in Git.
  DeleteInGit,
  /// Deleted in Git — delete in Myoxus.
  DeleteInMyoxus,
  /// Both sides changed — conflict.
  Conflict(ConflictType),
  /// Deleted on one side, modified on other — conflict.
  DeleteConflict(ConflictType),
  /// Skipped due to sync direction policy.
  SkippedByPolicy,
}

/// Reconcile a single document binding (content-only convenience wrapper).
#[instrument(skip(myoxus, git, baseline))]
pub fn reconcile_binding(
  myoxus: &SideState,
  git: &SideState,
  baseline: Option<&BaselineState>,
  direction: SyncDirection,
) -> ReconcileAction {
  reconcile_binding_with_git_baseline(myoxus, git, baseline, None, direction)
}

/// Reconcile a document whose Git source spelling may differ from its
/// normalized Myoxus projection (content-only convenience wrapper).
#[instrument(skip(myoxus, git, baseline))]
pub fn reconcile_binding_with_git_baseline(
  myoxus: &SideState,
  git: &SideState,
  baseline: Option<&BaselineState>,
  git_baseline_hash: Option<&str>,
  direction: SyncDirection,
) -> ReconcileAction {
  reconcile_binding_full(myoxus, git, baseline, git_baseline_hash, None, direction).action
}

/// Unified dual-baseline 3-way reconciliation over `(content × structure)`.
///
/// Content compares `M_L_content` (`myoxus.content_hash` vs `baseline.content_hash`)
/// and `M_G_content` (`git.content_hash` vs `git_baseline_hash`).
/// Structure compares `M_L_path` (`myoxus_path` vs `baseline_myoxus_path`) and
/// `M_G_path` (`git_path` vs `baseline_git_path`).
///
/// Upgraded pre-`1131` bindings (`baseline_myoxus_path.is_none()`):
/// - If Git did not move and `needs_legacy_subfolder_heal` is true (document is
///   at Organizer root while `repo_path` lives in a subfolder under `root_path`),
///   heals Organizer placement via `MoveInMyoxus` (or `PullAndMoveInMyoxus` if
///   Git content also changed) without touching Git.
/// - Otherwise treats `myoxus_moved = false` and marks `seed_structural_baseline`
///   so pre-existing mixed-case or unplaced rows are never spuriously renamed or
///   flattened.
#[instrument(skip(myoxus, git, baseline, structure))]
pub fn reconcile_binding_full(
  myoxus: &SideState,
  git: &SideState,
  baseline: Option<&BaselineState>,
  git_baseline_hash: Option<&str>,
  structure: Option<&StructuralContext<'_>>,
  direction: SyncDirection,
) -> ReconcileOutcome {
  let can_push = matches!(direction, SyncDirection::Bidirectional | SyncDirection::MyoxusToGit);
  let can_pull = matches!(direction, SyncDirection::Bidirectional | SyncDirection::GitToMyoxus);

  let git_moved = structure
    .and_then(|s| match (s.git_path, s.baseline_git_path) {
      (Some(g), Some(bg)) => Some(g != bg),
      _ => None,
    })
    .unwrap_or(false);

  let (myoxus_moved, legacy_heal, needs_seed) = match structure {
    Some(s) => match s.baseline_myoxus_path {
      Some(bm) => (s.myoxus_path.is_some_and(|m| m != bm), false, false),
      None => {
        if !git_moved && s.needs_legacy_subfolder_heal {
          (false, true, false)
        } else {
          (false, false, s.myoxus_path.is_some())
        }
      }
    },
    None => (false, false, false),
  };

  let outcome = |action: ReconcileAction| ReconcileOutcome {
    action,
    myoxus_moved,
    seed_structural_baseline: false,
  };

  match (myoxus.exists, git.exists) {
    // Both exist
    (true, true) => {
      let myoxus_hash = myoxus.content_hash.as_deref();
      let git_hash = git.content_hash.as_deref();

      if let Some(base) = baseline {
        let git_base = git_baseline_hash.unwrap_or(&base.content_hash);
        let raw_myoxus_changed = myoxus_hash.is_none_or(|h| h != base.content_hash);
        let raw_git_changed = git_hash.is_none_or(|h| h != git_base);
        let content_converged = raw_myoxus_changed && raw_git_changed && myoxus_hash == git_hash;
        let mc = raw_myoxus_changed && !content_converged;
        let gc = raw_git_changed && !content_converged;

        // 1. Both sides modified content divergently.
        if mc && gc {
          info!("both sides modified content — BothModified conflict");
          return outcome(ReconcileAction::Conflict(ConflictType::BothModified));
        }

        // 2. Evaluate bilateral vs unilateral structural moves.
        let paths_converged = if myoxus_moved && git_moved {
          structure
            .and_then(|s| match (s.myoxus_path, s.git_path) {
              (Some(m), Some(g)) => Some(canonical_paths_equivalent(m, g)),
              _ => None,
            })
            .unwrap_or(false)
        } else {
          false
        };

        if myoxus_moved && git_moved && !paths_converged {
          info!("both sides moved document to different paths — RenameVsRename conflict");
          return outcome(ReconcileAction::Conflict(ConflictType::RenameVsRename));
        }

        // Bilateral converged move: treat structure as converged and reconcile content
        // before checking cross-side RenameVsModify.
        if myoxus_moved && git_moved && paths_converged {
          debug!("both sides moved to equivalent canonical path");
          return if mc {
            ReconcileOutcome {
              action: if can_push {
                ReconcileAction::PushToGit
              } else {
                ReconcileAction::SkippedByPolicy
              },
              myoxus_moved: false,
              seed_structural_baseline: false,
            }
          } else if gc {
            ReconcileOutcome {
              action: if can_pull {
                ReconcileAction::PullToMyoxus
              } else {
                ReconcileAction::SkippedByPolicy
              },
              myoxus_moved: false,
              seed_structural_baseline: false,
            }
          } else {
            ReconcileOutcome {
              action: ReconcileAction::NoChange,
              myoxus_moved: false,
              seed_structural_baseline: true,
            }
          };
        }

        // Cross-side move + content edit (exclude legacy_heal since Git itself did not move).
        if (git_moved && mc) || (myoxus_moved && gc) {
          info!("one side moved while the other edited content — RenameVsModify conflict");
          return outcome(ReconcileAction::Conflict(ConflictType::RenameVsModify));
        }

        // Unilateral Myoxus change (content, move, or both).
        // Note: if legacy_heal is true AND mc is true, push content to existing
        // `binding.repo_path` (`myoxus_moved = false`) so the Git subfolder is preserved.
        if mc || myoxus_moved {
          return outcome(if can_push {
            ReconcileAction::PushToGit
          } else {
            ReconcileAction::SkippedByPolicy
          });
        }

        // Unilateral Git change (content, move/legacy_heal, or both).
        let inbound_move = git_moved || legacy_heal;
        match (gc, inbound_move) {
          (true, true) => outcome(if can_pull {
            ReconcileAction::PullAndMoveInMyoxus
          } else {
            ReconcileAction::SkippedByPolicy
          }),
          (false, true) => outcome(if can_pull {
            ReconcileAction::MoveInMyoxus
          } else {
            ReconcileAction::SkippedByPolicy
          }),
          (true, false) => outcome(if can_pull {
            ReconcileAction::PullToMyoxus
          } else {
            ReconcileAction::SkippedByPolicy
          }),
          (false, false) => {
            debug!("both sides match their last observed representations");
            ReconcileOutcome {
              action: ReconcileAction::NoChange,
              myoxus_moved: false,
              seed_structural_baseline: needs_seed,
            }
          }
        }
      } else {
        // LOW-01: without a baseline, equal Option values are genuinely
        // identical; differing values are an unresolved first-sync conflict.
        if myoxus_hash != git_hash {
          info!("no baseline, content differs — conflict");
          outcome(ReconcileAction::Conflict(ConflictType::BothModified))
        } else {
          outcome(ReconcileAction::NoChange)
        }
      }
    }

    // Only in Myoxus
    (true, false) => {
      if let Some(base) = baseline {
        // Was in baseline -> deleted in Git
        if can_pull {
          let myoxus_changed = myoxus.content_hash.as_deref() != Some(base.content_hash.as_str()) || myoxus_moved;
          if myoxus_changed {
            outcome(ReconcileAction::DeleteConflict(ConflictType::ModifyVsDelete))
          } else {
            outcome(ReconcileAction::DeleteInMyoxus)
          }
        } else {
          outcome(ReconcileAction::SkippedByPolicy)
        }
      } else {
        // New in Myoxus
        outcome(if can_push {
          ReconcileAction::CreateInGit
        } else {
          ReconcileAction::SkippedByPolicy
        })
      }
    }

    // Only in Git
    (false, true) => {
      if let Some(base) = baseline {
        // Was in baseline -> deleted in Myoxus
        if can_push {
          let git_base = git_baseline_hash.unwrap_or(&base.content_hash);
          let git_changed = git.content_hash.as_deref() != Some(git_base) || git_moved;
          if git_changed {
            outcome(ReconcileAction::DeleteConflict(ConflictType::DeleteVsModify))
          } else {
            outcome(ReconcileAction::DeleteInGit)
          }
        } else {
          outcome(ReconcileAction::SkippedByPolicy)
        }
      } else {
        // New in Git
        outcome(if can_pull {
          ReconcileAction::CreateInMyoxus
        } else {
          ReconcileAction::SkippedByPolicy
        })
      }
    }

    // Neither exists
    (false, false) => {
      debug!("both sides missing — nothing to do");
      outcome(ReconcileAction::NoChange)
    }
  }
}

#[cfg(test)]
mod tests {
  use super::*;

  // ── Helpers ──────────────────────────────────────────────────────────

  fn side(exists: bool, hash: &str) -> SideState {
    SideState {
      exists,
      content_hash: if exists { Some(hash.to_string()) } else { None },
      content: None,
    }
  }

  fn absent() -> SideState {
    SideState {
      exists: false,
      content_hash: None,
      content: None,
    }
  }

  fn baseline(hash: &str) -> BaselineState {
    BaselineState {
      content_hash: hash.to_string(),
    }
  }

  // ── Both exist, identical ───────────────────────────────────────────

  #[test]
  fn both_identical_no_change() {
    let action = reconcile_binding(
      &side(true, "abc"),
      &side(true, "abc"),
      Some(&baseline("abc")),
      SyncDirection::Bidirectional,
    );
    assert_eq!(action, ReconcileAction::NoChange);
  }

  #[test]
  fn both_identical_no_baseline_no_change() {
    let action = reconcile_binding(
      &side(true, "abc"),
      &side(true, "abc"),
      None,
      SyncDirection::Bidirectional,
    );
    assert_eq!(action, ReconcileAction::NoChange);
  }

  // ── Only Myoxus changed ─────────────────────────────────────────────

  #[test]
  fn only_myoxus_changed_push_to_git() {
    let action = reconcile_binding(
      &side(true, "new"),
      &side(true, "old"),
      Some(&baseline("old")),
      SyncDirection::Bidirectional,
    );
    assert_eq!(action, ReconcileAction::PushToGit);
  }

  #[test]
  fn only_myoxus_changed_myoxus_to_git_direction() {
    let action = reconcile_binding(
      &side(true, "new"),
      &side(true, "old"),
      Some(&baseline("old")),
      SyncDirection::MyoxusToGit,
    );
    assert_eq!(action, ReconcileAction::PushToGit);
  }

  #[test]
  fn only_myoxus_changed_git_to_myoxus_skipped() {
    let action = reconcile_binding(
      &side(true, "new"),
      &side(true, "old"),
      Some(&baseline("old")),
      SyncDirection::GitToMyoxus,
    );
    assert_eq!(action, ReconcileAction::SkippedByPolicy);
  }

  // ── Only Git changed ────────────────────────────────────────────────

  #[test]
  fn only_git_changed_pull_to_myoxus() {
    let action = reconcile_binding(
      &side(true, "old"),
      &side(true, "new"),
      Some(&baseline("old")),
      SyncDirection::Bidirectional,
    );
    assert_eq!(action, ReconcileAction::PullToMyoxus);
  }

  #[test]
  fn only_git_changed_git_to_myoxus_direction() {
    let action = reconcile_binding(
      &side(true, "old"),
      &side(true, "new"),
      Some(&baseline("old")),
      SyncDirection::GitToMyoxus,
    );
    assert_eq!(action, ReconcileAction::PullToMyoxus);
  }

  #[test]
  fn only_git_changed_myoxus_to_git_skipped() {
    let action = reconcile_binding(
      &side(true, "old"),
      &side(true, "new"),
      Some(&baseline("old")),
      SyncDirection::MyoxusToGit,
    );
    assert_eq!(action, ReconcileAction::SkippedByPolicy);
  }

  // ── Both changed — conflict ─────────────────────────────────────────

  #[test]
  fn both_changed_conflict() {
    let action = reconcile_binding(
      &side(true, "m_new"),
      &side(true, "g_new"),
      Some(&baseline("old")),
      SyncDirection::Bidirectional,
    );
    assert_eq!(action, ReconcileAction::Conflict(ConflictType::BothModified));
  }

  #[test]
  fn no_baseline_content_differs_conflict() {
    let action = reconcile_binding(
      &side(true, "m_ver"),
      &side(true, "g_ver"),
      None,
      SyncDirection::Bidirectional,
    );
    assert_eq!(action, ReconcileAction::Conflict(ConflictType::BothModified));
  }

  // ── New in Myoxus (no baseline) — create in Git ─────────────────────

  #[test]
  fn new_in_myoxus_create_in_git() {
    let action = reconcile_binding(&side(true, "new"), &absent(), None, SyncDirection::Bidirectional);
    assert_eq!(action, ReconcileAction::CreateInGit);
  }

  #[test]
  fn new_in_myoxus_git_to_myoxus_skipped() {
    let action = reconcile_binding(&side(true, "new"), &absent(), None, SyncDirection::GitToMyoxus);
    assert_eq!(action, ReconcileAction::SkippedByPolicy);
  }

  // ── New in Git (no baseline) — create in Myoxus ─────────────────────

  #[test]
  fn new_in_git_create_in_myoxus() {
    let action = reconcile_binding(&absent(), &side(true, "new"), None, SyncDirection::Bidirectional);
    assert_eq!(action, ReconcileAction::CreateInMyoxus);
  }

  #[test]
  fn new_in_git_myoxus_to_git_skipped() {
    let action = reconcile_binding(&absent(), &side(true, "new"), None, SyncDirection::MyoxusToGit);
    assert_eq!(action, ReconcileAction::SkippedByPolicy);
  }

  // ── Deleted in Git, Myoxus unchanged — delete in Myoxus ─────────────

  #[test]
  fn deleted_in_git_myoxus_unchanged_delete_in_myoxus() {
    let action = reconcile_binding(
      &side(true, "old"),
      &absent(),
      Some(&baseline("old")),
      SyncDirection::Bidirectional,
    );
    assert_eq!(action, ReconcileAction::DeleteInMyoxus);
  }

  #[test]
  fn deleted_in_git_myoxus_to_git_skipped() {
    let action = reconcile_binding(
      &side(true, "old"),
      &absent(),
      Some(&baseline("old")),
      SyncDirection::MyoxusToGit,
    );
    assert_eq!(action, ReconcileAction::SkippedByPolicy);
  }

  // ── Deleted in Git, Myoxus modified — delete conflict ───────────────

  #[test]
  fn deleted_in_git_myoxus_modified_delete_conflict() {
    let action = reconcile_binding(
      &side(true, "modified"),
      &absent(),
      Some(&baseline("old")),
      SyncDirection::Bidirectional,
    );
    assert_eq!(action, ReconcileAction::DeleteConflict(ConflictType::ModifyVsDelete));
  }

  // ── Deleted in Myoxus, Git unchanged — delete in Git ────────────────

  #[test]
  fn deleted_in_myoxus_git_unchanged_delete_in_git() {
    let action = reconcile_binding(
      &absent(),
      &side(true, "old"),
      Some(&baseline("old")),
      SyncDirection::Bidirectional,
    );
    assert_eq!(action, ReconcileAction::DeleteInGit);
  }

  #[test]
  fn deleted_in_myoxus_git_to_myoxus_skipped() {
    let action = reconcile_binding(
      &absent(),
      &side(true, "old"),
      Some(&baseline("old")),
      SyncDirection::GitToMyoxus,
    );
    assert_eq!(action, ReconcileAction::SkippedByPolicy);
  }

  // ── Deleted in Myoxus, Git modified — delete conflict ───────────────

  #[test]
  fn deleted_in_myoxus_git_modified_delete_conflict() {
    let action = reconcile_binding(
      &absent(),
      &side(true, "modified"),
      Some(&baseline("old")),
      SyncDirection::Bidirectional,
    );
    assert_eq!(action, ReconcileAction::DeleteConflict(ConflictType::DeleteVsModify));
  }

  // ── Both missing ────────────────────────────────────────────────────

  #[test]
  fn both_missing_no_change() {
    let action = reconcile_binding(&absent(), &absent(), None, SyncDirection::Bidirectional);
    assert_eq!(action, ReconcileAction::NoChange);
  }

  #[test]
  fn both_missing_with_baseline_no_change() {
    let action = reconcile_binding(
      &absent(),
      &absent(),
      Some(&baseline("old")),
      SyncDirection::Bidirectional,
    );
    assert_eq!(action, ReconcileAction::NoChange);
  }

  // ── Direction policy edge cases ─────────────────────────────────────

  #[test]
  fn both_changed_conflict_regardless_of_direction() {
    // Conflicts are reported even with restricted direction
    for dir in [
      SyncDirection::Bidirectional,
      SyncDirection::MyoxusToGit,
      SyncDirection::GitToMyoxus,
    ] {
      let action = reconcile_binding(&side(true, "m_new"), &side(true, "g_new"), Some(&baseline("old")), dir);
      assert_eq!(
        action,
        ReconcileAction::Conflict(ConflictType::BothModified),
        "conflict should be reported for direction {dir}"
      );
    }
  }

  #[test]
  fn create_in_git_requires_push_direction() {
    let m = side(true, "new");
    let g = absent();

    let bidi = reconcile_binding(&m, &g, None, SyncDirection::Bidirectional);
    assert_eq!(bidi, ReconcileAction::CreateInGit);

    let m2g = reconcile_binding(&m, &g, None, SyncDirection::MyoxusToGit);
    assert_eq!(m2g, ReconcileAction::CreateInGit);

    let g2m = reconcile_binding(&m, &g, None, SyncDirection::GitToMyoxus);
    assert_eq!(g2m, ReconcileAction::SkippedByPolicy);
  }

  #[test]
  fn create_in_myoxus_requires_pull_direction() {
    let m = absent();
    let g = side(true, "new");

    let bidi = reconcile_binding(&m, &g, None, SyncDirection::Bidirectional);
    assert_eq!(bidi, ReconcileAction::CreateInMyoxus);

    let g2m = reconcile_binding(&m, &g, None, SyncDirection::GitToMyoxus);
    assert_eq!(g2m, ReconcileAction::CreateInMyoxus);

    let m2g = reconcile_binding(&m, &g, None, SyncDirection::MyoxusToGit);
    assert_eq!(m2g, ReconcileAction::SkippedByPolicy);
  }

  // ── Unified dual-baseline content x structure 3-way matrix ───────────

  #[test]
  fn structural_matrix_covers_moves_conflicts_convergence_and_pre1131_heal_seed() {
    let base = baseline("h-base");

    // 1. Neither content nor structure changed -> NoChange (no seed needed).
    let no_change = reconcile_binding_full(
      &side(true, "h-base"),
      &side(true, "h-base"),
      Some(&base),
      Some("h-base"),
      Some(&StructuralContext {
        myoxus_path: Some("content/team/a.md"),
        git_path: Some("content/Team/A.md"),
        baseline_myoxus_path: Some("content/team/a.md"),
        baseline_git_path: Some("content/Team/A.md"),
        needs_legacy_subfolder_heal: false,
      }),
      SyncDirection::Bidirectional,
    );
    assert_eq!(no_change.action, ReconcileAction::NoChange);
    assert!(!no_change.myoxus_moved);
    assert!(!no_change.seed_structural_baseline);

    // 2. Content-only edit in Myoxus keeps myoxus_moved == false (preserves Git casing).
    let content_push = reconcile_binding_full(
      &side(true, "h-new"),
      &side(true, "h-base"),
      Some(&base),
      Some("h-base"),
      Some(&StructuralContext {
        myoxus_path: Some("content/team/a.md"),
        git_path: Some("content/Team/A.md"),
        baseline_myoxus_path: Some("content/team/a.md"),
        baseline_git_path: Some("content/Team/A.md"),
        needs_legacy_subfolder_heal: false,
      }),
      SyncDirection::Bidirectional,
    );
    assert_eq!(content_push.action, ReconcileAction::PushToGit);
    assert!(!content_push.myoxus_moved);

    // 3. Only Myoxus moved -> PushToGit with myoxus_moved == true.
    let myoxus_move = reconcile_binding_full(
      &side(true, "h-base"),
      &side(true, "h-base"),
      Some(&base),
      Some("h-base"),
      Some(&StructuralContext {
        myoxus_path: Some("content/archive/a.md"),
        git_path: Some("content/Team/A.md"),
        baseline_myoxus_path: Some("content/team/a.md"),
        baseline_git_path: Some("content/Team/A.md"),
        needs_legacy_subfolder_heal: false,
      }),
      SyncDirection::Bidirectional,
    );
    assert_eq!(myoxus_move.action, ReconcileAction::PushToGit);
    assert!(myoxus_move.myoxus_moved);

    // 4. Only Git moved -> MoveInMyoxus.
    let git_move = reconcile_binding_full(
      &side(true, "h-base"),
      &side(true, "h-base"),
      Some(&base),
      Some("h-base"),
      Some(&StructuralContext {
        myoxus_path: Some("content/team/a.md"),
        git_path: Some("content/Archive/A.md"),
        baseline_myoxus_path: Some("content/team/a.md"),
        baseline_git_path: Some("content/Team/A.md"),
        needs_legacy_subfolder_heal: false,
      }),
      SyncDirection::Bidirectional,
    );
    assert_eq!(git_move.action, ReconcileAction::MoveInMyoxus);

    // 5. Git moved AND edited content -> PullAndMoveInMyoxus.
    let git_pull_move = reconcile_binding_full(
      &side(true, "h-base"),
      &side(true, "h-git-new"),
      Some(&base),
      Some("h-base"),
      Some(&StructuralContext {
        myoxus_path: Some("content/team/a.md"),
        git_path: Some("content/Archive/A.md"),
        baseline_myoxus_path: Some("content/team/a.md"),
        baseline_git_path: Some("content/Team/A.md"),
        needs_legacy_subfolder_heal: false,
      }),
      SyncDirection::Bidirectional,
    );
    assert_eq!(git_pull_move.action, ReconcileAction::PullAndMoveInMyoxus);

    // 6. Both sides moved to different paths -> RenameVsRename.
    let rename_vs_rename = reconcile_binding_full(
      &side(true, "h-base"),
      &side(true, "h-base"),
      Some(&base),
      Some("h-base"),
      Some(&StructuralContext {
        myoxus_path: Some("content/eng/a.md"),
        git_path: Some("content/Archive/A.md"),
        baseline_myoxus_path: Some("content/team/a.md"),
        baseline_git_path: Some("content/Team/A.md"),
        needs_legacy_subfolder_heal: false,
      }),
      SyncDirection::Bidirectional,
    );
    assert_eq!(
      rename_vs_rename.action,
      ReconcileAction::Conflict(ConflictType::RenameVsRename)
    );

    // 7. Both sides moved to canonically equivalent target -> NoChange + baseline seed.
    let converged_move = reconcile_binding_full(
      &side(true, "h-base"),
      &side(true, "h-base"),
      Some(&base),
      Some("h-base"),
      Some(&StructuralContext {
        myoxus_path: Some("content/archive/a.md"),
        git_path: Some("content/Archive/A.md"),
        baseline_myoxus_path: Some("content/team/a.md"),
        baseline_git_path: Some("content/Team/A.md"),
        needs_legacy_subfolder_heal: false,
      }),
      SyncDirection::Bidirectional,
    );
    assert_eq!(converged_move.action, ReconcileAction::NoChange);
    assert!(converged_move.seed_structural_baseline);

    // 7b. Converged bilateral move + unilateral Myoxus content edit -> PushToGit (not RenameVsModify).
    let converged_move_edit = reconcile_binding_full(
      &side(true, "h-myoxus-new"),
      &side(true, "h-base"),
      Some(&base),
      Some("h-base"),
      Some(&StructuralContext {
        myoxus_path: Some("content/archive/a.md"),
        git_path: Some("content/Archive/A.md"),
        baseline_myoxus_path: Some("content/team/a.md"),
        baseline_git_path: Some("content/Team/A.md"),
        needs_legacy_subfolder_heal: false,
      }),
      SyncDirection::Bidirectional,
    );
    assert_eq!(converged_move_edit.action, ReconcileAction::PushToGit);
    assert!(!converged_move_edit.myoxus_moved);

    // 8. One side moved while the other edited content -> RenameVsModify (both directions).
    let git_moved_myoxus_edited = reconcile_binding_full(
      &side(true, "h-myoxus-new"),
      &side(true, "h-base"),
      Some(&base),
      Some("h-base"),
      Some(&StructuralContext {
        myoxus_path: Some("content/team/a.md"),
        git_path: Some("content/Archive/A.md"),
        baseline_myoxus_path: Some("content/team/a.md"),
        baseline_git_path: Some("content/Team/A.md"),
        needs_legacy_subfolder_heal: false,
      }),
      SyncDirection::Bidirectional,
    );
    assert_eq!(
      git_moved_myoxus_edited.action,
      ReconcileAction::Conflict(ConflictType::RenameVsModify)
    );
    let myoxus_moved_git_edited = reconcile_binding_full(
      &side(true, "h-base"),
      &side(true, "h-git-new"),
      Some(&base),
      Some("h-base"),
      Some(&StructuralContext {
        myoxus_path: Some("content/archive/a.md"),
        git_path: Some("content/Team/A.md"),
        baseline_myoxus_path: Some("content/team/a.md"),
        baseline_git_path: Some("content/Team/A.md"),
        needs_legacy_subfolder_heal: false,
      }),
      SyncDirection::Bidirectional,
    );
    assert_eq!(
      myoxus_moved_git_edited.action,
      ReconcileAction::Conflict(ConflictType::RenameVsModify)
    );

    // 9. Upgraded pre-1131 binding at Organizer root with Git subfolder -> heal via MoveInMyoxus.
    let pre1131_heal = reconcile_binding_full(
      &side(true, "h-base"),
      &side(true, "h-base"),
      Some(&base),
      Some("h-base"),
      Some(&StructuralContext {
        myoxus_path: Some("content/note.md"),
        git_path: Some("content/Legacy/Note.md"),
        baseline_myoxus_path: None,
        baseline_git_path: Some("content/Legacy/Note.md"),
        needs_legacy_subfolder_heal: true,
      }),
      SyncDirection::Bidirectional,
    );
    assert_eq!(pre1131_heal.action, ReconcileAction::MoveInMyoxus);

    // 10. Upgraded pre-1131 binding at root with mixed-case root file -> NoChange + seed baseline.
    let pre1131_seed = reconcile_binding_full(
      &side(true, "h-base"),
      &side(true, "h-base"),
      Some(&base),
      Some("h-base"),
      Some(&StructuralContext {
        myoxus_path: Some("content/note.md"),
        git_path: Some("content/Note.md"),
        baseline_myoxus_path: None,
        baseline_git_path: Some("content/Note.md"),
        needs_legacy_subfolder_heal: false,
      }),
      SyncDirection::Bidirectional,
    );
    assert_eq!(pre1131_seed.action, ReconcileAction::NoChange);
    assert!(pre1131_seed.seed_structural_baseline);
  }
}
