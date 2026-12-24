#!/usr/bin/env node
// SPDX-License-Identifier: AGPL-3.0-or-later

import { spawnSync } from "node:child_process";
import { createHash } from "node:crypto";
import {
  mkdirSync,
  readdirSync,
  readFileSync,
  rmSync,
  writeFileSync,
} from "node:fs";
import path from "node:path";

import { writeZip } from "../zip-archive.mjs";
import * as Y from "yjs";

const repoRoot = path.resolve(import.meta.dirname, "../../..");
const fixtureRoot = path.join(
  repoRoot,
  "server/crates/workspace_import/tests/fixtures",
);
const invalidRoot = path.join(fixtureRoot, "invalid");
const fixedDate = new Date("2026-01-01T00:00:00.000Z");

const columns = [
  { id: "title", type: "title", name: "Name", data: {} },
  { id: "summary", type: "rich-text", name: "Summary", data: {} },
  { id: "estimate", type: "number", name: "Estimate", data: { decimal: 0 } },
  { id: "done", type: "checkbox", name: "Done", data: {} },
  { id: "due", type: "date", name: "Due", data: { includeTime: true } },
  {
    id: "status",
    type: "select",
    name: "Status",
    data: {
      options: [
        { id: "todo", value: "To do", color: "gray" },
        { id: "doing", value: "In progress", color: "blue" },
        { id: "done", value: "Done", color: "green" },
      ],
    },
  },
  {
    id: "tags",
    type: "multi-select",
    name: "Tags",
    data: {
      options: [
        { id: "backend", value: "Backend", color: "violet" },
        { id: "urgent", value: "Urgent", color: "red" },
      ],
    },
  },
  { id: "progress", type: "progress", name: "Progress", data: {} },
  { id: "image", type: "image", name: "Image", data: {} },
  { id: "link", type: "link", name: "Link", data: {} },
  { id: "created", type: "created-time", name: "Created", data: {} },
  { id: "files", type: "file", name: "Files", data: {} },
];

const views = [
  {
    id: "view-table",
    name: "Table",
    mode: "table",
    columns: columns.map(({ id }) => ({ id, hide: false })),
  },
  {
    id: "view-kanban",
    name: "Board",
    mode: "kanban",
    groupBy: { type: "groupBy", columnId: "status" },
    columns: columns.map(({ id }) => ({ id, hide: false })),
  },
];

const riskColumns = columns.slice(0, 6);
const riskViews = [
  {
    ...views[0],
    columns: riskColumns.map(({ id }) => ({ id, hide: false })),
  },
];

const cells = {
  "row-alpha": {
    summary: { columnId: "summary", value: "Server-owned migration" },
    estimate: { columnId: "estimate", value: 8 },
    done: { columnId: "done", value: false },
    due: { columnId: "due", value: "2026-07-20T09:30:00.000Z" },
    status: { columnId: "status", value: "doing" },
    tags: { columnId: "tags", value: ["backend", "urgent"] },
    progress: { columnId: "progress", value: 0.5 },
    image: { columnId: "image", value: ["asset-logo.png"] },
    link: { columnId: "link", value: "https://example.invalid/project" },
    files: { columnId: "files", value: ["asset-logo.png"] },
  },
  "row-beta": {
    summary: { columnId: "summary", value: "Reference-only embed" },
    estimate: { columnId: "estimate", value: 3 },
    done: { columnId: "done", value: true },
    due: { columnId: "due", value: "2026-07-18T12:00:00.000Z" },
    status: { columnId: "status", value: "done" },
    tags: { columnId: "tags", value: ["backend"] },
    progress: { columnId: "progress", value: 1 },
    image: { columnId: "image", value: [] },
    link: { columnId: "link", value: "https://example.invalid/embed" },
    files: { columnId: "files", value: [] },
  },
};

function insertBlock(blocks, id, flavour, props = {}, children = []) {
  const block = new Y.Map();
  blocks.set(id, block);
  // Virgultum resolves a block from both the map key and its canonical id.
  // Omitting sys:id produces a decodable Yjs update that the live editor
  // cannot materialize, so fixtures must preserve the same invariant as
  // documents created by the product runtime.
  block.set("sys:id", id);
  block.set("sys:flavour", flavour);
  const childArray = new Y.Array();
  block.set("sys:children", childArray);
  if (children.length > 0) childArray.push(children);
  for (const [key, value] of Object.entries(props)) {
    const richText =
      (flavour === "affine:page" && key === "title") ||
      ([
        "affine:paragraph",
        "affine:list",
        "affine:code",
        "affine:callout",
      ].includes(flavour) &&
        key === "text");
    block.set(`prop:${key}`, richText ? new Y.Text(String(value)) : value);
  }
  return block;
}

function createYjsDocument({
  id,
  title,
  targetId,
  includeIndependentDatabase,
}) {
  const doc = new Y.Doc({ guid: id });
  doc.clientID = id === "doc-home" ? 1001 : 1002;
  const blocks = doc.getMap("blocks");

  doc.transact(() => {
    insertBlock(blocks, `${id}:page`, "affine:page", { title }, [
      `${id}:surface`,
      `${id}:note`,
    ]);
    // Page-mode documents still carry the Surface sibling used when the user
    // switches to Edgeless. A source without it decodes but cannot be opened in
    // Edgeless after import, so it is not a valid product fixture.
    insertBlock(blocks, `${id}:surface`, "affine:surface");
    insertBlock(
      blocks,
      `${id}:note`,
      "affine:note",
      { xywh: "[0, 0, 800, 92]" },
      [
        `${id}:paragraph`,
        `${id}:link`,
        `${id}:asset`,
        `${id}:database-projects`,
        ...(includeIndependentDatabase ? [`${id}:database-risks`] : []),
      ],
    );
    insertBlock(blocks, `${id}:paragraph`, "affine:paragraph", {
      text: `Synthetic content for ${title}`,
    });
    insertBlock(blocks, `${id}:link`, "affine:embed-linked-doc", {
      pageId: targetId,
    });
    insertBlock(blocks, `${id}:asset`, "affine:image", {
      sourceId: "asset-logo.png",
    });
    insertBlock(
      blocks,
      `${id}:database-projects`,
      "affine:database",
      {
        databaseId: "legacy-db-projects",
        title: "Projects",
        columns,
        views,
        cells,
      },
      [`${id}:row-alpha`, `${id}:row-beta`],
    );
    insertBlock(blocks, `${id}:row-alpha`, "affine:paragraph", {
      text: "Migration service",
      createdAt: "2026-07-01T08:00:00.000Z",
    });
    insertBlock(blocks, `${id}:row-beta`, "affine:paragraph", {
      text: "Embed shell",
      createdAt: "2026-07-02T08:00:00.000Z",
    });

    if (includeIndependentDatabase) {
      insertBlock(
        blocks,
        `${id}:database-risks`,
        "myoxus:database",
        {
          databaseId: "legacy-db-risks",
          title: "Risks",
          columns: riskColumns,
          views: riskViews,
          cells: {
            "risk-one": {
              summary: { columnId: "summary", value: "Invalid fallback" },
              estimate: { columnId: "estimate", value: 5 },
              done: { columnId: "done", value: false },
              status: { columnId: "status", value: "todo" },
            },
          },
        },
        [`${id}:risk-one`],
      );
      insertBlock(blocks, `${id}:risk-one`, "myoxus:paragraph", {
        text: "Permissive legacy fallback",
        createdAt: "2026-07-03T08:00:00.000Z",
      });
    }
  });

  return Buffer.from(Y.encodeStateAsUpdate(doc));
}

