// SPDX-License-Identifier: AGPL-3.0-or-later

//! Inspect the original OPC graph before allowing the tolerant Office reader to see it.
use std::collections::{HashMap, HashSet};

use craft_xml::{El, Local};
use craft_zip::{Budget, preflight};
use gridcraft_engine::core::{CellRef, MAX_COLS, MAX_ROWS, RangeRef};
use myoxus_workspace_import::{ArchiveError, ArchiveLimits, open_inspected_zip};

mod indices;
use super::super::{MAX_XLSX_BYTES, WorkbookError, WorkbookError::*};

const LIMITS: ArchiveLimits = ArchiveLimits {
  max_entries: gridcraft_xlsx::MAX_ENTRIES,
  max_entry_bytes: gridcraft_xlsx::MAX_PART,
  max_expanded_bytes: gridcraft_xlsx::MAX_TOTAL,
  max_compression_ratio: 100,
  max_path_bytes: 512,
};
const MAIN: &str = "xl/workbook.xml";
const TYPES: &str = "[Content_Types].xml";
const WORKBOOK_TYPE: &str = "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet.main+xml";
pub(super) const SHEET_TYPE: &str = "application/vnd.openxmlformats-officedocument.spreadsheetml.worksheet+xml";
pub(super) const NS: &str = "http://schemas.openxmlformats.org/spreadsheetml/2006/main";
pub(super) const STRICT_NS: &str = "http://purl.oclc.org/ooxml/spreadsheetml/main";

type Result<T> = std::result::Result<T, WorkbookError>;

#[derive(Default)]
pub(super) struct Inspection {
  pub sheets: Vec<String>,
  /// Keep validated relationship ownership only for revision writers.
  pub links: HashMap<String, HashMap<String, Link>>,
  pub worksheets: Vec<String>,
  pub strings: Option<String>,
  pub styles: Option<String>,
  pub metadata: Option<String>,
  pub chain: Option<(String, String)>,
  pub signed: bool,
  pub external: usize,
  pub embedded: bool,
  pub unsupported: bool,
  pub omit_drawings: bool,
  pub omit_previews: HashSet<String>,
}

pub(super) struct Link {
  pub kind: String,
  pub target: Option<String>,
}

#[derive(Default)]
struct Graph {
  inspection: Inspection,
  indices: Option<indices::Indices>,
  overrides: HashMap<String, String>,
  defaults: HashMap<String, String>,
  links: HashMap<String, HashMap<String, Link>>,
  references: HashMap<String, HashMap<String, u64>>,
  roots: HashMap<String, String>,
  default_hidden: HashSet<String>,
  sheets: Vec<(String, String)>,
  shared_strings: Vec<u64>,
  string_uses: HashMap<usize, u64>,
  nodes: usize,
  cells: usize,
  work: u64,
  link_bytes: u64,
}

fn path_safe(path: &str) -> bool {
  !path.contains(['\\', ':', '#', '?', '%']) && !path.chars().any(char::is_control)
}

fn reject_macros(value: &str) -> Result<()> {
  let lower = value.to_ascii_lowercase();
  if ["vbaproject", "vbadata", "macroenabled", "macrosheet", "intlmacrosheet"]
    .iter()
    .any(|token| lower.contains(token))
  {
    return Err(Macros);
  }
  Ok(())
}

fn source_part(path: &str) -> Result<String> {
  if path == "_rels/.rels" {
    return Ok(String::new());
  }
  let (dir, filename) = path
    .strip_suffix(".rels")
    .and_then(|p| p.rsplit_once("_rels/"))
    .ok_or(InvalidPackage)?;
  if (!dir.is_empty() && !dir.ends_with('/')) || filename.contains('/') || filename.is_empty() {
    return Err(InvalidPackage);
  }
  Ok(format!("{dir}{filename}"))
}

/// Resolve only inside the package. External targets never enter the resolver.
fn resolve(source: &str, target: &str) -> Result<String> {
  if !path_safe(target) || target.len() > LIMITS.max_path_bytes {
    return Err(InvalidPackage);
  }
  let mut segments: Vec<_> = source.split('/').collect();
  segments.pop();
  if target.starts_with('/') {
    segments.clear();
  }
  for segment in target.strip_prefix('/').unwrap_or(target).split('/') {
    match segment {
      "" => return Err(InvalidPackage),
      "." => (),
      ".." => {
        segments.pop().ok_or(InvalidPackage)?;
      }
      name => segments.push(name),
    }
  }
  Ok(segments.join("/"))
}

