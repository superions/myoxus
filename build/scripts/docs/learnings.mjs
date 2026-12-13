// SPDX-License-Identifier: AGPL-3.0-or-later
import { lstatSync, readdirSync, readFileSync, writeFileSync } from "node:fs";
import { join, posix, resolve } from "node:path";

const repo = resolve(import.meta.dirname, "../../..");
const domains = ["server", "frontend", "editor", "engineering"];
const priorities = ["Critical", "High", "Normal"];
const stat = (path) => lstatSync(path, { throwIfNoEntry: false });

// Inspect each component before descending. realpath on the final file alone
// would already have followed an untrusted parent outside the checkout.
function regularFile(path) {
  let current = repo;
  if (!path || /[\\:\p{Cc}]/u.test(path)) return false;
  const segments = path.split("/");
  for (const [i, part] of segments.entries()) {
    if (["", ".", "..", ".git"].includes(part.toLowerCase())) return false;
    current = join(current, part);
    const info = stat(current);
    if (i === segments.length - 1) return info?.isFile() && info.nlink === 1;
    if (!info?.isDirectory()) return false;
  }
  return false;
}

function read(file) {
  const path = "learnings/" + file;
  if (!regularFile(path)) throw new Error(path + ": expected a regular file");
  return readFileSync(join(repo, path), "utf8");
}

function validDay(day) {
  const time = Date.parse(day);
  return (
    Number.isFinite(time) && new Date(time).toISOString().slice(0, 10) === day
  );
}