function snapshotBlocks({ id, title, targetId, includeIndependentDatabase }) {
  const blocks = [
    {
      id: `${id}:page`,
      flavour: "affine:page",
      props: { title },
      children: [`${id}:surface`, `${id}:note`],
    },
    {
      id: `${id}:surface`,
      flavour: "affine:surface",
      props: {},
      children: [],
    },
    {
      id: `${id}:note`,
      flavour: "affine:note",
      props: { xywh: "[0, 0, 800, 92]" },
      children: [
        `${id}:paragraph`,
        `${id}:link`,
        `${id}:asset`,
        `${id}:database-projects`,
        ...(includeIndependentDatabase ? [`${id}:database-risks`] : []),
      ],
    },
    {
      id: `${id}:paragraph`,
      flavour: "affine:paragraph",
      props: { text: `Synthetic content for ${title}` },
      children: [],
    },
    {
      id: `${id}:link`,
      flavour: "affine:embed-linked-doc",
      props: { pageId: targetId },
      children: [],
    },
    {
      id: `${id}:asset`,
      flavour: "affine:image",
      props: { sourceId: "asset-logo.png" },
      children: [],
    },
    {
      id: `${id}:database-projects`,
      flavour: "affine:database",
      props: {
        databaseId: "legacy-db-projects",
        title: "Projects",
        columns,
        views,
        cells,
      },
      children: [`${id}:row-alpha`, `${id}:row-beta`],
    },
    {
      id: `${id}:row-alpha`,
      flavour: "affine:paragraph",
      props: {
        text: "Migration service",
        createdAt: "2026-07-01T08:00:00.000Z",
      },
      children: [],
    },
    {
      id: `${id}:row-beta`,
      flavour: "affine:paragraph",
      props: {
        text: "Embed shell",
        createdAt: "2026-07-02T08:00:00.000Z",
      },
      children: [],
    },
  ];

  if (includeIndependentDatabase) {
    blocks.push(
      {
        id: `${id}:database-risks`,
        flavour: "myoxus:database",
        props: {
          databaseId: "legacy-db-risks",
          title: "Risks",
          columns: riskColumns,
          views: riskViews,
          cells: {
            "risk-one": {
              summary: { columnId: "summary", value: "Invalid fallback" },
              estimate: { columnId: "estimate", value: 5 },
              done: { columnId: "done", value: false },
              status: { columnId: "status", value: "todo" },
            },
          },
        },
        children: [`${id}:risk-one`],
      },
      {
        id: `${id}:risk-one`,
        flavour: "myoxus:paragraph",
        props: {
          text: "Permissive legacy fallback",
          createdAt: "2026-07-03T08:00:00.000Z",
        },
        children: [],
      },
    );
  }
  return blocks;
}

const workspaceTags = [
  {
    id: "legacy-active",
    name: "Priority",
    colorRole: "tag.blue",
    description: "Active portable label",
  },
  {
    id: "legacy-archived",
    name: "Priority",
    colorRole: "unsupported-legacy-color",
    description: "Archived portable label",
    archived: true,
    archivedAt: "2024-01-02T03:04:05Z",
  },
];

const documents = [
  {
    id: "doc-home",
    tags: ["legacy-archived", "legacy-active"],
    title: "Imported workspace",
    targetId: "doc-projects",
    parentId: null,
    order: "a0",
    includeIndependentDatabase: true,
  },
  {
    id: "doc-projects",
    tags: [],
    title: "Projects overview",
    targetId: "doc-home",
    parentId: "doc-home",
    order: "a1",
    includeIndependentDatabase: false,
  },
];

const png = Buffer.from(
  "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mNk+A8AAQUBAScY42YAAAAASUVORK5CYII=",
  "base64",
);
const diagramPng = Buffer.from(
  "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAACklEQVR4nGMAAQAABQABDQottAAAAABJRU5ErkJggg==",
  "base64",
);
const confluencePng = Buffer.from(
  "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mNkYAAAAAYAAjCB0C8AAAAASUVORK5CYII=",
  "base64",
);
const minimalPdf = Buffer.from("JVBERi0xLjQKJSVFT0YK", "base64");
const minimalGif = Buffer.from("R0lGODlh", "base64");
// Minimal 64-byte ELF64 header detected by magic bytes as `application/x-executable`.
const minimalElf64 = Buffer.concat([
  Buffer.from([
    0x7f, 0x45, 0x4c, 0x46, 0x02, 0x01, 0x01, 0x00, 0x00, 0x00, 0x00, 0x00,
    0x00, 0x00, 0x00, 0x00, 0x02, 0x00, 0x3e, 0x00, 0x01, 0x00, 0x00, 0x00,
  ]),
  Buffer.alloc(40),
]);

async function zipBuffer(entries) {
  return writeZip(entries, { date: fixedDate, level: 6 });
}

