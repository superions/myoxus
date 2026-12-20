// SPDX-License-Identifier: AGPL-3.0-or-later

//! Relationship ownership comes from the admitted OPC graph. A table may
//! have any package path and a drawing can hold links into another sheet.
use super::super::{PackageArchive, detach_string, metadata, part, xml_options};
use super::{
  Action, Expr, InvalidOutput, InvalidPackage, LimitExceeded, Plan, Result, Revision, SheetSel, broken, formula,
};
use craft_xml::{El, Event, Local, Node};
use std::collections::{HashMap, HashSet};

pub(super) type Changes = HashMap<String, Vec<u8>>;

/// Preserve XML declarations, comments and processing instructions. An
/// unaffected part always keeps its original compressed bytes.
pub(super) fn edit_part(
  zip: &mut PackageArchive<'_>,
  path: &str,
  changes: &mut Changes,
  apply: impl FnOnce(&mut El) -> Result<()>,
) -> Result<()> {
  let bytes = match changes.get(path) {
    Some(existing) => existing.clone(),
    None => part(zip, path)?,
  };
  let opts = craft_xml::Options {
    comments: true,
    pis: true,
    cdata: true,
    drop_blank_text: false,
    ..xml_options()
  };
  let mut root = opts.parse(&bytes).map_err(|_| InvalidPackage)?;
  let original = root.to_xml();
  apply(&mut root)?;
  let xml = root.to_xml();
  if xml == original {
    return Ok(());
  }
  if xml.len() as u64 > gridcraft_xlsx::MAX_PART {
    return Err(LimitExceeded.into());
  }
  if opts.parse(xml.as_bytes()).map_err(|_| InvalidOutput)? != root {
    return Err(InvalidOutput.into());
  }
  let mut ev = opts.events(&bytes);
  let mut start = None;
  let mut end = 0;
  while let Some(event) = ev.next().map_err(|_| InvalidPackage)? {
    match event {
      Event::Start { .. } => {
        start.get_or_insert(ev.span().start);
      }
      Event::End { .. } => end = ev.span().end,
      _ => (),
    }
  }
  let output = [&bytes[..start.ok_or(InvalidPackage)?], xml.as_bytes(), &bytes[end..]].concat();
  changes.insert(path.into(), output);
  Ok(())
}

pub(super) fn set_text(el: &mut El, text: String) -> Result<()> {
  if !matches!(el.children.as_slice(), [Node::Text(_)] | [Node::CData(_)]) {
    return Err(InvalidPackage.into());
  }
  el.children = vec![Node::Text(text)];
  Ok(())
}

