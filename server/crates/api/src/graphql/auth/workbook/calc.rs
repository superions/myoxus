// SPDX-License-Identifier: AGPL-3.0-or-later

//! A link identifies a persisted Page block, never an ambient source grant.
use super::{Read, command::WorkbookRangeInput, projection_error, uuid};
use crate::graphql::utils::{require_session, resolve_doc_id};
use async_graphql::{Context, Error, InputObject, Result, SimpleObject};
use myoxus_application::{
  permission::DocResource,
  xlsx::{CalcBinding, CalcLink, CalcRange, WorkbookService},
};
use myoxus_domain::workbook::AnchorKind;

#[derive(SimpleObject)]
pub struct WorkbookChoice {
  pub id: String,
  pub title: String,
}
#[derive(InputObject)]
pub struct CalcLinkInput {
  block_id: String,
  workbook_id: String,
  anchor_id: String,
}
impl CalcLinkInput {
  pub(super) fn parse(self) -> Result<CalcLink> {
    Ok(CalcLink {
      block_id: self.block_id,
      workbook_id: self.workbook_id,
      anchor_id: uuid(&self.anchor_id)?,
    })
  }
}

#[derive(SimpleObject)]
pub(super) struct WorkbookCalcTable {
  title: String,
  selection: WorkbookCalcRange,
}
impl From<&CalcBinding> for WorkbookCalcTable {
  fn from(b: &CalcBinding) -> Self {
    Self {
      title: b.title.clone(),
      selection: b.selection.clone().into(),
    }
  }
}

#[derive(SimpleObject)]
pub struct WorkbookCalcRange {
  sheet_id: String,
  row: u32,
  column: u32,
  rows: u32,
  columns: u32,
  name: Option<String>,
  scope: Option<String>,
  table_id: Option<u32>,
}
impl From<CalcRange> for WorkbookCalcRange {
  fn from(selection: CalcRange) -> Self {
    let a = selection.area;
    let (name, scope, table_id) = match selection.kind {
      AnchorKind::Rectangle => (None, None, None),
      AnchorKind::Name { scope, name } => (Some(name), scope.map(|id| id.to_string()), None),
      AnchorKind::Table { file_id, name } => (Some(name), None, Some(file_id)),
    };
    Self {
      sheet_id: a.sheet_id.to_string(),
      row: a.row,
      column: a.column,
      rows: a.rows,
      columns: a.columns,
      name,
      scope,
      table_id,
    }
  }
}

impl Read {
  pub async fn choices(&self, revision: String) -> Result<Vec<WorkbookCalcRange>> {
    let service = WorkbookService {
      documents: self.state.doc(),
      permission: &self.state.permission_service(),
    };
    Ok(
      service
        .calc_ranges(&self.source, uuid(&revision)?)
        .await
        .map_err(projection_error)?
        .into_iter()
        .map(Into::into)
        .collect(),
    )
  }
}

#[derive(InputObject)]
pub struct BindCalcRangeInput {
  workspace_id: String,
  page_id: String,
  workbook_id: String,
  revision_id: String,
  area: WorkbookRangeInput,
  name: Option<String>,
  scope: Option<String>,
  table_id: Option<u32>,
}

pub async fn bind(ctx: &Context<'_>, input: BindCalcRangeInput) -> Result<String> {
  let (state, snapshot) = require_session(ctx).await?;
  let workspace_id = uuid(&input.workspace_id)?;
  let page = DocResource {
    user_id: snapshot.user.id,
    workspace_id,
    doc_id: resolve_doc_id(&state, workspace_id, &input.page_id).await?,
  };
  let workbook = resolve_doc_id(&state, workspace_id, &input.workbook_id).await?;
  let kind = match (input.name, input.scope, input.table_id) {
    (None, None, None) => AnchorKind::Rectangle,
    (Some(name), scope, None) => AnchorKind::Name {
      name,
      scope: scope.as_deref().map(uuid).transpose()?,
    },
    (Some(name), None, Some(file_id)) => AnchorKind::Table { file_id, name },
    _ => return Err(Error::new("Invalid Calc Table selection")),
  };
  let service = WorkbookService {
    documents: state.doc(),
    permission: &state.permission_service(),
  };
  Ok(
    service
      .bind_calc_range(
        &page,
        workbook,
        uuid(&input.revision_id)?,
        CalcRange {
          area: input.area.range()?,
          kind,
        },
      )
      .await
      .map_err(projection_error)?
      .to_string(),
  )
}