async function writeNotionHtmlWorkspaceFixture(output) {
  const root = "Export-a1b2c3d4000040008000000000000001";
  const innerZip = await zipBuffer([
    [
      `${root}/Product Handbook 11111111111111111111111111111111.html`,
      '<!doctype html><html><head><meta charset="utf-8"><title>Product Handbook</title></head><body>\n' +
        '<article class="page sans"><header><h1 class="page-title">Product Handbook</h1></header><div class="page-body">\n' +
        '<p>Welcome to the synthetic workspace handbook. Read the <a href="Product%20Handbook/Architecture%20Overview%2022222222222222222222222222222222.html">Architecture Overview</a> and track items in <a href="Roadmap%20Tasks%2033333333333333333333333333333333.html">Roadmap Tasks</a>.</p>\n' +
        '<figure class="callout"><div class="icon">💡</div><div><p>Key migration note for reviewers.</p></div></figure>\n' +
        '<ul class="toggle"><li><details><summary>Release Checklist</summary><p>Verify backups before cutover.</p></details></li></ul>\n' +
        '<figure class="image"><a href="Product%20Handbook/diagram.png"><img src="Product%20Handbook/diagram.png"/></a><figcaption>System overview</figcaption></figure>\n' +
        '<pre class="code"><code>fn main() { println!("hello"); }</code></pre>\n' +
        '<p>Formula: <span class="equation"><annotation encoding="application/x-tex">E = mc^2</annotation></span></p>\n' +
        "</div></article></body></html>\n",
    ],
    [
      `${root}/Product Handbook/Architecture Overview 22222222222222222222222222222222.html`,
      '<!doctype html><html><head><meta charset="utf-8"><title>Architecture Overview</title></head><body>\n' +
        '<article class="page sans"><header><h1 class="page-title">Architecture Overview</h1></header><div class="page-body">\n' +
        "<h2>Überblick &amp; Straße</h2>\n" +
        '<p>See the attached <a href="spec.pdf">Specification PDF</a> or return to <a href="../Product%20Handbook%2011111111111111111111111111111111.html">Product Handbook</a>.</p>\n' +
        '<table class="simple-table"><thead><tr><th>Layer</th><th>Owner</th></tr></thead><tbody><tr><td>Decoder</td><td>Streaming</td></tr><tr><td>Application</td><td>Preview &amp; Apply</td></tr></tbody></table>\n' +
        "</div></article></body></html>\n",
    ],
    [`${root}/Product Handbook/diagram.png`, diagramPng],
    [`${root}/Product Handbook/spec.pdf`, minimalPdf],
    [
      `${root}/Teams 44444444444444444444444444444444.html`,
      '<!doctype html><html><head><meta charset="utf-8"><title>Teams</title></head><body>\n' +
        '<article class="page sans"><header><h1 class="page-title">Teams</h1></header><div class="page-body">\n' +
        '<table class="collection-content"><thead><tr>\n' +
        '<th data-property-name="Name" data-property-type="title">Name</th>\n' +
        '<th data-property-name="Lead" data-property-type="rich_text">Lead</th>\n' +
        '<th data-property-name="Active" data-property-type="checkbox">Active</th>\n' +
        "</tr></thead><tbody>\n" +
        '<tr><td><a href="Teams/Platform%204444444444444444444444444444444a.html">Platform</a></td><td>Alex</td><td>true</td></tr>\n' +
        "<tr><td>Design</td><td>Sam</td><td>true</td></tr>\n" +
        "</tbody></table></div></article></body></html>\n",
    ],
    [
      `${root}/Teams/Platform 4444444444444444444444444444444a.html`,
      '<!doctype html><html><head><meta charset="utf-8"><title>Platform</title></head><body>\n' +
        '<article class="page sans"><header><h1 class="page-title">Platform</h1></header><div class="page-body">\n' +
        "<p>Owns core workspace storage and migration services.</p>\n" +
        "</div></article></body></html>\n",
    ],
    [
      `${root}/Roadmap Tasks 33333333333333333333333333333333.html`,
      '<!doctype html><html><head><meta charset="utf-8"><title>Roadmap Tasks</title></head><body>\n' +
        '<article class="page sans"><header><h1 class="page-title">Roadmap Tasks</h1></header><div class="page-body">\n' +
        '<table class="collection-content"><thead><tr>\n' +
        '<th data-property-name="Name" data-property-type="title">Name</th>\n' +
        '<th data-property-name="Status" data-property-type="select">Status</th>\n' +
        '<th data-property-name="Priority" data-property-type="number">Priority</th>\n' +
        '<th data-property-name="Due" data-property-type="date">Due</th>\n' +
        '<th data-property-name="Done" data-property-type="checkbox">Done</th>\n' +
        '<th data-property-name="Team" data-property-type="relation">Team</th>\n' +
        '<th data-property-name="Files" data-property-type="files">Files</th>\n' +
        "</tr></thead><tbody>\n" +
        "<tr>\n" +
        '<td><a href="Roadmap%20Tasks/Ship%20Importer%203333333333333333333333333333333a.html">Ship Importer</a></td>\n' +
        "<td>In Progress</td><td>1</td><td>2026-12-31</td><td>false</td>\n" +
        '<td><a href="Teams/Platform%204444444444444444444444444444444a.html">Platform</a></td>\n' +
        '<td><a href="Product%20Handbook/spec.pdf">spec.pdf</a></td>\n' +
        "</tr>\n" +
        "<tr>\n" +
        "<td>Write Migration Guide</td>\n" +
        "<td>Planned</td><td>2</td><td>2027-01-15</td><td>true</td>\n" +
        '<td><a href="Teams/Platform%204444444444444444444444444444444a.html">Platform</a></td>\n' +
        "<td></td>\n" +
        "</tr>\n" +
        "</tbody></table></div></article></body></html>\n",
    ],
    [
      `${root}/Roadmap Tasks/Ship Importer 3333333333333333333333333333333a.html`,
      '<!doctype html><html><head><meta charset="utf-8"><title>Ship Importer</title></head><body>\n' +
        '<article class="page sans"><header><h1 class="page-title">Ship Importer</h1></header><div class="page-body">\n' +
        '<figure class="callout"><div class="icon">⚠️</div><div><p>Keep streaming asset bounds strict.</p></div></figure>\n' +
        '<ul class="to-do-list"><li><div class="checkbox checkbox-on"></div><span class="to-do-children-checked">Add streaming decoder</span></li><li><div class="checkbox checkbox-off"></div><span>Run integration readback</span></li></ul>\n' +
        "</div></article></body></html>\n",
    ],
  ]);
  writeFileSync(
    output,
    await zipBuffer([
      ["Export-a1b2c3d4-0000-4000-8000-000000000001.zip", innerZip],
    ]),
  );
}

async function writeNotionMarkdownCsvWorkspaceFixture(output) {
  writeFileSync(
    output,
    await zipBuffer([
      [
        "Engineering Wiki 55555555555555555555555555555555.md",
        "# Engineering Wiki\n\n" +
          "Welcome to the Markdown + CSV Notion workspace export.\n\n" +
          "- Read [Onboarding Guide](Engineering%20Wiki/Onboarding%20Guide%2066666666666666666666666666666666.md)\n" +
          "- Track tasks in [Sprint Tracker](Sprint%20Tracker%2077777777777777777777777777777777.csv)\n\n" +
          "> 💡 Always verify preview diagnostics before applying.\n\n" +
          "![System Diagram](Engineering%20Wiki/diagram.png)\n",
      ],
      [
        "Engineering Wiki/Onboarding Guide 66666666666666666666666666666666.md",
        "# Onboarding Guide\n\n" +
          "## Überblick & Straße\n\n" +
          "1. Clone the repository.\n" +
          "2. Run the workspace-import matrix suite.\n\n" +
          "Return to [Engineering Wiki](../Engineering%20Wiki%2055555555555555555555555555555555.md).\n",
      ],
      ["Engineering Wiki/diagram.png", diagramPng],
      [
        "Teams 88888888888888888888888888888888.csv",
        "Name,Active\nCore Team,Yes\n",
      ],
      [
        "Teams 88888888888888888888888888888888_all.csv",
        "Name,Active,Region,Notes\n" +
          "Core Team,Yes,EU,Core infrastructure team\n" +
          "Docs Team,No,US,Documentation writers\n",
      ],
      [
        "Teams 88888888888888888888888888888888/Core Team 8888888888888888888888888888888a.md",
        "# Core Team\n\nMaintains server storage and importers.\n",
      ],
      [
        "Sprint Tracker 77777777777777777777777777777777.csv",
        "Name,Status\nMigrate Docs,In Progress\n",
      ],
      [
        "Sprint Tracker 77777777777777777777777777777777_all.csv",
        "Name,Status,Points,Done,Team,Due Date\n" +
          "Migrate Docs,In Progress,5,No,Core Team (Teams%2088888888888888888888888888888888/Core%20Team%208888888888888888888888888888888a.md),2026-12-30\n" +
          "Audit Security,Done,3,Yes,Core Team (Teams%2088888888888888888888888888888888/Core%20Team%208888888888888888888888888888888a.md),2026-12-20\n",
      ],
      [
        "Sprint Tracker 77777777777777777777777777777777/Migrate Docs 7777777777777777777777777777777a.md",
        "# Migrate Docs\n\n- [x] Export workspace\n- [ ] Verify preview counts\n",
      ],
    ]),
  );
}

