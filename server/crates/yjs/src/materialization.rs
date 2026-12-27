// SPDX-License-Identifier: AGPL-3.0-or-later
//! Yjs v1 update validation, guarded decode, diff/candidate materialization, merge, and state vectors.

use thiserror::Error;
use tracing::{debug, instrument, trace, warn};
use yrs::updates::decoder::{Decode, DecodeLimits};
use yrs::updates::encoder::Encode;
use yrs::{Doc, ReadTxn, StateVector, Transact, Update};

use super::page_registration;

fn strict_ingress_decode_limits() -> DecodeLimits {
  DecodeLimits::default().with_reject_trailing_bytes(true)
}

/// Redacted structural validation failure for an externally supplied Yjs v1
/// update. The decoder's internal detail can contain parser state and is not
/// part of an API response or log entry.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Error)]
#[error("invalid Yjs v1 update")]
pub struct YjsUpdateValidationError;

/// Failure while establishing the bounded decode-once worker.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Error)]
pub enum YjsGuardedDecodeError {
  #[error("invalid Yjs v1 update")]
  InvalidUpdate,
  #[error("Yjs decoder worker unavailable")]
  WorkerUnavailable,
}

/// One structurally valid Yjs-v1 update decoded at the external ingress edge.
///
/// Keeping the owned decoder result avoids parsing untrusted client bytes a
/// second time when persistence classifies replay and CRDT novelty. The inner
/// Yrs representation intentionally remains private so application and SQL
/// layers cannot grow a second CRDT implementation.
pub struct DecodedYjsUpdate(Update);

impl std::fmt::Debug for DecodedYjsUpdate {
  fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
    formatter
      .debug_struct("DecodedYjsUpdate")
      .field("has_delete_set", &!self.0.delete_set().is_empty())
      .finish_non_exhaustive()
  }
}

/// Struct-clock relationship between one update and a server-derived state
/// vector.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum YjsStructClockNovelty {
  /// Every inserted struct clock is already represented by the vector.
  None,
  /// The update extends every affected client contiguously. The returned
  /// vector is safe to persist atomically with the update.
  Contiguous(Vec<u8>),
  /// At least one inserted range starts after a missing clock. The update is
  /// still new and must be persisted, but the derived vector must remain null
  /// until bounded reconstruction integrates the missing dependency.
  Discontinuous,
}

impl DecodedYjsUpdate {
  /// Whether this update carries a Yjs delete set.
  pub fn has_delete_set(&self) -> bool {
    !self.0.delete_set().is_empty()
  }

  /// Classify inserted struct clocks against an encoded Yjs-v1 state vector.
  pub fn classify_struct_clocks(
    &self,
    encoded_state_vector: &[u8],
  ) -> Result<YjsStructClockNovelty, YjsDiffMaterializationError> {
    let state_vector =
      StateVector::decode_v1(encoded_state_vector).map_err(|_| YjsDiffMaterializationError::InvalidStateVector)?;
    Ok(classify_struct_clocks(&self.0, state_vector))
  }
}

/// Decode and retain a Yjs-v1 update for validation and persistence
/// classification, rejecting unconsumed trailing bytes at the ingress edge.
pub fn decode_update_v1(update: &[u8]) -> Result<DecodedYjsUpdate, YjsUpdateValidationError> {
  Update::decode_v1_with_limits(update, &strict_ingress_decode_limits())
    .map(DecodedYjsUpdate)
    .map_err(|_| YjsUpdateValidationError)
}

/// Send-safe handle to one decoded Yjs-v1 update retained across the
/// persistence classification boundary without decoding untrusted bytes twice.
///
/// Decoded `myoxus-yrs` updates are unconditionally `Send + Sync`, so no
/// parked blocking thread or command channel is held across database lock
/// waits. The initial decoder semaphore permit is released as soon as wire
/// decoding completes; only a slow-path full materialization acquires a fresh
/// permit from `semaphore` while applying persisted updates.
pub struct ValidatedYjsUpdate {
  decoded: DecodedYjsUpdate,
  semaphore: std::sync::Arc<tokio::sync::Semaphore>,
}