fn required<'a>(el: &'a El, key: &str) -> Result<&'a str> {
  el.attr(key).filter(|s| !s.is_empty()).ok_or(InvalidPackage)
}

pub(super) fn namespace(root: &El) -> Option<&str> {
  match root.name.split_once(':') {
    Some((prefix, _)) => root.attr(&format!("xmlns:{prefix}")),
    None => root.attr("xmlns"),
  }
}

impl Graph {
  fn types(&mut self, root: &El) -> Result<()> {
    if root.local() != "Types"
      || namespace(root) != Some("http://schemas.openxmlformats.org/package/2006/content-types")
    {
      return Err(WrongFormat);
    }
    for el in root.elements() {
      let mime = required(el, "ContentType")?;
      self.classify(mime)?;
      let previous = match el.local() {
        "Override" => {
          let path = required(el, "PartName")?.strip_prefix('/').ok_or(InvalidPackage)?;
          self.overrides.insert(path.into(), mime.into())
        }
        "Default" => self
          .defaults
          .insert(required(el, "Extension")?.to_ascii_lowercase(), mime.into()),
        _ => return Err(InvalidPackage),
      };
      if previous.is_some() {
        return Err(InvalidPackage);
      }
    }
    if self.mime(MAIN) != Some(WORKBOOK_TYPE) {
      return Err(WrongFormat);
    }
    Ok(())
  }

  fn mime(&self, path: &str) -> Option<&str> {
    self
      .overrides
      .get(path)
      .or_else(|| self.defaults.get(&path.rsplit_once('.')?.1.to_ascii_lowercase()))
      .map(String::as_str)
  }

  fn classify(&mut self, value: &str) -> Result<()> {
    reject_macros(value)?;
    let value = value.to_ascii_lowercase();
    self.inspection.signed |= value.contains("digital-signature") || value.starts_with("_xmlsignatures/");
    self.inspection.embedded |= ["activex", "oleobject", "embeddings/", "webextension", "ctrlprop"]
      .iter()
      .any(|s| value.contains(s));
    self.inspection.unsupported |= ["richdata", "slicer", "chartsheet", "powerquery"]
      .iter()
      .any(|s| value.contains(s));
    Ok(())
  }

  fn relationships(&mut self, path: &str, root: &El) -> Result<()> {
    if root.local() != "Relationships"
      || namespace(root) != Some("http://schemas.openxmlformats.org/package/2006/relationships")
    {
      return Err(InvalidPackage);
    }
    let source = source_part(path)?;
    let mut links = HashMap::new();
    for el in root.elements() {
      if el.local() != "Relationship" || links.len() >= 4096 {
        return Err(InvalidPackage);
      }
      let ty = required(el, "Type")?;
      self.classify(ty)?;
      let kind = ty.rsplit_once('/').ok_or(InvalidPackage)?.1;
      let target = required(el, "Target")?;
      let target = match el.attr("TargetMode") {
        Some("External") => {
          if matches!(
            kind,
            "officeDocument" | "worksheet" | "chartsheet" | "styles" | "sharedStrings"
          ) {
            return Err(InvalidPackage);
          }
          self.inspection.external += 1;
          None
        }
        None | Some("Internal") => Some(resolve(&source, target)?),
        _ => return Err(InvalidPackage),
      };
      if links
        .insert(
          required(el, "Id")?.to_owned(),
          Link {
            kind: kind.into(),
            target,
          },
        )
        .is_some()
      {
        return Err(InvalidPackage);
      }
    }
    self.links.insert(source, links);
    Ok(())
  }

  fn workbook(&mut self, root: &El) -> Result<()> {
    if root.local() != "workbook" || !matches!(namespace(root), Some(NS | STRICT_NS)) {
      return Err(WrongFormat);
    }
    let mut ids = HashSet::new();
    let mut names = HashSet::new();
    for sheet in root
      .child(Local("sheets"))
      .ok_or(InvalidPackage)?
      .children(Local("sheet"))
    {
      let id = sheet.attr_local("id").ok_or(InvalidPackage)?;
      let name = required(sheet, "name")?;
      if !names.insert(name.to_lowercase())
        || !ids.insert(sheet.attr_u32("sheetId").filter(|i| *i > 0).ok_or(InvalidPackage)?)
        || !matches!(sheet.attr("state"), None | Some("visible" | "hidden" | "veryHidden"))
      {
        return Err(InvalidPackage);
      }
      self.sheets.push((id.into(), name.into()));
      if self.sheets.len() > 256 {
        return Err(LimitExceeded);
      }
    }
    Ok(())
  }