async function writeConfluenceHtmlSpaceFixture(output) {
  writeFileSync(
    output,
    await zipBuffer([
      [
        "ENG/index.html",
        "<!DOCTYPE html>\n<html>\n<head><title>Engineering Space - Confluence</title></head>\n<body>\n" +
          '<div id="main-content">\n' +
          '  <h1 id="title-heading"><span id="title-text">Engineering Space</span></h1>\n' +
          '  <table class="confluenceTable">\n' +
          "    <tr><th>Key</th><td>ENG</td></tr>\n" +
          "    <tr><th>Name</th><td>Engineering Space</td></tr>\n" +
          "  </table>\n" +
          '  <div class="pageSection">\n' +
          "    <h2>Available Pages:</h2>\n" +
          "    <ul>\n" +
          "      <li>\n" +
          '        <a href="Engineering-Home_1001.html">Engineering Home</a>\n' +
          "        <ul>\n" +
          "          <li>\n" +
          '            <a href="Architecture-Overview_1002.html">Architecture Overview</a>\n' +
          "            <ul>\n" +
          '              <li><a href="Storage-Engine_1003.html">Storage Engine</a></li>\n' +
          "            </ul>\n" +
          "          </li>\n" +
          '          <li><a href="Release-Checklist_1004.html">Release Checklist</a></li>\n' +
          "        </ul>\n" +
          "      </li>\n" +
          "    </ul>\n" +
          "  </div>\n" +
          "</div>\n" +
          "</body>\n</html>\n",
      ],
      [
        "ENG/Engineering-Home_1001.html",
        "<!DOCTYPE html>\n<html>\n<head><title>Engineering Space : Engineering Home</title></head>\n<body>\n" +
          '<div id="main-header">\n' +
          '  <h1 id="title-heading"><span id="title-text">Engineering Space : Engineering Home</span></h1>\n' +
          "</div>\n" +
          '<div id="main-content" class="wiki-content">\n' +
          "  <p>Welcome to the <strong>Engineering Space</strong> handbook.</p>\n" +
          '  <div class="confluence-information-macro confluence-information-macro-information">\n' +
          '    <p class="title">Migration Note</p>\n' +
          '    <div class="confluence-information-macro-body"><p>Read <a href="Architecture-Overview_1002.html">Architecture Overview</a> and <a href="Release-Checklist_1004.html">Release Checklist</a>.</p></div>\n' +
          "  </div>\n" +
          "</div>\n" +
          '<div class="pageSection group">\n' +
          '  <ul class="label-list"><li class="aui-label"><a class="aui-label-split-main" rel="tag">handbook</a></li></ul>\n' +
          "</div>\n" +
          '<div id="comments-section" class="pageSection group">\n' +
          '  <div id="comment-501" class="comment"><p>Omitted comment one.</p></div>\n' +
          "</div>\n" +
          "</body>\n</html>\n",
      ],
      [
        "ENG/Architecture-Overview_1002.html",
        "<!DOCTYPE html>\n<html>\n<head><title>Engineering Space : Architecture Overview</title></head>\n<body>\n" +
          '<div id="main-header">\n' +
          '  <h1 id="title-heading"><span id="title-text">Engineering Space : Architecture Overview</span></h1>\n' +
          "</div>\n" +
          '<div id="main-content" class="wiki-content">\n' +
          '  <div class="toc-macro client-side-toc-macro"><ul><li><a href="#Core">Core</a></li></ul></div>\n' +
          '  <h2 id="Core">Core Components</h2>\n' +
          '  <p>Inspect the system diagram below and download <a href="attachments/1002/spec.txt">spec.txt</a>.</p>\n' +
          '  <p><img src="attachments/1002/architecture.png" alt="System Architecture"/></p>\n' +
          '  <div class="code panel pdl">\n' +
          '    <div class="codeContent panelContent pdl">\n' +
          '      <pre class="syntaxhighlighter-pre" data-syntaxhighlighter-params="brush: rust; gutter: false">fn main() { println!("ok"); }</pre>\n' +
          "    </div>\n" +
          "  </div>\n" +
          '  <table class="confluenceTable">\n' +
          '    <thead><tr><th>Layer</th><th colspan="2">Responsibility</th></tr></thead>\n' +
          "    <tbody><tr><td>Server</td><td>Storage</td><td>Sync</td></tr></tbody>\n" +
          "  </table>\n" +
          "</div>\n" +
          '<div class="pageSection group">\n' +
          '  <ul class="label-list">\n' +
          '    <li class="aui-label"><a class="aui-label-split-main" rel="tag">architecture</a></li>\n' +
          '    <li class="aui-label"><a class="aui-label-split-main" rel="tag">handbook</a></li>\n' +
          "  </ul>\n" +
          "</div>\n" +
          '<div id="comments-section" class="pageSection group">\n' +
          '  <div id="comment-502" class="comment"><p>Omitted comment two.</p></div>\n' +
          "</div>\n" +
          "</body>\n</html>\n",
      ],
      [
        "ENG/Storage-Engine_1003.html",
        "<!DOCTYPE html>\n<html>\n<head><title>Engineering Space : Storage Engine</title></head>\n<body>\n" +
          '<div id="main-header">\n' +
          '  <h1 id="title-heading"><span id="title-text">Engineering Space : Storage Engine</span></h1>\n' +
          "</div>\n" +
          '<div id="main-content" class="wiki-content">\n' +
          '  <p>Status: <span class="status-macro aui-lozenge aui-lozenge-success">READY</span></p>\n' +
          '  <div class="confluence-information-macro confluence-information-macro-warning">\n' +
          '    <div class="confluence-information-macro-body"><p>Always verify backups before schema changes.</p></div>\n' +
          "  </div>\n" +
          '  <div class="expand-container">\n' +
          '    <div class="expand-control"><span class="expand-control-text">Deep Dive</span></div>\n' +
          '    <div class="expand-content"><p>Return to <a href="Engineering-Home_1001.html">Engineering Home</a> or <a href="Architecture-Overview_1002.html">Architecture Overview</a>.</p></div>\n' +
          "  </div>\n" +
          "</div>\n" +
          '<div class="pageSection group">\n' +
          '  <ul class="label-list"><li class="aui-label"><a class="aui-label-split-main" rel="tag">architecture</a></li></ul>\n' +
          "</div>\n" +
          "</body>\n</html>\n",
      ],
      [
        "ENG/Release-Checklist_1004.html",
        "<!DOCTYPE html>\n<html>\n<head><title>Engineering Space : Release Checklist</title></head>\n<body>\n" +
          '<div id="main-header">\n' +
          '  <h1 id="title-heading"><span id="title-text">Engineering Space : Release Checklist</span></h1>\n' +
          "</div>\n" +
          '<div id="main-content" class="wiki-content">\n' +
          '  <ul class="inline-task-list">\n' +
          '    <li class="checked">Run verification gates</li>\n' +
          "    <li>Publish release notes</li>\n" +
          "  </ul>\n" +
          '  <div class="confluence-information-macro confluence-information-macro-tip">\n' +
          '    <div class="confluence-information-macro-body"><p>Reference <a href="https://example.org/docs">External Docs</a>.</p></div>\n' +
          "  </div>\n" +
          "</div>\n" +
          "</body>\n</html>\n",
      ],
      ["ENG/attachments/1002/architecture.png", confluencePng],
      ["ENG/attachments/1002/spec.txt", "Architecture specification notes.\n"],
      ["ENG/styles/site.css", "body { font-family: sans-serif; }\n"],
      ["ENG/images/icons/bullet_blue.gif", minimalGif],
    ]),
  );
}