impl std::fmt::Debug for ValidatedYjsUpdate {
  fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
    formatter
      .debug_struct("ValidatedYjsUpdate")
      .field("decoded", &self.decoded)
      .finish_non_exhaustive()
  }
}

/// Final persistence facts produced by candidate classification.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ClassifiedYjsCandidate {
  pub state_vector: Option<Vec<u8>>,
  pub is_crdt_noop: bool,
  pub registration: page_registration::PageRegistrationProjection,
}

/// First classification step. The repository streams persisted state only for
/// the materialization variant.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum YjsCandidatePlan {
  Complete(ClassifiedYjsCandidate),
  Materialize,
}

enum YjsCandidateSessionState {
  Complete(Option<ClassifiedYjsCandidate>),
  PendingMaterialize {
    decoded: DecodedYjsUpdate,
    max_input_bytes: usize,
    registration: page_registration::PageRegistrationRequest,
    semaphore: std::sync::Arc<tokio::sync::Semaphore>,
  },
  Materializing {
    sender: tokio::sync::mpsc::Sender<Vec<u8>>,
    materialized: tokio::sync::oneshot::Receiver<Result<ClassifiedYjsCandidate, YjsDiffMaterializationError>>,
    _permit: tokio::sync::OwnedSemaphorePermit,
  },
  Finished,
}

/// One-use classification session between the async repository cursor and
/// bounded slow-path materialization. Ordinary fast-path updates resolve
/// inline without spawning a blocking worker or allocating stream channels.
pub struct YjsCandidateSession {
  state: YjsCandidateSessionState,
}

impl YjsCandidateSession {
  pub async fn send_update(&self, update: Vec<u8>) -> Result<(), YjsDiffMaterializationError> {
    let YjsCandidateSessionState::Materializing { sender, .. } = &self.state else {
      return Err(YjsDiffMaterializationError::WorkerUnavailable);
    };
    sender
      .send(update)
      .await
      .map_err(|_| YjsDiffMaterializationError::WorkerUnavailable)
  }

  pub async fn plan(&mut self) -> Result<YjsCandidatePlan, YjsDiffMaterializationError> {
    match &mut self.state {
      YjsCandidateSessionState::Complete(result) => {
        let result = result.take().ok_or(YjsDiffMaterializationError::WorkerUnavailable)?;
        self.state = YjsCandidateSessionState::Finished;
        Ok(YjsCandidatePlan::Complete(result))
      }
      YjsCandidateSessionState::Materializing { .. } => Ok(YjsCandidatePlan::Materialize),
      YjsCandidateSessionState::Finished => Err(YjsDiffMaterializationError::WorkerUnavailable),
      YjsCandidateSessionState::PendingMaterialize { semaphore, .. } => {
        // Re-acquire a bounded decoder slot only for the slow full-materialization
        // path, after all transaction locks are already held, so DB lock waits
        // cannot occupy global decoder permits.
        let permit = semaphore
          .clone()
          .acquire_owned()
          .await
          .map_err(|_| YjsDiffMaterializationError::WorkerUnavailable)?;
        let YjsCandidateSessionState::PendingMaterialize {
          decoded,
          max_input_bytes,
          registration,
          ..
        } = std::mem::replace(&mut self.state, YjsCandidateSessionState::Finished)
        else {
          unreachable!("session state verified as PendingMaterialize");
        };
        let (sender, mut receiver) = tokio::sync::mpsc::channel(1);
        let (materialized_sender, materialized) = tokio::sync::oneshot::channel();
        tokio::task::spawn_blocking(move || {
          let result = materialize_candidate_with_registration(
            std::iter::from_fn(move || receiver.blocking_recv()),
            decoded,
            max_input_bytes,
            || false,
            &registration,
          )
          .map(|result| {
            let is_crdt_noop = result.is_crdt_noop();
            ClassifiedYjsCandidate {
              state_vector: result.state_vector,
              is_crdt_noop,
              registration: result.registration,
            }
          });
          let _ = materialized_sender.send(result);
        });
        self.state = YjsCandidateSessionState::Materializing {
          sender,
          materialized,
          _permit: permit,
        };
        Ok(YjsCandidatePlan::Materialize)
      }
    }
  }