  fn worksheet(&mut self, root: &El) -> Result<()> {
    if !matches!(namespace(root), Some(NS | STRICT_NS)) || root.child(Local("sheetData")).is_none() {
      return Err(InvalidPackage);
    }
    let mut cells = HashSet::new();
    for el in root.descendants() {
      match el.local() {
        "row" if el.attr("r").is_some() && !matches!(el.attr_u32("r"), Some(1..=MAX_ROWS)) => {
          return Err(InvalidPackage);
        }
        "c" => {
          self.cells += 1;
          if self.cells > 250_000 {
            return Err(LimitExceeded);
          }
          if let Some(address) = el.attr("r")
            && !cells.insert(CellRef::parse(address).ok_or(InvalidPackage)?)
          {
            return Err(InvalidPackage);
          }
          if el.attr("t") == Some("s") {
            let index = el
              .child_text(Local("v"))
              .and_then(|v| v.parse::<usize>().ok())
              .ok_or(InvalidPackage)?;
            *self.string_uses.entry(index).or_default() += 1;
          }
        }
        "col" if el.attr("min").is_some() => {
          let start = el.attr_u32("min").ok_or(InvalidPackage)?;
          let end = el.attr_u32("max").ok_or(InvalidPackage)?;
          if start == 0 || start > end || end > MAX_COLS {
            return Err(InvalidPackage);
          }
          self.work += u64::from(end - start + 1);
        }
        "dimension" | "mergeCell" | "hyperlink" | "f" if el.attr("ref").is_some() => {
          let range = RangeRef::parse(required(el, "ref")?).ok_or(InvalidPackage)?;
          // A dimension describes sparse bounds. Only operations expanding an area pay for its cells.
          if matches!(el.local(), "hyperlink" | "f") {
            self.work += range.count();
            if el.local() == "hyperlink" {
              // GridCraft may duplicate an 8 KiB target over every cell in a link range.
              self.link_bytes += range.count() * 8192;
              if self.link_bytes > LIMITS.max_expanded_bytes {
                return Err(LimitExceeded);
              }
            }
          }
        }
        _ => (),
      }
      if self.work > 2_000_000 {
        return Err(LimitExceeded);
      }
    }
    Ok(())
  }

  fn xml(&mut self, path: &str, bytes: &[u8]) -> Result<()> {
    let root = xml_options().parse(bytes).map_err(|e| match e {
      craft_xml::Error::TooLarge(_)
      | craft_xml::Error::TooDeep(_)
      | craft_xml::Error::TooManyNodes(_)
      | craft_xml::Error::TooManyElements(_)
      | craft_xml::Error::TooManyAttrs(_)
      | craft_xml::Error::TooManyAttrsTotal(_) => LimitExceeded,
      _ => InvalidPackage,
    })?;
    self.nodes += root.node_count();
    if self.nodes > 2_000_000 {
      return Err(LimitExceeded);
    }
    for el in std::iter::once(&root).chain(root.descendants()) {
      if el.name.len() > 512
        || el.attrs.iter().any(|(k, v)| k.len() > 512 || v.len() > 131_072)
        || el.text().len() > 131_072
      {
        return Err(LimitExceeded);
      }
      if matches!(el.local(), "f" | "formula" | "definedName") && el.text().len() > 32_768 {
        return Err(LimitExceeded);
      }
      for (attr, id) in &el.attrs {
        if matches!(attr.as_str(), "r:id" | "r:embed" | "r:link") {
          *self
            .references
            .entry(path.into())
            .or_default()
            .entry(id.clone())
            .or_default() += 1;
        }
      }
      // A flat image model cannot recover crop bounds or drawing visibility.
      if el.local() == "srcRect" || (el.local() == "cNvPr" && el.attr_bool("hidden") == Some(true)) {
        self.inspection.omit_drawings = true;
      }
      if el.local() == "sheetFormatPr" && el.attr_bool("zeroHeight") == Some(true) {
        self.default_hidden.insert(path.into());
      }
      if matches!(
        el.local(),
        "externalReferences" | "connections" | "queryTable" | "ddeLink"
      ) {
        self.inspection.external += 1;
      }
    }
    if let Some(indices) = &mut self.indices {
      indices.record(path, &root)?;
    }
    self.roots.insert(path.into(), root.local().into());
    match path {
      TYPES => self.types(&root),
      MAIN => self.workbook(&root),
      _ if path.ends_with(".rels") => self.relationships(path, &root),
      _ if root.local() == "worksheet" => self.worksheet(&root),
      _ if root.local() == "sst" => {
        for item in root.children(Local("si")) {
          let size = item
            .descendants()
            .filter(|e| e.local() == "t")
            .map(|e| e.text().len() as u64)
            .sum::<u64>();
          self.shared_strings.push(size + item.node_count() as u64 * 64);
        }
        Ok(())
      }
      _ => Ok(()),
    }
  }

