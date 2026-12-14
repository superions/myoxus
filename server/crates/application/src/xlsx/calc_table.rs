// SPDX-License-Identifier: AGPL-3.0-or-later

//! Live Page references. Every operation starts from a reachable, persisted
//! block. A lease is for one request or subscription, never a capability.
use super::{CellCommand, WorkbookMutation, WorkbookOutcome, WorkbookRequest, WorkbookService, view::*};
use crate::{
  auth::{AuthError, AuthResult},
  doc::embed_output::calc_source,
  permission::{AccessController, DocResource},
};
use myoxus_domain::{
  permission::DocAction,
  workbook::{AnchorKind, CellRange},
};
use uuid::Uuid;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CalcRange {
  pub area: CellRange,
  pub kind: AnchorKind,
}

#[derive(Clone, Debug, serde::Serialize)]
pub struct CalcLink {
  pub block_id: String,
  pub workbook_id: String,
  pub anchor_id: Uuid,
}

#[derive(PartialEq, Eq)]
pub struct CalcBinding {
  pub title: String,
  pub revision_id: Uuid,
  pub selection: CalcRange,
}

pub struct InlineScope {
  pub page_id: Uuid,
  pub sequence: i64,
  pub link: CalcLink,
  pub area: CellRange,
}

enum CalcMode {
  Live(InlineScope),
  History { history_id: i64, link: CalcLink },
}

pub struct CalcTable<'a, 'b> {
  service: &'a WorkbookService<'b>,
  page: &'a DocResource,
  source: DocResource,
  mode: CalcMode,
  binding: CalcBinding,
}

fn stale() -> AuthError {
  AuthError::InvalidInput("MIX_CALC_TABLE_UNAVAILABLE".into())
}

impl<'b> WorkbookService<'b> {
  /// List candidates through the normal source reader. The client must
  /// submit the exact candidate and revision when confirming insertion.
  #[tracing::instrument(skip_all)]
  pub async fn calc_ranges(&self, source: &DocResource, revision: Uuid) -> AuthResult<Vec<CalcRange>> {
    self
      .project(source, None, Some(revision), |model, _| Ok(model.choices()))
      .await
  }

  /// Link allocation changes only revision metadata. A Page editor does not
  /// need source write rights and cannot change cells or the source signal.
  #[tracing::instrument(skip_all)]
  pub async fn bind_calc_range(
    &self,
    page: &DocResource,
    workbook: Uuid,
    revision: Uuid,
    selection: CalcRange,
  ) -> AuthResult<Uuid> {
    self.permission.assert(page, DocAction::Update).await?;
    if page.doc_id == workbook || self.pointer(page, None).await?.is_some() {
      return Err(stale());
    }
    let source = DocResource {
      doc_id: workbook,
      ..*page
    };
    let candidate = selection.clone();
    self
      .project(&source, None, Some(revision), move |m, _| m.validate_link(&candidate))
      .await?;
    self
      .documents
      .store()
      .bind_calc_range(page, workbook, revision, selection)
      .await
  }

  /// A paragraph edit may race a tile or metadata read. Resolve the persisted
  /// block once more on a changed Page, never widening a write's captured scope.
  async fn read_binding(
    &self,
    page: &DocResource,
    source: &DocResource,
    sequence: i64,
    link: &CalcLink,
  ) -> AuthResult<(CalcBinding, i64)> {
    let store = self.documents.store();
    match store.calc_binding(source, page.doc_id, sequence, link).await {
      Ok(binding) => Ok((binding, sequence)),
      Err(AuthError::InvalidInput(reason)) if reason == "MIX_CALC_TABLE_UNAVAILABLE" => {
        let (current, next) = calc_source(self.documents, self.permission, page, link).await?;
        if current.doc_id != source.doc_id || next == sequence {
          return Err(stale());
        }
        let binding = store.calc_binding(source, page.doc_id, next, link).await?;
        Ok((binding, next))
      }
      Err(error) => Err(error),
    }
  }