async function writeConfluenceXmlSpaceFixture(output) {
  const entitiesXml =
    '<?xml version="1.0" encoding="UTF-8"?>\n' +
    '<hibernate-generic datetime="2026-01-15 10:00:00">\n' +
    '  <object class="Space" package="com.atlassian.confluence.spaces">\n' +
    '    <id name="id">100</id>\n' +
    '    <property name="name"><![CDATA[Operations Space]]></property>\n' +
    '    <property name="key"><![CDATA[OPS]]></property>\n' +
    '    <property name="homePage" class="Page" package="com.atlassian.confluence.pages"><id name="id">2001</id></property>\n' +
    "  </object>\n\n" +
    '  <object class="Page" package="com.atlassian.confluence.pages">\n' +
    '    <id name="id">2001</id>\n' +
    '    <property name="title"><![CDATA[Operations Home]]></property>\n' +
    '    <property name="contentStatus"><![CDATA[current]]></property>\n' +
    '    <property name="position">0</property>\n' +
    '    <property name="creationDate">2026-01-10 08:30:00.000</property>\n' +
    '    <collection name="bodyContents" class="java.util.Collection">\n' +
    '      <element class="BodyContent" package="com.atlassian.confluence.core"><id name="id">3001</id></element>\n' +
    "    </collection>\n" +
    "  </object>\n\n" +
    '  <object class="Page" package="com.atlassian.confluence.pages">\n' +
    '    <id name="id">2002</id>\n' +
    '    <property name="title"><![CDATA[Incident Runbook]]></property>\n' +
    '    <property name="contentStatus"><![CDATA[current]]></property>\n' +
    '    <property name="position">0</property>\n' +
    '    <property name="creationDate">2026-01-11 09:00:00.000</property>\n' +
    '    <property name="parent" class="Page" package="com.atlassian.confluence.pages"><id name="id">2001</id></property>\n' +
    '    <collection name="bodyContents" class="java.util.Collection">\n' +
    '      <element class="BodyContent" package="com.atlassian.confluence.core"><id name="id">3002</id></element>\n' +
    "    </collection>\n" +
    '    <collection name="attachments" class="java.util.Collection">\n' +
    '      <element class="Attachment" package="com.atlassian.confluence.pages"><id name="id">4001</id></element>\n' +
    '      <element class="Attachment" package="com.atlassian.confluence.pages"><id name="id">4002</id></element>\n' +
    "    </collection>\n" +
    "  </object>\n\n" +
    '  <object class="Page" package="com.atlassian.confluence.pages">\n' +
    '    <id name="id">2003</id>\n' +
    '    <property name="title"><![CDATA[Database Failover]]></property>\n' +
    '    <property name="contentStatus"><![CDATA[current]]></property>\n' +
    '    <property name="position">0</property>\n' +
    '    <property name="creationDate">2026-01-12 11:15:00.000</property>\n' +
    '    <property name="parent" class="Page" package="com.atlassian.confluence.pages"><id name="id">2002</id></property>\n' +
    '    <collection name="bodyContents" class="java.util.Collection">\n' +
    '      <element class="BodyContent" package="com.atlassian.confluence.core"><id name="id">3003</id></element>\n' +
    "    </collection>\n" +
    "  </object>\n\n" +
    '  <object class="BlogPost" package="com.atlassian.confluence.pages">\n' +
    '    <id name="id">2004</id>\n' +
    '    <property name="title"><![CDATA[Q1 Reliability Update]]></property>\n' +
    '    <property name="contentStatus"><![CDATA[current]]></property>\n' +
    '    <property name="postingDay">20260114</property>\n' +
    '    <property name="creationDate">2026-01-14 14:00:00.000</property>\n' +
    '    <collection name="bodyContents" class="java.util.Collection">\n' +
    '      <element class="BodyContent" package="com.atlassian.confluence.core"><id name="id">3004</id></element>\n' +
    "    </collection>\n" +
    "  </object>\n\n" +
    "  <!-- Historical revision, draft, and deleted page must be omitted and counted -->\n" +
    '  <object class="Page" package="com.atlassian.confluence.pages">\n' +
    '    <id name="id">2090</id>\n' +
    '    <property name="title"><![CDATA[Incident Runbook (v1)]]></property>\n' +
    '    <property name="contentStatus"><![CDATA[current]]></property>\n' +
    '    <property name="originalVersion" class="Page" package="com.atlassian.confluence.pages"><id name="id">2002</id></property>\n' +
    "  </object>\n" +
    '  <object class="Page" package="com.atlassian.confluence.pages">\n' +
    '    <id name="id">2091</id>\n' +
    '    <property name="title"><![CDATA[Unpublished Draft]]></property>\n' +
    '    <property name="contentStatus"><![CDATA[draft]]></property>\n' +
    "  </object>\n" +
    '  <object class="Page" package="com.atlassian.confluence.pages">\n' +
    '    <id name="id">2092</id>\n' +
    '    <property name="title"><![CDATA[Deleted Page]]></property>\n' +
    '    <property name="contentStatus"><![CDATA[deleted]]></property>\n' +
    "  </object>\n\n" +
    '  <object class="BodyContent" package="com.atlassian.confluence.core">\n' +
    '    <id name="id">3001</id>\n' +
    '    <property name="body"><![CDATA[<ac:structured-macro ac:name="toc"><ac:parameter ac:name="maxLevel">3</ac:parameter></ac:structured-macro><h1>Operations Overview</h1><ac:structured-macro ac:name="info"><ac:parameter ac:name="title">On-Call</ac:parameter><ac:rich-text-body><p>Start with <ac:link><ri:page ri:content-title="Incident Runbook"/><ac:plain-text-link-body><![CDATA[Incident Runbook]]]]><![CDATA[></ac:plain-text-link-body></ac:link> or review <ac:link><ri:page ri:space-key="EXT" ri:content-title="External Policy"/></ac:link>.</p></ac:rich-text-body></ac:structured-macro>]]></property>\n' +
    '    <property name="content" class="Page" package="com.atlassian.confluence.pages"><id name="id">2001</id></property>\n' +
    '    <property name="bodyType">2</property>\n' +
    "  </object>\n\n" +
    '  <object class="BodyContent" package="com.atlassian.confluence.core">\n' +
    '    <id name="id">3002</id>\n' +
    '    <property name="body"><![CDATA[<p>Runbook status: <ac:structured-macro ac:name="status"><ac:parameter ac:name="title">ACTIVE</ac:parameter><ac:parameter ac:name="colour">Green</ac:parameter></ac:structured-macro></p><ac:structured-macro ac:name="warning"><ac:rich-text-body><p>Confirm maintenance window before failover.</p></ac:rich-text-body></ac:structured-macro><ac:structured-macro ac:name="code"><ac:parameter ac:name="language">bash</ac:parameter><ac:plain-text-body><![CDATA[systemctl status myoxus]]]]><![CDATA[></ac:plain-text-body></ac:structured-macro><ac:structured-macro ac:name="expand"><ac:parameter ac:name="title">Escalation Contacts</ac:parameter><ac:rich-text-body><p>Page primary SRE first.</p></ac:rich-text-body></ac:structured-macro><ac:task-list><ac:task><ac:task-id>1</ac:task-id><ac:task-status>complete</ac:task-status><ac:task-body>Verify replica lag</ac:task-body></ac:task><ac:task><ac:task-id>2</ac:task-id><ac:task-status>incomplete</ac:task-status><ac:task-body>Promote standby</ac:task-body></ac:task></ac:task-list><table><thead><tr><th>Step</th><th colspan="2">Owner</th></tr></thead><tbody><tr><td>1</td><td>Primary</td><td>Secondary</td></tr></tbody></table><p><ac:image><ri:attachment ri:filename="topology.png"/></ac:image></p><p><ac:link><ri:attachment ri:filename="checklist.txt"/></ac:link></p>]]></property>\n' +
    '    <property name="content" class="Page" package="com.atlassian.confluence.pages"><id name="id">2002</id></property>\n' +
    '    <property name="bodyType">2</property>\n' +
    "  </object>\n\n" +
    '  <object class="BodyContent" package="com.atlassian.confluence.core">\n' +
    '    <id name="id">3003</id>\n' +
    '    <property name="body"><![CDATA[<ac:structured-macro ac:name="note"><ac:rich-text-body><p>Primary DB runs PostgreSQL 17.</p></ac:rich-text-body></ac:structured-macro><ac:structured-macro ac:name="tip"><ac:rich-text-body><p>Keep WAL archive verified.</p></ac:rich-text-body></ac:structured-macro><ac:structured-macro ac:name="panel"><ac:parameter ac:name="title">Topology</ac:parameter><ac:rich-text-body><p>Active-standby cluster; follow <ac:link><ri:page ri:content-title="Incident Runbook"/></ac:link>.</p></ac:rich-text-body></ac:structured-macro><ac:structured-macro ac:name="code"><ac:parameter ac:name="language">mermaid</ac:parameter><ac:plain-text-body><![CDATA[graph LR; Primary-->Standby;]]]]><![CDATA[></ac:plain-text-body></ac:structured-macro><ac:structured-macro ac:name="jira-issues"><ac:rich-text-body><p>Fallback summary from third-party macro.</p></ac:rich-text-body></ac:structured-macro>]]></property>\n' +
    '    <property name="content" class="Page" package="com.atlassian.confluence.pages"><id name="id">2003</id></property>\n' +
    '    <property name="bodyType">2</property>\n' +
    "  </object>\n\n" +
    '  <object class="BodyContent" package="com.atlassian.confluence.core">\n' +
    '    <id name="id">3004</id>\n' +
    '    <property name="body"><![CDATA[<p>All Q1 SLO targets met with <strong>99.95%</strong> availability.</p>]]></property>\n' +
    '    <property name="content" class="BlogPost" package="com.atlassian.confluence.pages"><id name="id">2004</id></property>\n' +
    '    <property name="bodyType">2</property>\n' +
    "  </object>\n\n" +
    '  <object class="Comment" package="com.atlassian.confluence.pages">\n' +
    '    <id name="id">5001</id>\n' +
    '    <property name="contentStatus"><![CDATA[current]]></property>\n' +
    "  </object>\n" +
    '  <object class="BodyContent" package="com.atlassian.confluence.core">\n' +
    '    <id name="id">5091</id>\n' +
    '    <property name="body"><![CDATA[<p>Comment body omitted.</p>]]></property>\n' +
    '    <property name="content" class="Comment" package="com.atlassian.confluence.pages"><id name="id">5001</id></property>\n' +
    '    <property name="bodyType">2</property>\n' +
    "  </object>\n\n" +
    '  <object class="Label" package="com.atlassian.confluence.labels">\n' +
    '    <id name="id">6001</id>\n' +
    '    <property name="name"><![CDATA[runbook]]></property>\n' +
    '    <property name="namespace"><![CDATA[global]]></property>\n' +
    "  </object>\n" +
    '  <object class="Label" package="com.atlassian.confluence.labels">\n' +
    '    <id name="id">6002</id>\n' +
    '    <property name="name"><![CDATA[reliability]]></property>\n' +
    '    <property name="namespace"><![CDATA[global]]></property>\n' +
    "  </object>\n" +
    '  <object class="Label" package="com.atlassian.confluence.labels">\n' +
    '    <id name="id">6003</id>\n' +
    '    <property name="name"><![CDATA[favourite]]></property>\n' +
    '    <property name="namespace"><![CDATA[my]]></property>\n' +
    "  </object>\n\n" +
    '  <object class="Labelling" package="com.atlassian.confluence.labels">\n' +
    '    <id name="id">6101</id>\n' +
    '    <property name="label" class="Label"><id name="id">6001</id></property>\n' +
    '    <property name="content" class="Page"><id name="id">2002</id></property>\n' +
    "  </object>\n" +
    '  <object class="Labelling" package="com.atlassian.confluence.labels">\n' +
    '    <id name="id">6102</id>\n' +
    '    <property name="label" class="Label"><id name="id">6001</id></property>\n' +
    '    <property name="content" class="Page"><id name="id">2003</id></property>\n' +
    "  </object>\n" +
    '  <object class="Labelling" package="com.atlassian.confluence.labels">\n' +
    '    <id name="id">6103</id>\n' +
    '    <property name="label" class="Label"><id name="id">6002</id></property>\n' +
    '    <property name="content" class="BlogPost"><id name="id">2004</id></property>\n' +
    "  </object>\n" +
    '  <object class="Labelling" package="com.atlassian.confluence.labels">\n' +
    '    <id name="id">6104</id>\n' +
    '    <property name="label" class="Label"><id name="id">6003</id></property>\n' +
    '    <property name="content" class="Page"><id name="id">2001</id></property>\n' +
    "  </object>\n\n" +
    "  <!-- Server/DC versioned attachment (v2 active, v1 omitted) -->\n" +
    '  <object class="Attachment" package="com.atlassian.confluence.pages">\n' +
    '    <id name="id">4001</id>\n' +
    '    <property name="fileName"><![CDATA[topology.png]]></property>\n' +
    '    <property name="version">2</property>\n' +
    '    <property name="contentStatus"><![CDATA[current]]></property>\n' +
    '    <property name="containerContent" class="Page"><id name="id">2002</id></property>\n' +
    "  </object>\n" +
    "  <!-- Cloud unversioned attachment using title property -->\n" +
    '  <object class="Attachment" package="com.atlassian.confluence.pages">\n' +
    '    <id name="id">4002</id>\n' +
    '    <property name="title"><![CDATA[checklist.txt]]></property>\n' +
    '    <property name="version">1</property>\n' +
    '    <property name="contentStatus"><![CDATA[current]]></property>\n' +
    '    <property name="containerContent" class="Page"><id name="id">2002</id></property>\n' +
    "  </object>\n\n" +
    '  <object class="SpacePermission" package="com.atlassian.confluence.security">\n' +
    '    <id name="id">7001</id>\n' +
    "  </object>\n" +
    '  <object class="ConfluenceUserImpl" package="com.atlassian.confluence.user">\n' +
    '    <id name="id">8001</id>\n' +
    "  </object>\n" +
    "</hibernate-generic>\n";

  writeFileSync(
    output,
    await zipBuffer([
      [
        "exportDescriptor.properties",
        "exportType=space\nspaceKey=OPS\nbuildNumber=9000\n",
      ],
      ["entities.xml", entitiesXml],
      ["attachments/2002/4001/1", "old-version-bytes"],
      ["attachments/2002/4001/2", confluencePng],
      ["attachments/2002/4002", "1. Check primary\n2. Check replica\n"],
    ]),
  );
}