  fn finish(mut self, sizes: &HashMap<String, u64>) -> Result<Inspection> {
    let mut linked = Budget::new("linked workbook resources", LIMITS.max_expanded_bytes);
    for (index, uses) in &self.string_uses {
      linked
        .charge(
          self
            .shared_strings
            .get(*index)
            .ok_or(InvalidPackage)?
            .saturating_mul(*uses),
        )
        .map_err(|_| LimitExceeded)?;
    }
    for (source, links) in &self.links {
      if !source.is_empty() && !sizes.contains_key(source) {
        return Err(InvalidPackage);
      }
      for (id, link) in links {
        if let Some(target) = &link.target {
          let size = sizes.get(target).ok_or(InvalidPackage)?;
          let uses = self
            .references
            .get(source)
            .and_then(|r| r.get(id))
            .copied()
            .unwrap_or(1);
          linked.charge(size.saturating_mul(uses)).map_err(|_| LimitExceeded)?;
        }
      }
    }
    for (source, refs) in &self.references {
      let links = self.links.get(source).ok_or(InvalidPackage)?;
      if refs.keys().any(|key| !links.contains_key(key)) {
        return Err(InvalidPackage);
      }
    }
    let mut main = self
      .links
      .get("")
      .ok_or(InvalidPackage)?
      .values()
      .filter(|rel| rel.kind == "officeDocument");
    if main.next().and_then(|rel| rel.target.as_deref()) != Some(MAIN) || main.next().is_some() {
      return Err(InvalidPackage);
    }
    let links = self.links.get(MAIN).ok_or(InvalidPackage)?;
    if let Some(indices) = &self.indices {
      self.inspection.strings = indices.validate(&self, sizes)?;
      for (id, link) in links.iter().filter(|(_, l)| l.kind == "calcChain") {
        let path = link.target.as_deref().ok_or(InvalidPackage)?;
        if self.inspection.chain.is_some()
          || self.mime(path) != Some("application/vnd.openxmlformats-officedocument.spreadsheetml.calcChain+xml")
          || self.links.contains_key(path)
          || self.references.get(MAIN).is_some_and(|refs| refs.contains_key(id))
        {
          return Err(InvalidPackage);
        }
        self.inspection.chain = Some((id.clone(), path.to_owned()));
      }
      self.inspection.styles = links
        .values()
        .find(|l| l.kind == "styles")
        .and_then(|l| l.target.clone());
      self.inspection.metadata = links
        .values()
        .find(|l| l.kind == "sheetMetadata")
        .and_then(|l| l.target.clone());
    }
    let mut targets = HashSet::new();
    for (id, name) in &self.sheets {
      let link = links.get(id).ok_or(InvalidPackage)?;
      let target = link.target.as_ref().ok_or(InvalidPackage)?;
      if !targets.insert(target) || self.roots.get(target) != Some(&link.kind) {
        return Err(InvalidPackage);
      }
      if self.default_hidden.contains(target) {
        self.inspection.omit_previews.insert(name.clone());
      }
      match link.kind.as_str() {
        "worksheet" if self.mime(target) == Some(SHEET_TYPE) => {
          self.inspection.sheets.push(name.clone());
          self.inspection.worksheets.push(target.clone());
        }
        "chartsheet" => self.inspection.unsupported = true,
        _ => return Err(InvalidPackage),
      }
    }
    if self.inspection.sheets.is_empty() {
      return Err(InvalidPackage);
    }
    if self.indices.is_some() {
      self.inspection.links = self.links;
    }
    Ok(self.inspection)
  }
}

