// SPDX-License-Identifier: AGPL-3.0-or-later

//! The model owns reference semantics. The adapter owns the correspondence
//! between stable identities, workbook ordinals and OPC relationships.
use super::super::{PackageArchive, metadata, sheet::prefix};
use super::package_edit::{Changes, edit_part};
use super::{
  Action, Block, CellRef, DocState, EditError, Expr, InvalidOutput, InvalidPackage, LimitExceeded, Plan, Result,
  Revision, Session, SheetIdentity, Uuid, Visibility, Workbook, formula,
};
use crate::xlsx::SheetCommand;
use craft_xml::{El, Local, Node};
use serde_json::json;

pub(super) struct Tabs {
  pub dest: Vec<Option<usize>>,
  pub added: Option<String>,
  pub deleted: Option<String>,
  pub relation: String,
  pub position: usize,
  order: Vec<String>,
}

pub(super) fn execute(
  cmd: &SheetCommand,
  revision: &Revision<'_>,
  ids: &mut Vec<SheetIdentity>,
  preassigned_id: Option<Uuid>,
) -> Result<Option<(usize, Tabs, Workbook)>> {
  let book = &revision.opened.book;
  let locate = |id: &Uuid| ids.iter().position(|s| s.id == *id).ok_or(EditError::Invalid);
  let index = match cmd {
    SheetCommand::Add { after, .. } => locate(after)?,
    SheetCommand::Rename { sheet_id, .. } | SheetCommand::Move { sheet_id, .. } | SheetCommand::Delete { sheet_id } => {
      locate(sheet_id)?
    }
  };
  let target = &book.sheets[index];
  let refuse = |reason| super::super::cells::blocked(target, CellRef::new(0, 0), reason);
  if book.protected_structure {
    return Err(refuse(Block::Protected));
  }
  let graph = &revision.opened.inspection;
  if !graph.omit_previews.is_empty() {
    return Err(refuse(Block::Unsupported));
  }
  let validate = |name: &str, except: Option<usize>| -> Result<()> {
    if name.trim() != name
      || name.encode_utf16().count() > 31
      || name.chars().any(char::is_control)
      || book.check_sheet_name(name, except).is_err()
      || ids
        .iter()
        .enumerate()
        .any(|(i, s)| Some(i) != except && formula::same_name(name, &s.name))
    {
      return Err(EditError::Invalid);
    }
    Ok(())
  };
  let (command, params, position) = match cmd {
    SheetCommand::Add { name, .. } => {
      if ids.len() >= 256 {
        return Err(LimitExceeded.into());
      }
      validate(name, None)?;
      ("home.insertSheet", json!({"name":name,"before":index+1}), index + 1)
    }
    SheetCommand::Rename { name, .. } => {
      validate(name, Some(index))?;
      if name == &target.name {
        return Ok(None);
      }
      ("sheet.rename", json!({"name":name,"sheet":index}), index)
    }
    SheetCommand::Move { to, .. } => {
      let to = locate(to)?;
      if to == index {
        return Ok(None);
      }
      ("sheet.move", json!({"to":to,"sheet":index}), to)
    }
    SheetCommand::Delete { .. } => {
      if !book
        .sheets
        .iter()
        .enumerate()
        .any(|(i, s)| i != index && s.visibility == Visibility::Visible)
      {
        return Err(refuse(Block::Protected));
      }
      ("home.deleteSheet", json!({"sheet":index}), index)
    }
  };
  super::super::super::check_candidate(book)?;
  let mut session = Session::new();
  session.add_document(DocState::for_structure(book.clone()));
  session
    .execute_headless(command, params)
    .map_err(|_| refuse(Block::Unsupported))?;
  let mut after = session.doc().map_err(|_| InvalidOutput)?.wb.as_ref().clone();
  let original = ids.clone();
  let mut added = None;
  let mut deleted = None;
  let mut relation = String::new();
  match cmd {
    SheetCommand::Add { name, .. } => {
      if let Some(id) = preassigned_id {
        if id.is_nil() || ids.iter().any(|s| s.id == id) {
          return Err(EditError::Invalid);
        }
      }
      let file_id = (1..=ids.len() as u32 + 1)
        .find(|n| !ids.iter().any(|s| s.file_id == *n))
        .ok_or(InvalidOutput)?;
      let id = preassigned_id.unwrap_or_else(Uuid::new_v4);
      after.sheet_mut(position).ok_or(InvalidOutput)?.file_id = file_id;
      ids.insert(
        position,
        SheetIdentity {
          id,
          file_id,
          name: name.clone(),
          anchors: Vec::new(),
        },
      );
      relation = format!("rId{}", id.simple());
      added = Some(format!("xl/worksheets/sheet-{}.xml", id.simple()));
    }
    SheetCommand::Rename { name, .. } => ids[index].name = name.clone(),
    SheetCommand::Move { .. } => {
      let record = ids.remove(index);
      ids.insert(position, record);
    }
    SheetCommand::Delete { .. } => {
      ids.remove(index);
      let path = &graph.worksheets[index];
      let mut links = graph
        .links
        .iter()
        .flat_map(|(src, links)| links.iter().map(move |(id, l)| (src, id, l)))
        .filter(|(_, _, l)| l.target.as_ref() == Some(path));
      let (src, id, link) = links.next().ok_or(InvalidPackage)?;
      if src != "xl/workbook.xml"
        || link.kind != "worksheet"
        || links.next().is_some()
        || graph.links.contains_key(path)
      {
        return Err(refuse(Block::Unsupported));
      }
      relation = id.clone();
      deleted = Some(path.clone());
    }
  }
  let dest: Vec<_> = original
    .iter()
    .map(|old| ids.iter().position(|new| new.id == old.id))
    .collect();
  let order = original.into_iter().map(|s| s.name).collect();
  let tabs = Tabs {
    dest,
    added,
    deleted,
    relation,
    position,
    order,
  };
  after.set_active_sheet(tabs.visible(&after, book.active_sheet())?);
  super::super::super::check_candidate(&after)?;
  Ok(Some((index, tabs, after)))
}