  pub async fn finish(self) -> Result<ClassifiedYjsCandidate, YjsDiffMaterializationError> {
    match self.state {
      YjsCandidateSessionState::Materializing {
        sender,
        materialized,
        _permit,
      } => {
        drop(sender);
        let result = materialized
          .await
          .unwrap_or(Err(YjsDiffMaterializationError::WorkerUnavailable));
        drop(_permit);
        result
      }
      YjsCandidateSessionState::Complete(Some(result)) => Ok(result),
      YjsCandidateSessionState::Complete(None)
      | YjsCandidateSessionState::PendingMaterialize { .. }
      | YjsCandidateSessionState::Finished => Err(YjsDiffMaterializationError::WorkerUnavailable),
    }
  }
}

impl ValidatedYjsUpdate {
  /// Begin one semantic classification. Fast-path updates resolve inline;
  /// slow-path updates allocate a capacity-one input channel only when
  /// [`YjsCandidatePlan::Materialize`] is entered.
  pub fn classify(
    self,
    current_state_vector: Option<Vec<u8>>,
    max_input_bytes: usize,
  ) -> Result<YjsCandidateSession, YjsDiffMaterializationError> {
    self.classify_with_registration(current_state_vector, max_input_bytes, Default::default())
  }

  /// Derive unfinished page-registration facts during slow-path
  /// materialization while keeping ordinary edits on the inline fast path.
  pub fn classify_with_registration(
    self,
    current_state_vector: Option<Vec<u8>>,
    max_input_bytes: usize,
    registration: page_registration::PageRegistrationRequest,
  ) -> Result<YjsCandidateSession, YjsDiffMaterializationError> {
    let novelty = current_state_vector
      .as_deref()
      .map(|state| self.decoded.classify_struct_clocks(state));
    let fast = match novelty {
      Some(Ok(YjsStructClockNovelty::None)) if !self.decoded.has_delete_set() => Some(ClassifiedYjsCandidate {
        state_vector: current_state_vector,
        is_crdt_noop: true,
        registration: Default::default(),
      }),
      Some(Ok(YjsStructClockNovelty::Contiguous(state_vector))) => Some(ClassifiedYjsCandidate {
        state_vector: Some(state_vector),
        is_crdt_noop: false,
        registration: Default::default(),
      }),
      Some(Ok(YjsStructClockNovelty::Discontinuous)) => Some(ClassifiedYjsCandidate {
        state_vector: None,
        is_crdt_noop: false,
        registration: Default::default(),
      }),
      Some(Ok(YjsStructClockNovelty::None) | Err(YjsDiffMaterializationError::InvalidStateVector)) | None => None,
      Some(Err(error)) => return Err(error),
    };
    if let Some(result) = fast
      && matches!(registration, page_registration::PageRegistrationRequest::None)
    {
      return Ok(YjsCandidateSession {
        state: YjsCandidateSessionState::Complete(Some(result)),
      });
    }
    Ok(YjsCandidateSession {
      state: YjsCandidateSessionState::PendingMaterialize {
        decoded: self.decoded,
        max_input_bytes,
        registration,
        semaphore: self.semaphore,
      },
    })
  }
}