pub(super) fn xml_options() -> craft_xml::Options<'static> {
  craft_xml::Options {
    doctype: craft_xml::Doctype::Reject,
    limits: gridcraft_xlsx::XML_LIMITS,
    ..craft_xml::Options::default().strict()
  }
}

pub(super) fn inspect(bytes: &[u8]) -> Result<Inspection> {
  inspect_parts(bytes, None)
}

/// Immutable originals remain readable when a damaged index prevents safe editing.
/// Editing checks the actual referenced tables and inventories each inflated part.
pub(super) fn inspect_parts(bytes: &[u8], mut inventory: Option<&mut HashMap<String, [u8; 32]>>) -> Result<Inspection> {
  use sha2::{Digest, Sha256};
  if bytes.len() > MAX_XLSX_BYTES {
    return Err(LimitExceeded);
  }
  if bytes.starts_with(&craft_cfb::SIGNATURE) {
    return Err(EncryptedOrBinary);
  }
  if !bytes.starts_with(b"PK\x03\x04") {
    return Err(WrongFormat);
  }
  let directory = preflight::preflight(
    bytes,
    preflight::Limits {
      max_entries: LIMITS.max_entries as u64,
      max_central_directory_bytes: 2 << 20,
      max_name_bytes: LIMITS.max_path_bytes as u16,
    },
  )
  .map_err(|e| match e {
    preflight::Error::MissingEndRecord | preflight::Error::AmbiguousEndRecords | preflight::Error::Invalid(_) => {
      InvalidPackage
    }
    _ => LimitExceeded,
  })?;
  let (mut archive, mut index) = open_inspected_zip(bytes, LIMITS).map_err(|e| match e {
    ArchiveError::Limit(_) => LimitExceeded,
    _ => InvalidPackage,
  })?;
  // ZipArchive indexes by name and can coalesce exact duplicates.
  if directory.entries != index.entries.len() as u64 || archive.has_overlapping_files().map_err(|_| InvalidPackage)? {
    return Err(InvalidPackage);
  }
  let mut graph = Graph {
    indices: inventory.is_some().then(indices::Indices::default),
    ..Graph::default()
  };
  let mut sizes = HashMap::new();
  let mut total = Budget::new("expanded XLSX", LIMITS.max_expanded_bytes);
  index.entries.sort_by_key(|e| e.name != TYPES);
  for entry in index.entries {
    let path = entry.name;
    let name = if entry.directory {
      format!("{path}/")
    } else {
      path.clone()
    };
    let file = archive.by_name(&name).map_err(|_| InvalidPackage)?;
    let start = file.header_start() as usize;
    let header = bytes.get(start..start + 30).ok_or(InvalidPackage)?;
    let len = u16::from_le_bytes([header[26], header[27]]) as usize;
    if !path_safe(&path)
      || file.name_raw() != name.as_bytes()
      || bytes.get(start + 30..start + 30 + len) != Some(name.as_bytes())
    {
      return Err(InvalidPackage);
    }
    if file.encrypted() || header[6] & 1 != 0 {
      return Err(EncryptedOrBinary);
    }
    let data =
      preflight::read_entry(file, entry.size_bytes, LIMITS.max_entry_bytes, &mut total).map_err(|_| InvalidPackage)?;
    if data.len() as u64 != entry.size_bytes || (entry.directory && !data.is_empty()) {
      return Err(InvalidPackage);
    }
    if entry.directory {
      continue;
    }
    graph.classify(&path)?;
    let lower = path.to_ascii_lowercase();
    if lower.ends_with(".xml")
      || lower.ends_with(".rels")
      || lower.ends_with(".vml")
      || graph
        .mime(&path)
        .is_some_and(|m| m.ends_with("+xml") || m.ends_with("/xml"))
    {
      graph.xml(&path, &data)?;
    }
    if let Some(parts) = &mut inventory {
      parts.insert(path.clone(), Sha256::digest(&data).into());
    }
    sizes.insert(path, entry.size_bytes);
  }
  graph.finish(&sizes)
}