  #[tracing::instrument(skip_all)]
  pub async fn calc_table<'a>(&'a self, page: &'a DocResource, link: CalcLink) -> AuthResult<CalcTable<'a, 'b>> {
    let (source, sequence) = calc_source(self.documents, self.permission, page, &link).await?;
    let (binding, sequence) = self.read_binding(page, &source, sequence, &link).await?;
    let selection = binding.selection.clone();
    self
      .project(&source, None, Some(binding.revision_id), move |m, _| {
        m.validate_link(&selection)
      })
      .await?;
    let scope = InlineScope {
      page_id: page.doc_id,
      sequence,
      link,
      area: binding.selection.area,
    };
    let table = CalcTable {
      service: self,
      page,
      source,
      mode: CalcMode::Live(scope),
      binding,
    };
    table.check().await?;
    Ok(table)
  }

  /// Bind a historical Page embed strictly to its captured workbook revision
  /// and resolved selection. Never falls back to live head or bypasses ACL.
  #[tracing::instrument(skip_all)]
  pub async fn historical_calc_table<'a>(
    &'a self,
    page: &'a DocResource,
    history_id: i64,
    link: CalcLink,
  ) -> AuthResult<CalcTable<'a, 'b>> {
    self.permission.assert(page, DocAction::Read).await?;
    let (source_id, binding) = self
      .documents
      .store()
      .historical_calc_binding(page, history_id, &link)
      .await?;
    if source_id == page.doc_id {
      return Err(stale());
    }
    let source = DocResource {
      doc_id: source_id,
      ..*page
    };
    self.permission.assert(&source, DocAction::Read).await?;
    let selection = binding.selection.clone();
    self
      .project_revision(&source, binding.revision_id, move |m, _| m.validate_link(&selection))
      .await?;
    let table = CalcTable {
      service: self,
      page,
      source,
      mode: CalcMode::History { history_id, link },
      binding,
    };
    table.check().await?;
    Ok(table)
  }
}

impl CalcTable<'_, '_> {
  /// Revalidate both owners and the exact persisted link before delivery.
  /// Subscription ticks carry only invalidation, never cached values.
  #[tracing::instrument(skip_all)]
  pub async fn check(&self) -> AuthResult<i64> {
    let s = self.service;
    s.permission.assert(self.page, DocAction::Read).await?;
    s.permission.assert(&self.source, DocAction::Read).await?;
    match &self.mode {
      CalcMode::Live(scope) => {
        let (current, sequence) = s
          .read_binding(self.page, &self.source, scope.sequence, &scope.link)
          .await?;
        if current != self.binding {
          return Err(stale());
        }
        Ok(sequence)
      }
      CalcMode::History { history_id, link } => {
        let (source_id, current) = s
          .documents
          .store()
          .historical_calc_binding(self.page, *history_id, link)
          .await?;
        if source_id != self.source.doc_id || current != self.binding {
          return Err(stale());
        }
        Ok(0)
      }
    }
  }

  /// A one-shot subscription owns its binding. Subscribe before checking
  /// to close the join race. A missed wake, permission withdrawal or changed
  /// selection requires fresh resolution, never delivery from this instance.
  #[tracing::instrument(skip_all)]
  pub async fn until_invalidated(self, updates: &crate::events::WorkspaceResourceUpdates) {
    use tokio::sync::broadcast::error::RecvError;
    let CalcMode::Live(ref scope) = self.mode else {
      return;
    };
    let expected_sequence = scope.sequence;
    let mut wake = updates.subscribe();
    let mut heartbeat = tokio::time::interval(std::time::Duration::from_secs(5));
    heartbeat.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    loop {
      tokio::select! {
        _=heartbeat.tick()=>{},
        event=wake.recv()=>match event {
          Ok(workspace) if workspace!=self.page.workspace_id=>continue,
          Err(RecvError::Closed)=>return,
          _=>{},
        }
      }
      if !matches!(self.check().await, Ok(sequence) if sequence == expected_sequence) {
        return;
      }
    }
  }

  fn area(&self) -> CellRange {
    self.binding.selection.area
  }
  fn contains(&self, area: CellRange) -> AuthResult<()> {
    self.area().contains(area).then_some(()).ok_or_else(invalid_range)
  }
  fn revision(&self, rev: ViewRevision) -> AuthResult<()> {
    let expected_history = match self.mode {
      CalcMode::Live(_) => None,
      CalcMode::History { history_id, .. } => Some(history_id),
    };
    if rev.history_id != expected_history || rev.revision_id != self.binding.revision_id {
      return Err(stale());
    }
    Ok(())
  }

  #[tracing::instrument(skip_all)]
  pub async fn info(&self) -> AuthResult<(&CalcBinding, WorkbookInfo)> {
    let id = self.binding.revision_id;
    let mut info = match &self.mode {
      CalcMode::Live(_) => {
        self
          .service
          .project(&self.source, None, Some(id), |m, p| Ok(m.info(p)))
          .await?
      }
      CalcMode::History { .. } => {
        self
          .service
          .project_revision(&self.source, id, |m, p| Ok(m.info(p)))
          .await?
      }
    };
    let area = self.area();
    info.sheets.retain(|s| s.id == area.sheet_id);
    let sheet = info.sheets.first_mut().ok_or_else(stale)?;
    sheet.active = true;
    sheet.findings.clear();
    sheet.row_count = area.row + area.rows;
    sheet.column_count = area.column + area.columns;
    sheet.object_count = 0;
    sheet.frozen_rows = 0;
    sheet.frozen_columns = 0;
    sheet.resize_rows = false;
    sheet.resize_columns = false;
    sheet.auto_filter = None;
    info.structure_protected = true;
    info.actions.retain(|a| !matches!(a, WorkbookAction::Download));
    if matches!(self.mode, CalcMode::Live(_))
      && !info.signed
      && self.service.permission.can(self.page, DocAction::Update).await
      && self.service.permission.can(&self.source, DocAction::Update).await
    {
      let (undo, redo) = self
        .service
        .documents
        .store()
        .workbook_history_actions(&self.source, id, Some(area))
        .await?;
      info.actions.push(WorkbookAction::Edit);
      if undo {
        info.actions.push(WorkbookAction::Undo)
      }
      if redo {
        info.actions.push(WorkbookAction::Redo)
      }
    }
    self.check().await?;
    Ok((&self.binding, info))
  }