// Historical comparisons reuse the grammar without executing code from Git.
export function parseEntry(file, text, pending) {
  const [heading, ...paragraphs] = text.trim().split(/\n\s*\n/);
  const [, id, year, month, dayOfMonth, title] =
    /^\[(LRN-(\d{4})(\d{2})(\d{2})-[\w-]+)\] (.+)$/.exec(heading) ?? [];
  const fail = (reason) => {
    throw Object.assign(
      new Error(`learnings/${file} ${id ?? "invalid heading"}: ${reason}`),
      { id },
    );
  };
  if (!id || !validDay(`${year}-${month}-${dayOfMonth}`))
    fail("expected [LRN-YYYYMMDD-SLUG] and title");
  if (title !== title.trim() || !title.trim() || /[[\]<>`]/.test(title))
    fail("invalid title");
  const metadata = new Map();
  const allowed = pending
    ? ["Areas", "Evidence"]
    : ["Areas", "Evidence", "Relevance", "Reviewed", "Aliases"];
  for (const line of (paragraphs.shift() ?? "").split("\n")) {
    const [, key, value] = /^- \*\*(\w+)\*\* (.+)$/.exec(line) ?? [];
    if (!allowed.includes(key) || metadata.has(key) || !value.trim())
      fail("invalid or repeated metadata field");
    metadata.set(key, value);
  }
  const optional = ["Context", "Cause", "Possible approach"];
  const fields = pending
    ? ["Uncertainty", "Deciding check"]
    : ["Insight", ...optional, "Verification"];
  const body = {};
  for (const key of fields) {
    const paragraph = paragraphs[0] ?? "";
    const prefix = `**${key}** `;
    if (optional.includes(key) && !paragraph.startsWith(prefix)) continue;
    if (
      !paragraph.startsWith(prefix) ||
      !paragraph.slice(prefix.length).trim() ||
      /\n(?:#|- \*\*|\*\*)/.test(paragraph)
    )
      fail("invalid or missing " + key);
    body[key] = paragraph.slice(prefix.length).trim();
    paragraphs.shift();
  }
  if (paragraphs.length) fail("unexpected extra section");
  function list(key) {
    const items = (metadata.get(key) ?? "")
      .split(",")
      .map((item) => item.trim());
    if (items.includes("") || new Set(items).size !== items.length)
      fail("empty or duplicate " + key);
    return items;
  }
  const areas = list("Areas");
  if (areas.some((area) => !/^[\p{L}\d][\p{L}\d ./&+-]*$/u.test(area)))
    fail("invalid area");
  const anchors = new Map();
  const evidence = list("Evidence").map((item) => {
    const [, path, anchor] =
      /^`([^`]+)`(?:#([a-zA-Z][\w-]*))?$/.exec(item) ?? [];
    if (!path || path.startsWith("learnings/"))
      fail("expected repository evidence in backticks");
    if (anchor) {
      if (pending || !/\.(md|rs)$/.test(path))
        fail("anchors require active Markdown or Rust evidence");
      anchors.set(path, anchor);
    }
    return path;
  });
  if (new Set(evidence).size !== evidence.length)
    fail("duplicate evidence path");
  const aliases = metadata.has("Aliases") ? list("Aliases") : [];
  if (aliases.some((alias) => !/^LRN-(?:\d{8}|V\d+)-[\w-]+$/.test(alias)))
    fail("invalid alias");
  const level = metadata.get("Relevance");
  const [, day, revision] =
    /^(\d{4}-\d\d-\d\d) @ ([0-9a-f]{40})$/.exec(metadata.get("Reviewed")) ?? [];
  if (!pending) {
    if (!priorities.includes(level)) fail("invalid Relevance");
    if (!validDay(day) || /^0+$/.test(revision))
      fail("invalid Reviewed date or commit");
  }
  const slug = `${id} ${title}`
    .toLowerCase()
    .replace(/[^\p{L}\p{N}_ -]/gu, "")
    .replaceAll(" ", "-");
  return {
    id,
    title,
    file,
    slug,
    areas,
    evidence,
    anchors,
    aliases,
    level,
    day,
    revision,
    body,
    fail,
  };
}

function render(entries) {
  const topics = new Map();
  for (const entry of entries) {
    for (const area of entry.areas) {
      if (!topics.has(area)) topics.set(area, []);
      topics.get(area).push(entry);
    }
  }
  const lines = [
    "# Engineering learnings",
    "",
    "<!-- Generated by node build/scripts/docs/learnings.mjs --write -->",
    "",
    "These entries record engineering experience. Relevance helps prioritize reading and carries no authority.",
    "Check the context and evidence against the current implementation. See the [editing guide](README.md).",
  ];
  for (const area of [...topics.keys()].sort()) {
    lines.push("", `## ${area}`, "");
    for (const level of priorities) {
      for (const { id, title, file, slug } of topics
        .get(area)
        .filter((item) => item.level === level)
        .sort((a, b) => (a.id < b.id ? 1 : -1))) {
        lines.push(`- **${level}** [${title}](${file}#${slug}) · \`${id}\``);
      }
    }
  }
  return lines.join("\n") + "\n";
}

// Keep the parsed records available for the private job even when a referenced
// file was removed. It can then report both the broken link and Git history.
export function inspectCollection({ write = false } = {}) {
  const root = join(repo, "learnings");
  if (!stat(root)?.isDirectory())
    throw new Error("learnings/: missing private collection");
  if (read(".ignore").trim() !== "/review/")
    throw new Error("learnings/.ignore: isolate /review/");
  const allowed = new Set([
    ...domains,
    "review",
    "README.md",
    "INDEX.md",
    ".ignore",
    "QUESTIONS.md",
  ]);
  for (const name of readdirSync(root)) {
    if (!allowed.has(name))
      throw new Error(
        "learnings/" + name + ": outside active topics and review",
      );
  }
  read("README.md");
  read("QUESTIONS.md");
  const active = [],
    review = [],
    ids = new Map(),
    errors = [];
  for (const domain of [...domains, "review"]) {
    const directory = join(root, domain);
    const pending = domain === "review";
    if (pending && !stat(directory)) continue;
    if (!stat(directory)?.isDirectory())
      throw new Error("learnings/" + domain + ": missing directory");
    const names = readdirSync(directory).sort();
    if (!pending && !names.length)
      throw new Error("learnings/" + domain + ": empty domain");
    for (const name of names) {
      const file = domain + "/" + name;
      if (!/^[\w-]+\.md$/.test(name))
        throw new Error("learnings/" + file + ": unexpected topic file");
      const [header, ...sections] = read(file).split(/^## /m);
      if (!/^# \S[^\n]*$/.test(header.trim()) || !sections.length)
        throw new Error(
          "learnings/" + file + ": expected one title and entries",
        );
      let previous;
      for (const section of sections) {
        const entry = parseEntry(file, section, pending);
        for (const key of [entry.id, ...entry.aliases]) {
          const normalized = key.toLowerCase();
          if (ids.has(normalized))
            entry.fail(`duplicate ${key} also in ${ids.get(normalized)}`);
          ids.set(normalized, file);
        }
        if (!pending && previous) {
          const order =
            priorities.indexOf(entry.level) -
            priorities.indexOf(previous.level);
          if (
            order < 0 ||
            (order === 0 && entry.id.slice(4, 12) > previous.id.slice(4, 12))
          )
            entry.fail("expected priority then newest date first");
        }
        previous = entry;
        for (const path of entry.evidence) {
          if (!regularFile(path))
            errors.push({
              id: entry.id,
              reason: "missing or unsafe evidence",
              detail: file + " -> " + path,
            });
        }
        (pending ? review : active).push(entry);
      }
    }
  }
  const targets = new Set(
    active.flatMap((e) => [e.file, e.file + "#" + e.slug]),
  );
  for (const entry of active) {
    for (const [, link] of Object.values(entry.body)
      .join("\n")
      .matchAll(/\]\(([^)]*)\)/g)) {
      const target = link.startsWith("#")
        ? entry.file + link
        : posix.join(posix.dirname(entry.file), link);
      if (link.startsWith("/") || !targets.has(target))
        entry.fail("invalid active link " + link);
    }
  }
  const index = render(active);
  const path = join(root, "INDEX.md");
  if (write && !errors.length) {
    if (stat(path) && !regularFile("learnings/INDEX.md"))
      throw new Error("unsafe learnings/INDEX.md");
    writeFileSync(path, index);
  } else if (!write) {
    const actual = read("INDEX.md");
    if (actual !== index) {
      const current = actual.split("\n");
      const expected = index.split("\n");
      const line = expected.findIndex((value, i) => value !== current[i]);
      const first = line < 0 ? expected.length : line;
      const id = /`(LRN-[\w-]+)`/.exec(expected[first] || current[first])?.[1];
      errors.push({
        id,
        reason: "stale index",
        detail: `learnings/INDEX.md:${first + 1} regenerate with --write`,
      });
    }
  }
  return { active, review, errors };
}

if (import.meta.main) {
  const [mode, ...rest] = process.argv.slice(2);
  try {
    if (rest.length || !["--write", "--check"].includes(mode))
      throw new Error(
        "Usage: node build/scripts/docs/learnings.mjs --write|--check",
      );
    if (
      mode === "--check" &&
      !["learnings", ".forgejo", "AGENTS.md", "todo", "docs/dev"].some((path) =>
        stat(join(repo, path)),
      )
    ) {
      console.log("Public source export, private learnings excluded.");
    } else {
      const { active, review, errors } = inspectCollection({
        write: mode === "--write",
      });
      for (const error of errors)
        console.error(error.id ?? "", error.reason, error.detail);
      if (errors.length) process.exitCode = 1;
      else
        console.log(
          `Learnings: ${active.length} active, ${review.length} pending.`,
        );
    }
  } catch (error) {
    console.error(error.message);
    process.exitCode = 1;
  }
}