async function writeSecurityRegressionFixtures() {
  // 1. Confluence XML XXE / DOCTYPE entity-expansion bomb (rejected fail-closed on Event::DocType).
  writeFileSync(
    path.join(invalidRoot, "confluence-xxe-doctype-bomb.zip"),
    await zipBuffer([
      [
        "exportDescriptor.properties",
        "exportType=space\nspaceKey=XXE\nbuildNumber=9000\n",
      ],
      [
        "entities.xml",
        '<?xml version="1.0" encoding="UTF-8"?>\n' +
          "<!DOCTYPE hibernate-generic [\n" +
          '  <!ENTITY lol "lol">\n' +
          '  <!ENTITY lol2 "&lol;&lol;&lol;&lol;&lol;&lol;&lol;&lol;&lol;&lol;">\n' +
          "]>\n" +
          "<hibernate-generic>\n" +
          '  <object class="Space" package="com.atlassian.confluence.spaces">\n' +
          '    <id name="id">1</id>\n' +
          '    <property name="key">XXE</property>\n' +
          '    <property name="name">&lol2;</property>\n' +
          "  </object>\n" +
          "</hibernate-generic>\n",
      ],
    ]),
  );

  // 2. Depth-2 nested ZIP wrapper (rejected fail-closed by depth-1 unwrap bound).
  const level2Zip = await zipBuffer([
    [
      "Page 11111111111111111111111111111111.html",
      '<!doctype html><html><head><meta charset="utf-8"><title>Too Deep</title></head><body><p>Blocked depth-2 archive.</p></body></html>\n',
    ],
  ]);
  const level1Zip = await zipBuffer([["inner-level2.zip", level2Zip]]);
  writeFileSync(
    path.join(invalidRoot, "archive-depth2-nested.zip"),
    await zipBuffer([["outer-level1.zip", level1Zip]]),
  );

  // 3. Confluence XML extensionless attachment carrying malicious SVG (caught via alias_keys + svg_sanitizer).
  const badSvgEntities =
    '<?xml version="1.0" encoding="UTF-8"?>\n' +
    "<hibernate-generic>\n" +
    '  <object class="Space"><id name="id">1</id><property name="key">SVG</property><property name="name">SVG Security Fixture</property></object>\n' +
    '  <object class="Page"><id name="id">10</id><property name="title">Vector Page</property><property name="contentStatus">current</property></object>\n' +
    '  <object class="BodyContent"><id name="id">20</id><property name="body"><![CDATA[<p><ac:image><ri:attachment ri:filename="bomb.svg"/></ac:image></p>]]></property><property name="content" class="Page"><id name="id">10</id></property><property name="bodyType">2</property></object>\n' +
    '  <object class="Attachment"><id name="id">50</id><property name="fileName">bomb.svg</property><property name="version">1</property><property name="contentStatus">current</property><property name="containerContent" class="Page"><id name="id">10</id></property></object>\n' +
    "</hibernate-generic>\n";
  writeFileSync(
    path.join(invalidRoot, "malicious-svg-asset.zip"),
    await zipBuffer([
      [
        "exportDescriptor.properties",
        "exportType=space\nspaceKey=SVG\nbuildNumber=9000\n",
      ],
      ["entities.xml", badSvgEntities],
      [
        "attachments/10/50/1",
        '<svg xmlns="http://www.w3.org/2000/svg"><script>alert(1)</script><image href="data:image/svg+xml;base64,PHN2Zz48L3N2Zz4="/></svg>\n',
      ],
    ]),
  );

  // 4. Notion HTML ZIP referencing an ELF64 binary disguised with a `.bin` extension (blocked under strict MIME policy).
  writeFileSync(
    path.join(invalidRoot, "blocked-mime-asset.zip"),
    await zipBuffer([
      [
        "Blocked Asset 99999999999999999999999999999999.html",
        '<!doctype html><html><head><meta charset="utf-8"><title>Blocked Asset</title></head><body>\n' +
          '<article class="page sans"><header><h1 class="page-title">Blocked Asset</h1></header><div class="page-body">\n' +
          '<p>Download <a href="assets/payload.bin">payload.bin</a>.</p>\n' +
          "</div></article></body></html>\n",
      ],
      ["assets/payload.bin", minimalElf64],
    ]),
  );
}