impl Plan<'_> {
  /// An unresolved old spelling must never start resolving just because
  /// a new tab acquired that name. INDIRECT and 3-D references need a
  /// separate dependency proof and are rejected by the common pass.
  pub(super) fn unresolved(&self, expr: &Expr) -> bool {
    let Action::Tabs(t) = &self.action else { return false };
    let mut invalid = false;
    expr.walk(&mut |node| {
      let (name, qualified) = match node {
        Expr::Ref(r) => (r.sheet_name(), false),
        Expr::Name(n) => (n.rsplit_once('!').map(|(s, _)| s), true),
        Expr::Call(n, _) if n.contains('!') => {
          invalid = true;
          return;
        }
        _ => return,
      };
      if let Some(name) = name {
        invalid |= self.before.sheet_index(name).is_none()
          || (qualified && t.deleted.is_some() && self.target().eq_ignore_ascii_case(name));
      }
    });
    invalid
  }
}

impl Tabs {
  fn visible(&self, after: &Workbook, old: usize) -> Result<usize> {
    self
      .dest
      .get(old)
      .copied()
      .flatten()
      .filter(|&i| after.sheets[i].visibility == Visibility::Visible)
      .or_else(|| after.sheets.iter().position(|s| s.visibility == Visibility::Visible))
      .ok_or(InvalidOutput.into())
  }
  pub(super) fn adjust(&self, plan: &Plan<'_>, expr: &Expr) -> Option<Expr> {
    let next = if self.deleted.is_some() {
      formula::adjust::delete_sheet(expr.clone(), plan.target(), &self.order)
    } else {
      let name = &plan.after.sheets[self.dest[plan.index]?].name;
      if plan.target() == name {
        return None;
      }
      formula::adjust::rename_sheet(expr.clone(), plan.target(), name)
    };
    (next != *expr).then_some(next)
  }

  pub(super) fn workbook(&self, plan: &Plan<'_>, root: &mut El) -> Result<()> {
    let rel_ns = if super::super::package::namespace(root) == Some(super::super::package::STRICT_NS) {
      "http://purl.oclc.org/ooxml/officeDocument/relationships"
    } else {
      "http://schemas.openxmlformats.org/officeDocument/2006/relationships"
    };
    let list = root.child_mut(Local("sheets")).ok_or(InvalidPackage)?;
    let positions: Vec<_> = list
      .children
      .iter()
      .enumerate()
      .filter_map(|(i, n)| matches!(n, Node::El(_)).then_some(i))
      .collect();
    if positions.len() != self.dest.len() || list.elements().any(|e| e.local() != "sheet") {
      return Err(InvalidPackage.into());
    }
    let offset = positions[plan.index];
    if self.added.is_some() {
      let added = &plan.after.sheets[self.position];
      let el = El::new(format!("{}sheet", prefix(&list.name)))
        .with_attr("name", &added.name)
        .with_attr("sheetId", added.file_id)
        .with_attr("xmlns:r", rel_ns)
        .with_attr("r:id", &self.relation);
      list.children.insert(offset + 1, Node::El(el));
    } else {
      let Node::El(mut sheet) = list.children.remove(offset) else {
        return Err(InvalidPackage.into());
      };
      if self.deleted.is_none() {
        let name = &plan.after.sheets[self.position].name;
        if name != plan.target() {
          sheet.set_attr("name", name);
        }
        list.children.insert(positions[self.position], Node::El(sheet));
      } else if sheet.attr_local("id") != Some(&self.relation) {
        return Err(InvalidPackage.into());
      }
    }
    if let Some(views) = root.child_mut(Local("bookViews")) {
      for view in views.elements_mut() {
        if view.local() != "workbookView" {
          return Err(plan.unsafe_part());
        }
        for key in ["activeTab", "firstSheet"] {
          let old = view.attr_u32(key).unwrap_or_default() as usize;
          let next = self.visible(plan.after, old)?;
          if old != next {
            view.set_attr(key, next);
          }
        }
      }
    } else if plan.after.active_sheet() != 0 {
      let mut views = El::new(format!("{}bookViews", prefix(&root.name)));
      views
        .push(El::new(format!("{}workbookView", prefix(&root.name))).with_attr("activeTab", plan.after.active_sheet()));
      let at = root
        .children
        .iter()
        .position(|n| matches!(n,Node::El(e) if e.local()=="sheets"))
        .ok_or(InvalidPackage)?;
      root.children.insert(at, Node::El(views));
    }
    Ok(())
  }