/// Decode one external update on a bounded blocking task and return the
/// `Send + Sync` decoded update immediately once wire decoding finishes.
///
/// The supplied decoder permit bounds the wire decode and is dropped before
/// returning so callers do not hold a global decoder permit across database
/// advisory or row lock waits.
pub async fn decode_update_v1_guarded(
  payload: Vec<u8>,
  permit: tokio::sync::OwnedSemaphorePermit,
) -> Result<(Vec<u8>, ValidatedYjsUpdate), YjsGuardedDecodeError> {
  let semaphore = tokio::sync::OwnedSemaphorePermit::semaphore(&permit).clone();
  let (payload, decoded) = tokio::task::spawn_blocking(move || {
    let decoded = decode_update_v1(&payload);
    drop(permit);
    decoded.map(|decoded| (payload, decoded))
  })
  .await
  .map_err(|_| YjsGuardedDecodeError::WorkerUnavailable)?
  .map_err(|_| YjsGuardedDecodeError::InvalidUpdate)?;
  Ok((payload, ValidatedYjsUpdate { decoded, semaphore }))
}

/// Canonical encoded empty Yjs-v1 state vector for a newly materialized
/// document.
pub fn empty_state_vector_v1() -> Vec<u8> {
  StateVector::default().encode_v1()
}

/// Validate the Yjs v1 wire structure without applying it to a document.
///
/// This is intentionally a decoder-only check. An incremental update may
/// refer to CRDT items that are not present in the receiving document yet;
/// dependency resolution remains the responsibility of the normal Yjs sync
/// flow. Callers handling untrusted bytes must apply their size limit before
/// invoking this function and must not expose the underlying decoder error.
pub fn validate_update_v1(update: &[u8]) -> Result<(), YjsUpdateValidationError> {
  decode_update_v1(update).map(|_| ())
}

/// Redacted failure from the bounded document load/diff materializer.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Error)]
pub enum YjsDiffMaterializationError {
  #[error("document load was cancelled")]
  Cancelled,
  #[error("invalid persisted Yjs v1 update")]
  InvalidUpdate,
  #[error("failed to apply persisted Yjs v1 update")]
  ApplyFailed,
  #[error("invalid Yjs v1 state vector")]
  InvalidStateVector,
  #[error("document sync input exceeds its configured bound")]
  InputTooLarge,
  #[error("Yjs decoder worker unavailable")]
  WorkerUnavailable,
}

/// Result produced from one Yrs document and one read transaction.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MaterializedYjsDiff {
  pub state_vector: Vec<u8>,
  pub missing: Vec<u8>,
  pub input_bytes: usize,
  pub update_count: usize,
}

/// Semantic result of applying one already-decoded candidate to the bounded
/// authoritative snapshot/tail stream.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MaterializedYjsCandidate {
  /// `None` means the candidate contains unresolved struct dependencies. The
  /// persisted acceleration vector must then remain null and be reconstructed
  /// lazily; the update itself is still durable CRDT information.
  pub state_vector: Option<Vec<u8>>,
  pub has_new_structs: bool,
  pub canonical_changed: bool,
  pub input_bytes: usize,
  pub update_count: usize,
  pub registration: page_registration::PageRegistrationProjection,
}

impl MaterializedYjsCandidate {
  /// A candidate is a CRDT no-op only when it adds neither struct clocks nor a
  /// canonical delete-set effect.
  pub fn is_crdt_noop(&self) -> bool {
    !self.has_new_structs && !self.canonical_changed
  }
}

pub(crate) fn apply_ordered_updates<I, B, C>(
  doc: &Doc,
  updates: I,
  max_input_bytes: usize,
  is_cancelled: &C,
) -> Result<(usize, usize), YjsDiffMaterializationError>
where
  I: IntoIterator<Item = B>,
  B: AsRef<[u8]>,
  C: Fn() -> bool,
{
  let mut input_bytes = 0usize;
  let mut update_count = 0usize;
  for payload in updates {
    if is_cancelled() {
      return Err(YjsDiffMaterializationError::Cancelled);
    }
    let payload = payload.as_ref();
    if payload.is_empty() {
      continue;
    }
    input_bytes = input_bytes.saturating_add(payload.len());
    if input_bytes > max_input_bytes {
      return Err(YjsDiffMaterializationError::InputTooLarge);
    }
    update_count += 1;
    let update = Update::decode_v1(payload).map_err(|_| YjsDiffMaterializationError::InvalidUpdate)?;
    doc
      .transact_mut()
      .apply_update(update)
      .map_err(|_| YjsDiffMaterializationError::ApplyFailed)?;
  }
  Ok((input_bytes, update_count))
}

