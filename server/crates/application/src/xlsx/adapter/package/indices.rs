// SPDX-License-Identifier: AGPL-3.0-or-later

//! An index belongs to the table selected by a workbook relationship. Declared
//! counts and similarly named parts elsewhere in the ZIP cannot satisfy a use.
use super::{El, Graph, HashMap, InvalidPackage, Local, MAIN, Result, TYPES};

#[derive(Default)]
pub(super) struct Indices {
  tables: HashMap<String, Tables>,
  required: Tables,
}

#[derive(Default)]
struct Tables {
  formats: usize,
  differential: usize,
  strings: usize,
  cells: usize,
  values: usize,
}

fn count(root: &El, list: &str, item: &str) -> usize {
  root.child(Local(list)).map_or(0, |e| e.children(Local(item)).count())
}

fn require(el: &El, key: &str, needed: &mut usize) -> Result<()> {
  if el.attr(key).is_some() {
    let n = el.attr_u32(key).ok_or(InvalidPackage)? as usize;
    *needed = (*needed).max(n.checked_add(1).ok_or(InvalidPackage)?);
  }
  Ok(())
}

impl Indices {
  pub(super) fn record(&mut self, path: &str, root: &El) -> Result<()> {
    match root.local() {
      "worksheet" => {
        for el in root.descendants() {
          match el.local() {
            "c" => {
              require(el, "s", &mut self.required.formats)?;
              // Metadata is one-based. Zero means no metadata.
              for (key, needed) in [("cm", &mut self.required.cells), ("vm", &mut self.required.values)] {
                if el.attr(key).is_some() {
                  *needed = (*needed).max(el.attr_u32(key).ok_or(InvalidPackage)? as usize);
                }
              }
            }
            "row" => require(el, "s", &mut self.required.formats)?,
            "col" => require(el, "style", &mut self.required.formats)?,
            "cfRule" => require(el, "dxfId", &mut self.required.differential)?,
            _ => (),
          }
        }
      }
      "styleSheet" => {
        let fonts = count(root, "fonts", "font");
        let fills = count(root, "fills", "fill");
        let borders = count(root, "borders", "border");
        let bases = count(root, "cellStyleXfs", "xf");
        for group in ["cellStyleXfs", "cellXfs", "cellStyles"] {
          if let Some(list) = root.child(Local(group)) {
            for item in list.elements() {
              for (key, limit) in [
                ("fontId", fonts),
                ("fillId", fills),
                ("borderId", borders),
                ("xfId", bases),
              ] {
                let mut n = 0;
                require(item, key, &mut n)?;
                if n > limit {
                  return Err(InvalidPackage);
                }
              }
            }
          }
        }
        let table = self.tables.entry(path.into()).or_default();
        table.formats = count(root, "cellXfs", "xf");
        table.differential = count(root, "dxfs", "dxf");
      }
      "sst" => self.tables.entry(path.into()).or_default().strings = root.children(Local("si")).count(),
      "metadata" => {
        let table = self.tables.entry(path.into()).or_default();
        table.cells = count(root, "cellMetadata", "bk");
        table.values = count(root, "valueMetadata", "bk");
      }
      _ => (),
    }
    Ok(())
  }

  pub(super) fn validate(&self, graph: &Graph, sizes: &HashMap<String, u64>) -> Result<Option<String>> {
    if graph.overrides.keys().any(|name| !sizes.contains_key(name))
      || sizes.keys().any(|name| name != TYPES && graph.mime(name).is_none())
    {
      return Err(InvalidPackage);
    }
    for link in graph.links.values().flat_map(|group| group.values()) {
      let Some(target) = &link.target else { continue };
      let mime = graph.mime(target).ok_or(InvalidPackage)?;
      let root = graph.roots.get(target).map(String::as_str);
      let (expected, content_type) = match link.kind.as_str() {
        "table" => (
          "table",
          "application/vnd.openxmlformats-officedocument.spreadsheetml.table+xml",
        ),
        "drawing" => ("wsDr", "application/vnd.openxmlformats-officedocument.drawing+xml"),
        "chart" => (
          "chartSpace",
          "application/vnd.openxmlformats-officedocument.drawingml.chart+xml",
        ),
        "comments" => (
          "comments",
          "application/vnd.openxmlformats-officedocument.spreadsheetml.comments+xml",
        ),
        "image" if !mime.starts_with("image/") => return Err(InvalidPackage),
        _ => continue,
      };
      if root != Some(expected) || mime != content_type {
        return Err(InvalidPackage);
      }
    }
    let links = graph.links.get(MAIN).ok_or(InvalidPackage)?;
    let mut strings = None;
    for (kind, root, needed) in [
      (
        "styles",
        "styleSheet",
        self.required.formats > 0 || self.required.differential > 0,
      ),
      ("sharedStrings", "sst", !graph.string_uses.is_empty()),
      (
        "sheetMetadata",
        "metadata",
        self.required.cells > 0 || self.required.values > 0,
      ),
    ] {
      let mut matches = links.values().filter(|l| l.kind == kind);
      let Some(link) = matches.next() else {
        if needed {
          return Err(InvalidPackage);
        }
        continue;
      };
      let name = link.target.as_ref().ok_or(InvalidPackage)?;
      let mime = format!("application/vnd.openxmlformats-officedocument.spreadsheetml.{kind}+xml");
      if matches.next().is_some()
        || graph.roots.get(name).map(String::as_str) != Some(root)
        || graph.mime(name) != Some(&mime)
      {
        return Err(InvalidPackage);
      }
      let table = self.tables.get(name).ok_or(InvalidPackage)?;
      match kind {
        "sharedStrings" => {
          if graph.string_uses.keys().any(|&i| i >= table.strings) {
            return Err(InvalidPackage);
          }
          strings = Some(name.clone());
        }
        "styles" if self.required.formats > table.formats || self.required.differential > table.differential => {
          return Err(InvalidPackage);
        }
        "sheetMetadata" if self.required.cells > table.cells || self.required.values > table.values => {
          return Err(InvalidPackage);
        }
        _ => (),
      }
    }
    Ok(strings)
  }
}