  pub(super) fn parts(
    &self,
    plan: &Plan<'_>,
    revision: &Revision<'_>,
    zip: &mut PackageArchive<'_>,
    changes: &mut Changes,
  ) -> Result<()> {
    if let Some(path) = &self.deleted {
      metadata::remove_relationship(zip, changes, &self.relation, path)?;
    }
    if let Some(path) = &self.added {
      let mut strict = false;
      edit_part(zip, "xl/_rels/workbook.xml.rels", changes, |root| {
        let ty = root
          .elements()
          .find_map(|e| e.attr("Type").filter(|s| s.ends_with("/worksheet")))
          .ok_or(InvalidPackage)?;
        strict = ty.starts_with("http://purl.oclc.org/");
        let el = El::new(format!("{}Relationship", prefix(&root.name)))
          .with_attr("Id", &self.relation)
          .with_attr("Type", ty)
          .with_attr("Target", &path[3..]);
        root.push(el);
        Ok(())
      })?;
      edit_part(zip, "[Content_Types].xml", changes, |root| {
        root.push(
          El::new(format!("{}Override", prefix(&root.name)))
            .with_attr("PartName", format!("/{path}"))
            .with_attr("ContentType", super::super::package::SHEET_TYPE),
        );
        Ok(())
      })?;
      let ns = if strict {
        super::super::package::STRICT_NS
      } else {
        super::super::package::NS
      };
      changes.insert(
        path.clone(),
        format!("<worksheet xmlns=\"{ns}\"><sheetData/></worksheet>").into_bytes(),
      );
    }
    for link in revision
      .opened
      .inspection
      .links
      .get("")
      .into_iter()
      .flat_map(|m| m.values())
    {
      if link.kind == "extended-properties" {
        edit_part(zip, link.target.as_deref().ok_or(InvalidPackage)?, changes, |root| {
          self.titles(plan, root)
        })?;
      }
    }
    Ok(())
  }

  /// Excel lists tab titles and then (optionally) named ranges in a
  /// single vector. Only touch a group whose bounds match the source.
  fn titles(&self, plan: &Plan<'_>, root: &mut El) -> Result<()> {
    use super::package_edit::set_text;
    let Some(titles) = root.child_mut(Local("TitlesOfParts")) else {
      return Ok(());
    };
    let list = titles.child_mut(Local("vector")).ok_or_else(|| plan.unsafe_part())?;
    if list.elements().next().is_none() {
      return Ok(());
    }
    let mut at = 0;
    for node in std::mem::take(&mut list.children) {
      let Node::El(mut el) = node else {
        list.push(node);
        continue;
      };
      let old = at;
      at += 1;
      if el.local() != "lpstr" {
        return Err(plan.unsafe_part());
      }
      if old < self.order.len() {
        if el.text() != self.order[old] {
          return Err(plan.unsafe_part());
        }
        if old >= plan.after.sheets.len() {
          continue;
        }
        set_text(&mut el, plan.after.sheets[old].name.clone())?;
        if self.added.is_some() && at == self.order.len() {
          let mut extra = el.clone();
          set_text(&mut extra, plan.after.sheets[at].name.clone())?;
          list.push(el);
          list.push(extra);
          continue;
        }
      } else if let Some((sheet, name)) = el.text().rsplit_once('!') {
        let host = gridcraft_engine::core::unquote_sheet(sheet);
        if formula::same_name(&host, plan.target()) {
          let di = self.dest[plan.index].ok_or_else(|| plan.unsafe_part())?;
          let name = format!(
            "{}!{name}",
            gridcraft_engine::core::quote_sheet(&plan.after.sheets[di].name)
          );
          set_text(&mut el, name)?;
        }
      }
      list.push(el);
    }
    if at < self.order.len() || list.attr_u32("size") != Some(at as u32) {
      return Err(plan.unsafe_part());
    }
    list.set_attr("size", at - self.order.len() + plan.after.sheets.len());
    let count = root
      .child_mut(Local("HeadingPairs"))
      .and_then(|h| h.child_mut(Local("vector")))
      .and_then(|v| v.elements_mut().nth(1))
      .and_then(|n| n.child_mut(Local("i4")))
      .ok_or_else(|| plan.unsafe_part())?;
    if count.text().parse::<usize>().ok() != Some(self.order.len()) {
      return Err(plan.unsafe_part());
    }
    set_text(count, plan.after.sheets.len().to_string())
  }
}
