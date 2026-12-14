// SPDX-License-Identifier: AGPL-3.0-or-later

use bytes::Bytes;
use myoxus_domain::workbook::{CalculationState, SheetIdentity};
use uuid::Uuid;
use yrs::{Map, ReadTxn, StateVector, Transact};

use super::PreparedWorkbook;

/// The application allocates the same identities for SQL and the sync signal.
/// No caller may construct a seed directly from uninspected bytes.
#[derive(Clone)]
pub struct WorkbookSeed {
  package: Bytes,
  pub revision_id: Uuid,
  pub sheets: Vec<SheetIdentity>,
  pub calculation: CalculationState,
  pub signed: bool,
  pub folder_id: Option<String>,
  pub receipt: Option<super::ImportReceipt>,
}

impl std::fmt::Debug for WorkbookSeed {
  fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
    f.debug_struct("WorkbookSeed")
      .field("revision_id", &self.revision_id)
      .finish_non_exhaustive()
  }
}

impl WorkbookSeed {
  pub(crate) fn new(prepared: PreparedWorkbook, folder_id: Option<String>) -> Self {
    Self {
      package: prepared.original,
      revision_id: Uuid::new_v4(),
      sheets: prepared
        .inventory
        .sheets
        .into_iter()
        .map(|sheet| SheetIdentity {
          id: Uuid::new_v4(),
          file_id: sheet.file_id,
          anchors: Vec::new(),
          name: sheet.name,
        })
        .collect(),
      signed: prepared.inventory.signed,
      calculation: CalculationState::Imported,
      folder_id,
      receipt: None,
    }
  }

  pub(super) fn duplicate(selected: super::WorkbookRevision, folder_id: Option<String>) -> Self {
    let mut sheets = selected.sheets;
    for sheet in &mut sheets {
      sheet.id = Uuid::new_v4();
      // Incoming links belong exclusively to the original document.
      sheet.anchors.clear();
    }
    Self {
      package: selected.package,
      revision_id: Uuid::new_v4(),
      sheets,
      calculation: selected.calculation,
      signed: selected.signed,
      folder_id,
      receipt: None,
    }
  }

  pub fn package(&self) -> &[u8] {
    &self.package
  }

  /// Subscribers re-read authorized state after observing a different revision.
  pub fn initial_signal(&self, doc_id: Uuid) -> Vec<u8> {
    let doc = yrs::Doc::new();
    let identity = doc.get_or_insert_map("myoxus:workbook");
    let mut tx = doc.transact_mut();
    identity.insert(&mut tx, "docId", doc_id.to_string());
    identity.insert(&mut tx, "revisionId", self.revision_id.to_string());
    tx.encode_state_as_update_v1(&StateVector::default())
  }
}

/// Advance just the server signal against the locked, materialized live state.
/// Applying the historical Yjs signal itself would move the pointer backwards.
pub fn advance_signal(state: &[u8], revision_id: Uuid) -> crate::auth::AuthResult<Vec<u8>> {
  use yrs::updates::decoder::Decode;
  let invalid = || crate::auth::AuthError::Storage("invalid workbook signal".into());
  let doc = yrs::Doc::new();
  let signal = doc.get_or_insert_map("myoxus:workbook");
  doc
    .transact_mut()
    .apply_update(yrs::Update::decode_v1(state).map_err(|_| invalid())?)
    .map_err(|_| invalid())?;
  let mut tx = doc.transact_mut();
  if !signal.contains_key(&tx, "docId") || !signal.contains_key(&tx, "revisionId") {
    return Err(invalid());
  }
  signal.insert(&mut tx, "revisionId", revision_id.to_string());
  Ok(tx.encode_update_v1())
}