function snapshotJson(document, mutate = (value) => value) {
  return JSON.stringify(
    mutate({
      meta: {
        id: document.id,
        title: document.title,
        flavour: "affine:page",
        mode: "page",
        parentId: document.parentId,
        order: document.order,
        tags: document.tags,
      },
      blocks: snapshotBlocks(document),
    }),
    null,
    2,
  );
}

const infoJson = JSON.stringify(
  {
    id: "source-workspace-id-not-preserved",
    name: "Imported workspace",
    workspaceTags,
    version: 1,
  },
  null,
  2,
);

async function writeSnapshotFixture(output, overrides = {}) {
  const entries = [
    ["info.json", infoJson],
    ...documents.map((document) => [
      `workspace/${document.id}.snapshot.json`,
      snapshotJson(document, overrides[document.id]),
    ]),
    ["assets/asset-logo.png", png],
  ];
  writeFileSync(output, await zipBuffer(entries));
}

function writeSqliteFixture(output) {
  const payload = {
    workspace: {
      id: "source-workspace-id-not-preserved",
      title: "Imported workspace",
      workspaceTags,
      documents: documents.map(({ id, title, parentId, order, tags }) => ({
        tags,
        id,
        title,
        parentId,
        order,
        mode: "page",
      })),
    },
    updates: documents.map((document) => ({
      docId: document.id,
      data: createYjsDocument(document).toString("base64"),
    })),
    blobs: [{ key: "asset-logo.png", data: png.toString("base64") }],
  };
  const python = String.raw`
import base64, json, pathlib, sqlite3, sys

target = pathlib.Path(sys.argv[1])
payload = json.load(sys.stdin)
target.unlink(missing_ok=True)
connection = sqlite3.connect(target)
connection.executescript('''
CREATE TABLE updates (
  id INTEGER PRIMARY KEY AUTOINCREMENT,
  data BLOB NOT NULL,
  timestamp TIMESTAMP NOT NULL,
  doc_id TEXT
);
CREATE TABLE blobs (
  key TEXT PRIMARY KEY NOT NULL,
  data BLOB NOT NULL,
  timestamp TIMESTAMP NOT NULL
);
CREATE TABLE version_info (
  version NUMBER NOT NULL,
  timestamp TIMESTAMP NOT NULL
);
CREATE TABLE server_clock (
  key TEXT PRIMARY KEY NOT NULL,
  data BLOB NOT NULL,
  timestamp TIMESTAMP NOT NULL
);
CREATE TABLE sync_metadata (
  key TEXT PRIMARY KEY NOT NULL,
  data BLOB NOT NULL,
  timestamp TIMESTAMP NOT NULL
);
''')
timestamp = '2026-01-01T00:00:00.000Z'
for update in payload['updates']:
    connection.execute(
        'INSERT INTO updates(data, timestamp, doc_id) VALUES (?, ?, ?)',
        (base64.b64decode(update['data']), timestamp, update['docId']),
    )
for blob in payload['blobs']:
    connection.execute(
        'INSERT INTO blobs(key, data, timestamp) VALUES (?, ?, ?)',
        (blob['key'], base64.b64decode(blob['data']), timestamp),
    )
connection.execute(
    'INSERT INTO version_info(version, timestamp) VALUES (?, ?)',
    (4, timestamp),
)
connection.execute(
    'INSERT INTO sync_metadata(key, data, timestamp) VALUES (?, ?, ?)',
    ('workspace:meta', json.dumps(payload['workspace'], sort_keys=True).encode(), timestamp),
)
connection.commit()
connection.execute('VACUUM')
connection.close()
`;
  const result = spawnSync("python3", ["-c", python, output], {
    input: JSON.stringify(payload),
    encoding: "utf8",
  });
  if (result.status !== 0) {
    throw new Error(`SQLite fixture generation failed: ${result.stderr}`);
  }
}

function runPython(source, args) {
  const result = spawnSync("python3", ["-c", source, ...args], {
    encoding: "utf8",
  });
  if (result.status !== 0) {
    throw new Error(`Fixture mutation failed: ${result.stderr}`);
  }
}

function writeUnsupportedSqliteSchema(output) {
  runPython(
    String.raw`
import pathlib, sqlite3, sys
target = pathlib.Path(sys.argv[1])
target.unlink(missing_ok=True)
connection = sqlite3.connect(target)
connection.execute('CREATE TABLE unrelated_payload (id TEXT PRIMARY KEY, value BLOB NOT NULL)')
connection.execute('INSERT INTO unrelated_payload(id, value) VALUES (?, ?)', ('not-a-workspace', b'data'))
connection.commit()
connection.execute('VACUUM')
connection.close()
`,
    [output],
  );
}

function corruptFirstYjsUpdate(output) {
  runPython(
    String.raw`
import sqlite3, sys
connection = sqlite3.connect(sys.argv[1])
connection.execute("UPDATE updates SET data = X'00FFFF00' WHERE id = (SELECT MIN(id) FROM updates)")
connection.commit()
connection.close()
`,
    [output],
  );
}

function listFiles(root) {
  const files = [];
  const visit = (directory) => {
    for (const entry of readdirSync(directory, { withFileTypes: true })) {
      const absolute = path.join(directory, entry.name);
      if (entry.isDirectory()) visit(absolute);
      else files.push(absolute);
    }
  };
  visit(root);
  return files.sort();
}

function writeManifest(manifest) {
  manifest.files = Object.fromEntries(
    listFiles(fixtureRoot)
      .filter((file) => file !== path.join(fixtureRoot, "manifest.json"))
      .map((file) => [
        path.relative(fixtureRoot, file),
        createHash("sha256").update(readFileSync(file)).digest("hex"),
      ]),
  );
  writeFileSync(
    path.join(fixtureRoot, "manifest.json"),
    `${JSON.stringify(manifest, null, 2)}\n`,
  );
}

// Refresh inventory without rebuilding SQLite binaries with a different host version.
if (process.argv.includes("--manifest-only")) {
  writeManifest(
    JSON.parse(readFileSync(path.join(fixtureRoot, "manifest.json"), "utf8")),
  );
  process.exit(0);
}

mkdirSync(fixtureRoot, { recursive: true });
for (const entry of readdirSync(fixtureRoot)) {
  rmSync(path.join(fixtureRoot, entry), { recursive: true, force: true });
}
mkdirSync(invalidRoot, { recursive: true });