  pub async fn tile(&self, revision: ViewRevision, range: CellRange) -> AuthResult<Tile> {
    self.revision(revision)?;
    self.contains(range)?;
    let mut tile = match &self.mode {
      CalcMode::Live(_) => self.service.tile(&self.source, revision, range).await?,
      CalcMode::History { .. } => {
        if !range.fits_viewport() {
          return Err(invalid_range());
        }
        self
          .service
          .project_revision(&self.source, revision.revision_id, move |m, p| {
            m.tile(p.revision_id, range, revision.language)
          })
          .await?
      }
    };
    tile.merges.retain(|r| self.area().contains(*r));
    tile.objects.clear();
    self.check().await?;
    Ok(tile)
  }
  pub async fn formula(&self, rev: ViewRevision, at: CellRange) -> AuthResult<FormulaDetail> {
    self.revision(rev)?;
    self.contains(at)?;
    if at.rows != 1 || at.columns != 1 {
      return Err(invalid_range());
    }
    let area = self.area();
    let value = match &self.mode {
      CalcMode::Live(_) => {
        self
          .service
          .project(&self.source, None, Some(rev.revision_id), move |m, p| {
            m.scoped_formula(p.revision_id, area, at, rev.language)
          })
          .await?
      }
      CalcMode::History { .. } => {
        self
          .service
          .project_revision(&self.source, rev.revision_id, move |m, p| {
            m.scoped_formula(p.revision_id, area, at, rev.language)
          })
          .await?
      }
    };
    self.check().await?;
    Ok(value)
  }
  pub async fn clipboard(&self, rev: ViewRevision, range: CellRange) -> AuthResult<Vec<ClipboardCell>> {
    self.revision(rev)?;
    self.contains(range)?;
    let cells = match &self.mode {
      CalcMode::Live(_) => self.service.clipboard(&self.source, rev, range).await?,
      CalcMode::History { .. } => {
        if !range.is_valid() || range.rows.saturating_mul(range.columns) > 16384 {
          return Err(invalid_range());
        }
        self
          .service
          .project_revision(&self.source, rev.revision_id, move |m, _| {
            m.clipboard(range, rev.language)
          })
          .await?
      }
    };
    self.check().await?;
    Ok(cells)
  }
  pub async fn assist(&self, rev: ViewRevision, target: CellRange, text: String, caret: u32) -> AuthResult<Assistance> {
    if !matches!(self.mode, CalcMode::Live(_)) {
      return Err(AuthError::InvalidInput("MIX_WORKBOOK_HISTORY_READ_ONLY".into()));
    }
    self.revision(rev)?;
    // Sum inspects both the source selection and its destination.
    self.contains(CellRange {
      rows: target.rows.saturating_add(1),
      ..target
    })?;
    let mut result = self.service.assist(&self.source, rev, target, text, caret).await?;
    result.references.retain(|r| self.area().contains(r.area));
    self.check().await?;
    Ok(result)
  }
  #[tracing::instrument(skip_all)]
  pub async fn execute(self, request: WorkbookRequest) -> AuthResult<WorkbookOutcome> {
    self.service.permission.assert(self.page, DocAction::Update).await?;
    match &request.command {
      WorkbookMutation::Edit(edit) => {
        self.contains(edit.target)?;
        if let CellCommand::Fill { source } = edit.command {
          self.contains(source)?
        }
      }
      WorkbookMutation::Format { target, .. } => self.contains(*target)?,
      WorkbookMutation::PaintFormat { source, target } => {
        self.contains(*source)?;
        self.contains(*target)?;
      }
      WorkbookMutation::Merge { target, .. } => self.contains(*target)?,
      WorkbookMutation::Sort {
        target, auto_expand, ..
      } => {
        if *auto_expand {
          return Err(invalid_range());
        }
        self.contains(*target)?;
      }
      WorkbookMutation::Undo | WorkbookMutation::Redo => {}
      _ => return Err(invalid_range()),
    }
    self.check().await?;
    let CalcMode::Live(scope) = self.mode else {
      return Err(AuthError::InvalidInput("MIX_WORKBOOK_HISTORY_READ_ONLY".into()));
    };
    self.service.execute_scoped(&self.source, request, Some(scope)).await
  }
}