pub(crate) fn classify_struct_clocks(update: &Update, mut state_vector: StateVector) -> YjsStructClockNovelty {
  let insertions = update.insertions(true);
  let mut has_new_structs = false;
  let mut discontinuous = false;

  for (client, ranges) in insertions.iter() {
    let mut clock = state_vector.get(client);
    for range in ranges {
      if range.end <= clock {
        continue;
      }
      has_new_structs = true;
      if range.start > clock {
        discontinuous = true;
        continue;
      }
      clock = clock.max(range.end);
    }
    state_vector.set_max(*client, clock);
  }

  if discontinuous {
    YjsStructClockNovelty::Discontinuous
  } else if has_new_structs {
    YjsStructClockNovelty::Contiguous(state_vector.encode_v1())
  } else {
    YjsStructClockNovelty::None
  }
}

/// Apply one decoded candidate to the same bounded materialization used by
/// document diff loading.
///
/// Persisted snapshot/tail payloads are consumed incrementally. New structs
/// are never discarded merely because their visible content matches existing
/// content. A delete-only candidate is a no-op only when applying it leaves the
/// canonical Yjs state unchanged.
pub fn materialize_candidate_v1<I, B, C>(
  updates: I,
  candidate: DecodedYjsUpdate,
  max_input_bytes: usize,
  is_cancelled: C,
) -> Result<MaterializedYjsCandidate, YjsDiffMaterializationError>
where
  I: IntoIterator<Item = B>,
  B: AsRef<[u8]>,
  C: Fn() -> bool,
{
  materialize_candidate_with_registration(updates, candidate, max_input_bytes, is_cancelled, &Default::default())
}

pub(crate) fn materialize_candidate_with_registration<I, B, C>(
  updates: I,
  candidate: DecodedYjsUpdate,
  max_input_bytes: usize,
  is_cancelled: C,
  registration: &page_registration::PageRegistrationRequest,
) -> Result<MaterializedYjsCandidate, YjsDiffMaterializationError>
where
  I: IntoIterator<Item = B>,
  B: AsRef<[u8]>,
  C: Fn() -> bool,
{
  let doc = Doc::new();
  let (input_bytes, update_count) = apply_ordered_updates(&doc, updates, max_input_bytes, &is_cancelled)?;
  if is_cancelled() {
    return Err(YjsDiffMaterializationError::Cancelled);
  }

  let (before_state_vector, before_canonical) = {
    let txn = doc.transact();
    (
      txn.state_vector(),
      txn.encode_state_as_update_v1(&StateVector::default()),
    )
  };
  let novelty = classify_struct_clocks(&candidate.0, before_state_vector);
  let has_new_structs = novelty != YjsStructClockNovelty::None;
  doc
    .transact_mut()
    .apply_update(candidate.0)
    .map_err(|_| YjsDiffMaterializationError::ApplyFailed)?;
  let registration = page_registration::project(&doc, registration);
  let (after_state_vector, after_canonical) = {
    let txn = doc.transact();
    (
      txn.state_vector().encode_v1(),
      txn.encode_state_as_update_v1(&StateVector::default()),
    )
  };

  Ok(MaterializedYjsCandidate {
    state_vector: match novelty {
      YjsStructClockNovelty::Discontinuous => None,
      YjsStructClockNovelty::None | YjsStructClockNovelty::Contiguous(_) => Some(after_state_vector),
    },
    has_new_structs,
    canonical_changed: before_canonical != after_canonical,
    input_bytes,
    update_count,
    registration,
  })
}