impl Plan<'_> {
  pub(super) fn rewrite(
    &mut self,
    revision: &Revision<'_>,
    zip: &mut PackageArchive<'_>,
  ) -> Result<(Changes, Option<String>)> {
    let graph = &revision.opened.inspection;
    let mut changes = Changes::new();
    let mut detached = false;
    let mut tables = HashSet::new();
    let main = "xl/workbook.xml";
    for link in graph.links.get(main).into_iter().flat_map(|m| m.values()) {
      if !matches!(
        link.kind.as_str(),
        "worksheet" | "styles" | "theme" | "sharedStrings" | "calcChain" | "sheetMetadata" | "printerSettings"
      ) {
        return Err(self.unsafe_part());
      }
    }
    edit_part(zip, main, &mut changes, |root| {
      if let Action::Tabs(t) = &self.action {
        t.workbook(self, root)?;
      }
      self.names(root)
    })?;
    if let Action::Tabs(t) = &self.action {
      t.parts(self, revision, zip, &mut changes)?;
    }
    for (si, path) in graph.worksheets.iter().enumerate() {
      if self.destination(si).is_none() {
        if graph.links.contains_key(path) {
          return Err(self.unsafe_part());
        }
        detached = graph.strings.is_some();
        continue;
      }
      let mut count = 0;
      for link in graph.links.get(path).into_iter().flat_map(|m| m.values()) {
        match link.kind.as_str() {
          "table" => {
            let name = link.target.as_deref().ok_or(InvalidPackage)?;
            if !tables.insert(name) || graph.links.contains_key(name) {
              return Err(self.unsafe_part());
            }
            edit_part(zip, name, &mut changes, |root| self.table(si, root))?;
            count += 1;
          }
          "printerSettings" | "image" => (),
          "hyperlink" if link.target.is_none() => (),
          // A linked control has multiple owners (VML, drawing, control
          // properties). Never shift only its displayed cell or formula.
          "drawing" => {
            let drawing = link.target.as_deref().ok_or(InvalidPackage)?;
            let raw = part(zip, drawing)?;
            let tree = xml_options().parse(&raw).map_err(|_| InvalidPackage)?;
            self.check_drawing(si, &tree)?;
            for target in graph.links.get(drawing).into_iter().flat_map(|m| m.values()) {
              match target.kind.as_str() {
                "image" => (),
                "chart" => {
                  let path = target.target.as_deref().ok_or(InvalidPackage)?;
                  let raw = part(zip, path)?;
                  let chart = xml_options().parse(&raw).map_err(|_| InvalidPackage)?;
                  for node in chart.descendants() {
                    if matches!(node.local(), "externalData" | "extLst" | "pivotSource")
                      || (node.local() == "f" && !self.independent_series(&node.text()))
                    {
                      return Err(self.unsafe_part());
                    }
                  }
                }
                _ => return Err(self.unsafe_part()),
              }
            }
          }
          _ => return Err(self.unsafe_part()),
        }
      }
      if count != self.before.sheets[si].tables.len() {
        return Err(self.unsafe_part());
      }
      edit_part(zip, path, &mut changes, |root| self.worksheet(si, root, &mut detached))?;
    }
    if detached {
      let path = graph.strings.as_ref().ok_or(InvalidPackage)?;
      if let Some(data) = detach_string(part(zip, path)?)? {
        changes.insert(path.clone(), data);
      }
    }
    let mut removed_chain = None;
    if !changes.is_empty()
      && let Some((id, path)) = &graph.chain
    {
      metadata::remove_relationship(zip, &mut changes, id, path)?;
      removed_chain = Some(path.clone());
    }
    Ok((changes, removed_chain))
  }

  /// Leave drawings byte-identical only if neither their physical
  /// anchors nor the chart series and their caches need to move.
  fn check_drawing(&self, si: usize, tree: &El) -> Result<()> {
    for anchor in tree.elements() {
      if !matches!(anchor.local(), "twoCellAnchor" | "oneCellAnchor" | "absoluteAnchor")
        || (anchor.child(Local("pic")).is_none() && anchor.find(Local("chart")).is_none())
        || anchor
          .descendants()
          .any(|e| matches!(e.local(), "hlinkClick" | "hlinkHover" | "f" | "extLst" | "sp" | "cxnSp"))
      {
        return Err(self.unsafe_part());
      }
      if let Some(shift) = self.shift(si)
        && anchor.local() != "absoluteAnchor"
      {
        let axis = match shift.lines.axis {
          super::LineAxis::Rows => "row",
          super::LineAxis::Columns => "col",
        };
        for marker in ["from", "to"] {
          if marker == "to" && anchor.local() == "oneCellAnchor" {
            continue;
          }
          let n = anchor
            .child(Local(marker))
            .and_then(|e| e.child_text(Local(axis)))
            .and_then(|s| s.parse::<u32>().ok())
            .ok_or(InvalidPackage)?;
          if n >= shift.lines.at {
            return Err(self.unsafe_part());
          }
        }
      }
    }
    Ok(())
  }

  fn independent_series(&self, text: &str) -> bool {
    let Ok(Expr::Ref(r)) = formula::parse(text.trim_start_matches('=')) else {
      return false;
    };
    let Some(name) = r.sheet_name() else { return false };
    let Some(index) = self.before.sheet_index(name) else {
      return false;
    };
    if self.shift(index).is_some_and(|s| s.line(r.range().end) >= s.lines.at) {
      return false;
    }
    self.dirty.is_empty()
      && self
        .destination(index)
        .is_some_and(|di| self.before.sheets[index].charts == self.after.sheets[di].charts)
  }

  /// Formula text outside a cell may use a different file dialect. Refuse
  /// changes that cannot be represented directly by GridCraft's A1 printer.
  pub(super) fn reference(&self, text: &str, scope: Option<usize>) -> Result<Option<(String, usize)>> {
    let expr = formula::parse_name(text.trim_start_matches('=')).map_err(|_| self.unsafe_part())?;
    let mut unsafe_ref = self.unresolved(&expr);
    expr.walk(&mut |n| match n {
      Expr::Ref(r) => {
        unsafe_ref |= matches!(r.sheet, SheetSel::Span(..))
          || (scope.is_none() && matches!(r.sheet, SheetSel::Current))
          || r.sheet_name().is_some_and(|s| self.ambiguous(s))
      }
      Expr::Call(n, _) => unsafe_ref |= n == "INDIRECT",
      _ => (),
    });
    if unsafe_ref {
      return Err(self.unsafe_part());
    }
    let host = scope.map(|i| self.before.sheets[i].name.as_str()).unwrap_or("[]");
    let rewrite = match &self.action {
      Action::Lines(s) => formula::adjust::adjust_if_changed(&expr, host, self.target(), &s.edit),
      Action::Tabs(t) => t.adjust(self, &expr),
    };
    let Some(next) = rewrite else {
      return Ok(None);
    };
    if text.contains("_xlfn.") || text.contains("_xlws.") || text.contains("_xlpm.") {
      return Err(self.unsafe_part());
    }
    let prefix = if text.starts_with('=') { "=" } else { "" };
    Ok(Some((
      format!("{prefix}{}", formula::print(&next)),
      broken(&next).saturating_sub(broken(&expr)),
    )))
  }

  fn names(&mut self, root: &mut El) -> Result<()> {
    for el in root.elements_mut() {
      match el.local() {
        "definedNames" => {
          for node in std::mem::take(&mut el.children) {
            let Node::El(mut name) = node else {
              el.push(node);
              continue;
            };
            let mut impacted = false;
            if name.local() != "definedName" {
              return Err(self.unsafe_part());
            }
            let scope = if name.has_attr("localSheetId") {
              let index = name.attr_u32("localSheetId").ok_or(InvalidPackage)? as usize;
              if index >= self.before.sheets.len() {
                return Err(InvalidPackage.into());
              }
              Some(index)
            } else {
              None
            };
            if let Some(si) = scope {
              let Some(di) = self.destination(si) else {
                self.impact.names += 1;
                self.note(si, name.attr("name").ok_or(InvalidPackage)?);
                continue;
              };
              if si != di {
                name.set_attr("localSheetId", di);
                impacted = true;
              }
            }
            if let Some((text, broken)) = self.reference(&name.text(), scope)? {
              if broken != 0 && name.attr("name").is_some_and(|n| n.starts_with("_xlnm.")) {
                return Err(self.unsafe_part());
              }
              impacted = true;
              self.impact.broken += broken;
              set_text(&mut name, text)?;
            }
            if impacted {
              self.impact.names += 1;
              self.note(scope.unwrap_or(self.index), name.attr("name").ok_or(InvalidPackage)?);
            }
            el.push(name);
          }
        }
        "fileVersion" | "workbookPr" | "bookViews" | "sheets" | "calcPr" | "workbookProtection" | "fileSharing"
        | "revisionPtr" | "webPublishing" => (),
        "AlternateContent" | "extLst"
          if el.descendants().all(|e| {
            matches!(
              e.local(),
              "AlternateContent" | "Choice" | "absPath" | "extLst" | "ext" | "workbookPr" | "calcFeatures" | "feature"
            )
          }) =>
        {
          ()
        }
        _ => return Err(self.unsafe_part()),
      }
    }
    Ok(())
  }

  fn table(&self, si: usize, root: &mut El) -> Result<()> {
    let name = root.attr("displayName").ok_or(InvalidPackage)?;
    let sh = &self.before.sheets[si];
    let table = sh.tables.iter().find(|t| t.name == name).ok_or(InvalidPackage)?;
    if table.connection_id.is_some()
      || table.table_type.as_ref().is_some_and(|s| s != "worksheet")
      || root.local() != "table"
    {
      return Err(self.unsafe_part());
    }
    for node in root.descendants() {
      match node.local() {
        "table" | "autoFilter" | "tableColumns" | "tableColumn" | "tableStyleInfo" | "filterColumn" | "filters"
        | "filter" | "customFilters" | "customFilter" | "dateGroupItem" => (),
        "calculatedColumnFormula" | "totalsRowFormula" if self.reference(&node.text(), Some(si))?.is_none() => (),
        _ => return Err(self.unsafe_part()),
      }
    }
    if let Some(shift) = self.shift(si) {
      self.map_attr(shift, root, "ref", false)?;
      if let Some(filter) = root.child_mut(Local("autoFilter")) {
        self.map_filter(shift, filter)?;
      }
    }
    Ok(())
  }
}