await writeSnapshotFixture(
  path.join(fixtureRoot, "workspace-snapshot-valid.zip"),
);
writeSqliteFixture(path.join(fixtureRoot, "workspace-sqlite-v1-valid.myoxus"));
await writeNotionHtmlWorkspaceFixture(
  path.join(fixtureRoot, "notion-workspace-html-valid.zip"),
);
await writeNotionMarkdownCsvWorkspaceFixture(
  path.join(fixtureRoot, "notion-workspace-markdown-csv-valid.zip"),
);
await writeConfluenceHtmlSpaceFixture(
  path.join(fixtureRoot, "confluence-space-html-valid.zip"),
);
await writeConfluenceXmlSpaceFixture(
  path.join(fixtureRoot, "confluence-space-xml-valid.zip"),
);
await writeSecurityRegressionFixtures();

writeFileSync(
  path.join(invalidRoot, "format-unsupported.bin"),
  "not a workspace",
);
writeFileSync(path.join(invalidRoot, "upload-limit.bin"), "limit probe");
writeFileSync(
  path.join(invalidRoot, "archive-invalid.zip"),
  "PK\x03\x04truncated",
);
writeFileSync(
  path.join(invalidRoot, "sqlite-invalid.db"),
  "SQLite format 3\0truncated",
);
writeFileSync(
  path.join(invalidRoot, "document-invalid.zip"),
  await zipBuffer([
    [
      "workspace/doc.snapshot.json",
      JSON.stringify({ meta: { id: "doc" }, blocks: 42 }),
    ],
  ]),
);
writeFileSync(
  path.join(invalidRoot, "snapshot-invalid.zip"),
  await zipBuffer([["workspace/doc.snapshot.json", "{invalid-json"]]),
);
writeFileSync(
  path.join(invalidRoot, "asset-missing.zip"),
  await zipBuffer([
    [
      "workspace/doc.snapshot.json",
      JSON.stringify({
        meta: { id: "doc" },
        blocks: [
          {
            id: "image",
            flavour: "affine:image",
            props: { sourceId: "missing.png" },
          },
        ],
      }),
    ],
  ]),
);
writeFileSync(
  path.join(invalidRoot, "database-invalid.zip"),
  await zipBuffer([
    [
      "workspace/doc.snapshot.json",
      snapshotJson(documents[0], (value) => {
        value.blocks.find(
          (block) => block.flavour === "affine:database",
        ).props.columns = "invalid";
        return value;
      }),
    ],
    ["assets/asset-logo.png", png],
  ]),
);
writeFileSync(
  path.join(invalidRoot, "database-unsupported.zip"),
  await zipBuffer([
    [
      "workspace/doc.snapshot.json",
      snapshotJson(documents[0], (value) => {
        value.blocks.find(
          (block) => block.flavour === "affine:database",
        ).props.columns[0].type = "unsupported";
        return value;
      }),
    ],
    ["assets/asset-logo.png", png],
  ]),
);
writeFileSync(
  path.join(invalidRoot, "apply-blocked.zip"),
  readFileSync(path.join(invalidRoot, "database-invalid.zip")),
);
writeFileSync(
  path.join(invalidRoot, "archive-limit.zip"),
  await zipBuffer([
    ["workspace/doc.snapshot.json", snapshotJson(documents[0])],
    ["extra/one", "one"],
    ["extra/two", "two"],
  ]),
);
writeUnsupportedSqliteSchema(
  path.join(invalidRoot, "sqlite-schema-unsupported.db"),
);
writeFileSync(
  path.join(invalidRoot, "permission-denied.zip"),
  readFileSync(path.join(fixtureRoot, "workspace-snapshot-valid.zip")),
);
writeFileSync(
  path.join(invalidRoot, "cancelled.zip"),
  readFileSync(path.join(fixtureRoot, "workspace-snapshot-valid.zip")),
);
writeFileSync(
  path.join(invalidRoot, "cleanup-required.zip"),
  readFileSync(path.join(fixtureRoot, "workspace-snapshot-valid.zip")),
);
writeFileSync(
  path.join(invalidRoot, "expired.zip"),
  readFileSync(path.join(fixtureRoot, "workspace-snapshot-valid.zip")),
);
writeFileSync(
  path.join(invalidRoot, "yjs-invalid.myoxus"),
  readFileSync(path.join(fixtureRoot, "workspace-sqlite-v1-valid.myoxus")),
);
corruptFirstYjsUpdate(path.join(invalidRoot, "yjs-invalid.myoxus"));

const diagnosticFixtures = {
  MIX_WORKSPACE_IMPORT_FORMAT_UNSUPPORTED: "invalid/format-unsupported.bin",
  MIX_WORKSPACE_IMPORT_UPLOAD_LIMIT: "invalid/upload-limit.bin",
  MIX_WORKSPACE_IMPORT_ARCHIVE_INVALID: "invalid/archive-invalid.zip",
  MIX_WORKSPACE_IMPORT_ARCHIVE_LIMIT: "invalid/archive-limit.zip",
  MIX_WORKSPACE_IMPORT_SQLITE_INVALID: "invalid/sqlite-invalid.db",
  MIX_WORKSPACE_IMPORT_SQLITE_SCHEMA_UNSUPPORTED:
    "invalid/sqlite-schema-unsupported.db",
  MIX_WORKSPACE_IMPORT_SNAPSHOT_INVALID: "invalid/snapshot-invalid.zip",
  MIX_WORKSPACE_IMPORT_ASSET_MISSING: "invalid/asset-missing.zip",
  MIX_WORKSPACE_IMPORT_DOCUMENT_INVALID: "invalid/document-invalid.zip",
  MIX_WORKSPACE_IMPORT_DATABASE_INVALID: "invalid/database-invalid.zip",
  MIX_WORKSPACE_IMPORT_DATABASE_UNSUPPORTED: "invalid/database-unsupported.zip",
  MIX_WORKSPACE_IMPORT_APPLY_BLOCKED: "invalid/apply-blocked.zip",
  MIX_WORKSPACE_IMPORT_PERMISSION_DENIED: "invalid/permission-denied.zip",
  MIX_WORKSPACE_IMPORT_CANCELLED: "invalid/cancelled.zip",
  MIX_WORKSPACE_IMPORT_CLEANUP_REQUIRED: "invalid/cleanup-required.zip",
  MIX_WORKSPACE_IMPORT_EXPIRED: "invalid/expired.zip",
};

const migrationFixtures = {
  notionHtml: "notion-workspace-html-valid.zip",
  notionMarkdownCsv: "notion-workspace-markdown-csv-valid.zip",
  confluenceHtml: "confluence-space-html-valid.zip",
  confluenceXml: "confluence-space-xml-valid.zip",
};

const securityFixtures = {
  xxeDoctypeBomb: "invalid/confluence-xxe-doctype-bomb.zip",
  archiveDepth2Nested: "invalid/archive-depth2-nested.zip",
  maliciousSvgAsset: "invalid/malicious-svg-asset.zip",
  blockedMimeAsset: "invalid/blocked-mime-asset.zip",
};

const manifest = {
  schemaVersion: 1,
  generatedBy: "build/scripts/test/generate-workspace-import-fixtures.mjs",
  expected: {
    documents: 2,
    assets: 1,
    sourceDatabases: 2,
    databaseReferences: 3,
    rows: 3,
    views: 3,
  },
  diagnosticFixtures,
  migrationFixtures,
  securityFixtures,
  supplementalFixtures: {
    malformedYjs: "invalid/yjs-invalid.myoxus",
  },
  files: {},
};
writeManifest(manifest);

console.log(
  `Generated ${Object.keys(manifest.files).length} workspace import fixtures.`,
);