/// Materialized Yrs document from a single ordered snapshot/update stream.
pub struct MaterializedYjsDoc {
  pub doc: Doc,
  pub input_bytes: usize,
  pub update_count: usize,
}

/// Apply an ordered snapshot/update stream once into a live [`yrs::Doc`]
/// without re-encoding a full binary update.
pub fn materialize_doc_v1<I, B, C>(
  updates: I,
  max_input_bytes: usize,
  is_cancelled: C,
) -> Result<MaterializedYjsDoc, YjsDiffMaterializationError>
where
  I: IntoIterator<Item = B>,
  B: AsRef<[u8]>,
  C: Fn() -> bool,
{
  let doc = Doc::new();
  let (input_bytes, update_count) = apply_ordered_updates(&doc, updates, max_input_bytes, &is_cancelled)?;
  if is_cancelled() {
    return Err(YjsDiffMaterializationError::Cancelled);
  }
  Ok(MaterializedYjsDoc {
    doc,
    input_bytes,
    update_count,
  })
}

/// Apply an ordered snapshot/update stream once and derive state and diff.
///
/// The iterator is consumed incrementally, so callers can bridge a bounded
/// repository channel directly into this function without first collecting a
/// `Vec<Vec<u8>>`. Both response values are encoded from the same Yrs document
/// and transaction. Cancellation is checked between every persisted update;
/// no partial state is returned.
pub fn materialize_diff_v1<I, B, C>(
  updates: I,
  client_state_vector: Option<&[u8]>,
  max_input_bytes: usize,
  is_cancelled: C,
) -> Result<MaterializedYjsDiff, YjsDiffMaterializationError>
where
  I: IntoIterator<Item = B>,
  B: AsRef<[u8]>,
  C: Fn() -> bool,
{
  let doc = Doc::new();
  let client_state_vector = match client_state_vector {
    Some(encoded) => StateVector::decode_v1(encoded).map_err(|_| YjsDiffMaterializationError::InvalidStateVector)?,
    None => StateVector::default(),
  };
  let (input_bytes, update_count) = apply_ordered_updates(&doc, updates, max_input_bytes, &is_cancelled)?;

  if is_cancelled() {
    return Err(YjsDiffMaterializationError::Cancelled);
  }
  let txn = doc.transact();
  Ok(MaterializedYjsDiff {
    state_vector: txn.state_vector().encode_v1(),
    missing: txn.encode_state_as_update_v1(&client_state_vector),
    input_bytes,
    update_count,
  })
}

/// Merges multiple Yjs v1 updates into a single v1 binary update.
///
/// Uses `yrs::Doc` to apply all updates sequentially and then re-encode
/// the complete document state. This preserves CRDT semantics including
/// delete sets and parent-child relationships.
///
/// ## P101-TIMESTAMP: Why yrs-based merge, not codec binary-level
///
/// The previous implementation used the custom codec's `merge_updates_v1`
/// for binary-level merging, then re-encoded through `yrs::Doc`. This
/// two-step process produced incorrect output for complex structures
/// (YMap inside YArray): deleted items were resurrected because the
/// codec merge and yrs re-encoding handled parent references differently.
///
/// The yrs-based approach is semantically correct: it applies each update
/// to a `Doc` (which correctly processes delete sets, parent links, and
/// garbage collection), then encodes the final state.
///
/// ## Determinism note
///
/// `yrs::Doc::new()` assigns a random client ID, so the binary output
/// contains a different client ID on each call. However, the CRDT
/// *content* is identical — the client ID only affects struct metadata,
/// not the observable data. All Yjs implementations handle this
/// correctly during sync.
#[instrument(skip(updates))]
pub fn merge_updates(updates: Vec<Vec<u8>>) -> Result<Vec<u8>, String> {
  let count = updates.len();
  trace!(update_count = count, "merging yjs updates (yrs doc-based)");
  let non_empty: Vec<&[u8]> = updates.iter().filter(|u| !u.is_empty()).map(|u| u.as_slice()).collect();
  if non_empty.is_empty() {
    debug!("all updates empty, returning minimal update");
    return Ok(vec![0, 0]);
  }

  // Apply all updates to a single yrs Doc. This correctly processes
  // CRDT operations including delete sets, parent references, and
  // structural types (YArray, YMap, subdocs).
  let doc = Doc::new();
  for (i, payload) in non_empty.iter().enumerate() {
    let u = Update::decode_v1(payload).map_err(|e| format!("yrs decode update {} failed: {e}", i + 1))?;
    let mut tx = doc.transact_mut();
    tx.apply_update(u)
      .map_err(|e| format!("yrs apply update {} failed: {e}", i + 1))?;
  }

  // Encode the complete document state as a single update from the
  // beginning (empty state vector). This includes all structs and
  // the accumulated delete set.
  let result = doc.transact().encode_state_as_update_v1(&yrs::StateVector::default());

  debug!(
    input_count = count,
    output_size = result.len(),
    "successfully merged {} updates (yrs doc-based)",
    count
  );
  Ok(result)
}

/// Computes the missing diff between a Yjs v1 update and a client state vector.
///
/// Uses yrs `Doc` to decode the full update and then `encode_diff_v1` to
/// produce only the items the client is missing. This replaces the previous
/// codec-based implementation which corrupted large numeric values (Int53/
/// Float64) during encode — the root cause of the Jan-1970 date bug
/// (P101-TIMESTAMP).
///
/// Equivalent to JavaScript `Y.diffUpdate(update, stateVector)`.
#[instrument(skip(current_data, state_vector))]
pub fn get_missing_diff(current_data: &[u8], state_vector: &[u8]) -> Result<Vec<u8>, String> {
  trace!(
    data_size = current_data.len(),
    sv_size = state_vector.len(),
    "computing yjs diff (yrs-based)"
  );

  if current_data.is_empty() {
    debug!("empty current_data, returning empty update");
    return Ok(vec![0, 0]);
  }

  // Decode full update into a yrs Doc
  let doc = Doc::new();
  let update = Update::decode_v1(current_data).map_err(|e| format!("yrs decode failed: {e}"))?;
  {
    let mut txn = doc.transact_mut();
    txn
      .apply_update(update)
      .map_err(|e| format!("yrs apply update failed: {e}"))?;
  }

  // Parse client state vector
  let sv = if state_vector.is_empty() || state_vector == [0] {
    yrs::StateVector::default()
  } else {
    yrs::StateVector::decode_v1(state_vector).map_err(|e| format!("yrs SV decode failed: {e}"))?
  };

  // Encode only the diff the client needs
  let txn = doc.transact();
  let result = txn.encode_diff_v1(&sv);

  debug!(diff_size = result.len(), "yrs diff computed");
  Ok(result)
}

/// Extracts the state vector from a Yjs v1 update binary.
///
/// Uses yrs `Doc` to decode the update and extract the state vector.
/// This replaces the previous codec-based implementation for consistency
/// with the yrs-based `merge_updates` and `get_missing_diff`.
#[instrument(skip(current_data))]
pub fn get_state_vector(current_data: &[u8]) -> Result<Vec<u8>, String> {
  trace!(data_size = current_data.len(), "extracting yjs state vector (yrs)");
  if current_data.is_empty() {
    debug!("empty input, returning empty state vector");
    return Ok(vec![0]); // encoded empty SV = single varint 0 (zero entries)
  }
  let doc = Doc::new();
  let update = Update::decode_v1(current_data).map_err(|e| format!("yrs decode failed: {e}"))?;
  {
    let mut txn = doc.transact_mut();
    txn
      .apply_update(update)
      .map_err(|e| format!("yrs apply update failed: {e}"))?;
  }
  let txn = doc.transact();
  let result = txn.state_vector().encode_v1();
  debug!(sv_size = result.len(), "state vector extracted (yrs)");
  Ok(result)
}
