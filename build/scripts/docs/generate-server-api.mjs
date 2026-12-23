#!/usr/bin/env node
// SPDX-License-Identifier: AGPL-3.0-or-later

import { readFile, mkdir, writeFile } from "node:fs/promises";
import path from "node:path";
import { parseArgs } from "node:util";
import {
  assertValidSchema,
  buildASTSchema,
  Kind,
  parse,
  print,
  visit,
} from "graphql";
import { format, resolveConfig } from "prettier";

const repoRoot = path.resolve(import.meta.dirname, "../../..");
const outputRoot = path.join(repoRoot, "docs/api/server");
const groups = {
  queries: "Query root",
  mutations: "Mutation root",
  subscriptions: "Subscription root",
  objects: "Objects",
  inputs: "Input objects",
  enums: "Enums",
  unions: "Unions",
  interfaces: "Interfaces",
  scalars: "Scalars",
  directives: "Directives",
};
const kindGroups = {
  [Kind.OBJECT_TYPE_DEFINITION]: "objects",
  [Kind.INPUT_OBJECT_TYPE_DEFINITION]: "inputs",
  [Kind.ENUM_TYPE_DEFINITION]: "enums",
  [Kind.UNION_TYPE_DEFINITION]: "unions",
  [Kind.INTERFACE_TYPE_DEFINITION]: "interfaces",
  [Kind.SCALAR_TYPE_DEFINITION]: "scalars",
  [Kind.DIRECTIVE_DEFINITION]: "directives",
};

// Types explicitly excluded from v1.x public consumer compatibility guarantees
// per docs/api/stability-and-webhooks.md (introspection `__*` types are already
// excluded by the AST filter).
const INTERNAL_DIAGNOSTIC_TYPES = new Set([]);

export function canonicalizeJson(value) {
  if (Array.isArray(value)) return value.map(canonicalizeJson);
  if (value && typeof value === "object") {
    const out = {};
    for (const key of Object.keys(value).sort()) {
      out[key] = canonicalizeJson(value[key]);
    }
    return out;
  }
  return value;
}

function rawGraphqlType(node) {
  if (node.kind === Kind.NON_NULL_TYPE) return `${rawGraphqlType(node.type)}!`;
  if (node.kind === Kind.LIST_TYPE) return `[${rawGraphqlType(node.type)}]`;
  return node.name.value;
}

function isDeprecatedNode(node) {
  return Boolean(
    node.directives?.some((directive) => directive.name.value === "deprecated"),
  );
}

/**
 * Extract the deterministic machine-readable GraphQL structural contract
 * (`server/crates/contracts/inventory/graphql_contract.json`) consumed by the
 * zero-dependency breaking-change diff gate.
 */
export function buildGraphqlContract(source) {
  const byName = (a, b) => {
    const left = a.name?.value ?? a.kind;
    const right = b.name?.value ?? b.kind;
    return left < right ? -1 : left > right ? 1 : 0;
  };
  const ast = visit(parse(source), {
    leave(node) {
      const sorted = { ...node };
      for (const key of [
        "definitions",
        "fields",
        "arguments",
        "values",
        "types",
        "interfaces",
      ]) {
        if (Array.isArray(node[key]) && node.kind !== Kind.LIST) {
          sorted[key] = [...node[key]].sort(byName);
        }
      }
      return sorted;
    },
  });
  const schema = buildASTSchema(ast);
  assertValidSchema(schema);
  const kindMap = {
    [Kind.OBJECT_TYPE_DEFINITION]: "OBJECT",
    [Kind.INPUT_OBJECT_TYPE_DEFINITION]: "INPUT_OBJECT",
    [Kind.ENUM_TYPE_DEFINITION]: "ENUM",
    [Kind.UNION_TYPE_DEFINITION]: "UNION",
    [Kind.INTERFACE_TYPE_DEFINITION]: "INTERFACE",
    [Kind.SCALAR_TYPE_DEFINITION]: "SCALAR",
  };
  const types = {};
  for (const def of ast.definitions) {
    const contractKind = kindMap[def.kind];
    if (!contractKind) continue;
    const name = def.name.value;
    if (name.startsWith("__")) continue;
    const entry = {
      kind: contractKind,
      scope: INTERNAL_DIAGNOSTIC_TYPES.has(name)
        ? "internal_diagnostic"
        : "public",
    };
    if (contractKind === "ENUM") {
      entry.values = (def.values ?? []).map((v) => ({
        name: v.name.value,
        deprecated: isDeprecatedNode(v),
      }));
    } else if (contractKind === "UNION") {
      entry.possibleTypes = (def.types ?? []).map((t) => t.name.value);
    } else if (contractKind === "INPUT_OBJECT") {
      const fields = {};
      for (const field of def.fields ?? []) {
        fields[field.name.value] = {
          type: rawGraphqlType(field.type),
          hasDefault: field.defaultValue !== undefined,
          deprecated: isDeprecatedNode(field),
        };
      }
      entry.fields = fields;
    } else if (contractKind === "OBJECT" || contractKind === "INTERFACE") {
      if (def.interfaces?.length) {
        entry.interfaces = def.interfaces.map((iface) => iface.name.value);
      }
      const fields = {};
      for (const field of def.fields ?? []) {
        const args = {};
        for (const arg of field.arguments ?? []) {
          args[arg.name.value] = {
            type: rawGraphqlType(arg.type),
            hasDefault: arg.defaultValue !== undefined,
            deprecated: isDeprecatedNode(arg),
          };
        }
        fields[field.name.value] = {
          type: rawGraphqlType(field.type),
          deprecated: isDeprecatedNode(field),
          ...(Object.keys(args).length ? { args } : {}),
        };
      }
      entry.fields = fields;
    }
    types[name] = entry;
  }
  return canonicalizeJson({
    schemaVersion: 1,
    roots: {
      query: schema.getQueryType()?.name ?? null,
      mutation: schema.getMutationType()?.name ?? null,
      subscription: schema.getSubscriptionType()?.name ?? null,
    },
    types,
  });
}

const MCP_CATALOG_BEGIN =
  "<!-- BEGIN GENERATED MCP TOOL CATALOG (build/scripts/docs/generate-server-api.sh) -->";
const MCP_CATALOG_END = "<!-- END GENERATED MCP TOOL CATALOG -->";

const MCP_DOMAIN_LABELS = {
  blob: "Blobs & Assets",
  calendar_account: "Calendar",
  calendar_event: "Calendar",
  calendar_event_tag: "Calendar",
  comment: "Comments & Notifications",
  database: "Databases & Tasks",
  database_row: "Databases & Tasks",
  diagram: "Diagrams & Presentations",
  diagram_template: "Diagrams & Presentations",
  document: "Documents & Versions",
  document_audit: "Documents & Versions",
  document_graph: "Document Graph & Discovery",
  document_metadata: "Metadata & Tags",
  document_tag: "Metadata & Tags",
  document_template: "Templates & PDF Export",
  document_version: "Documents & Versions",
  folder: "Folders & Structure",
  folder_entry: "Folders & Structure",
  folder_overview: "Folders & Structure",
  git_sync: "Git Sync & OKF",
  notification: "Comments & Notifications",
  okf: "Git Sync & OKF",
  organization: "Users & Organization",
  organization_unit: "Users & Organization",
  organization_unit_member: "Users & Organization",
  pdf_export_job: "Templates & PDF Export",
  presentation_template: "Diagrams & Presentations",
  template: "Templates & PDF Export",
  transcription: "Blobs & Assets",
  user: "Users & Organization",
  user_preferences: "Users & Organization",
  workbook: "Workbooks & /calc",
  workspace: "Workspaces & Branding",
  workspace_automation: "Workspace Automations",
  workspace_automation_run: "Workspace Automations",
  workspace_content_operation: "Workspaces & Branding",
  workspace_tag: "Metadata & Tags",
};

function domainLabelForTool(tool) {
  if (tool.name.startsWith("presentation_")) return "Diagrams & Presentations";
  if (tool.name.startsWith("comment_")) return "Comments & Notifications";
  if (tool.name.startsWith("okf_")) return "Git Sync & OKF";
  const mapped = MCP_DOMAIN_LABELS[tool.targetType];
  if (mapped) return mapped;
  return String(tool.targetType ?? "Other")
    .split("_")
    .map((part) => (part ? part[0].toUpperCase() + part.slice(1) : ""))
    .join(" ");
}

/**
 * Render the deterministic domain-grouped MCP tool catalog section for
 * `docs/ops/integrations/mcp/README.md` directly from `mcp_tools.json`.
 */
export function renderMcpToolCatalogMarkdown(mcpCatalog) {
  const tools = [...(mcpCatalog.tools ?? [])].sort((a, b) =>
    a.name < b.name ? -1 : a.name > b.name ? 1 : 0,
  );
  const readCount = tools.filter((t) => t.access === "read").length;
  const writeCount = tools.length - readCount;
  const scopeCount = (mcpCatalog.scopes ?? []).length;

  const grouped = new Map();
  for (const tool of tools) {
    const domain = domainLabelForTool(tool);
    if (!grouped.has(domain)) grouped.set(domain, []);
    grouped.get(domain).push(tool);
  }
  const domains = [...grouped.keys()].sort((a, b) =>
    a < b ? -1 : a > b ? 1 : 0,
  );

  const summaryRows = domains.map((domain) => {
    const items = grouped.get(domain);
    const reads = items.filter((t) => t.access === "read").length;
    const writes = items.length - reads;
    const scopes = [...new Set(items.map((t) => t.requiredScope))]
      .sort()
      .map((s) => `\`${s}\``)
      .join(", ");
    return [
      `**${domain}**`,
      String(items.length),
      `${reads}R / ${writes}W`,
      scopes,
    ];
  });

  const detailBlocks = domains.map((domain) => {
    const items = grouped.get(domain);
    const readTools = items
      .filter((t) => t.access === "read")
      .map((t) => `\`${t.name}\``);
    const writeTools = items
      .filter((t) => t.access !== "read")
      .map((t) => `\`${t.name}\``);
    const lines = [
      `<details>`,
      `<summary><strong>${domain}</strong> (${items.length} tools)</summary>`,
      "",
    ];
    if (readTools.length) {
      lines.push(`- **Read (${readTools.length}):** ${readTools.join(", ")}`);
    }
    if (writeTools.length) {
      lines.push(
        `- **Write (${writeTools.length}):** ${writeTools.join(", ")}`,
      );
    }
    lines.push("", `</details>`);
    return lines.join("\n");
  });

  return [
    MCP_CATALOG_BEGIN,
    `The active Rust \`TOOL_REGISTRY\` exposes **${tools.length} tools** (${readCount} read, ${writeCount} write) across **${scopeCount} canonical OAuth scopes**. This table and tool index are generated automatically from \`server/crates/contracts/inventory/mcp_tools.json\` by \`build/scripts/docs/generate-server-api.sh\`.`,
    "",
    table(["Domain", "Tools", "Read / Write", "Required scopes"], summaryRows),
    ...detailBlocks,
    MCP_CATALOG_END,
  ].join("\n");
}

export function syncGeneratedMcpCatalog(docText, mcpCatalog) {
  const start = docText.indexOf(MCP_CATALOG_BEGIN);
  const end = docText.indexOf(MCP_CATALOG_END);
  if (start === -1 || end === -1 || end < start) {
    throw new Error(
      `Missing MCP tool catalog markers (${MCP_CATALOG_BEGIN} ... ${MCP_CATALOG_END})`,
    );
  }
  const rendered = renderMcpToolCatalogMarkdown(mcpCatalog);
  return (
    docText.slice(0, start) +
    rendered +
    docText.slice(end + MCP_CATALOG_END.length)
  );
}

// Descriptions are optional commentary, not the executable contract. Do not
// publish private-document references or internal work-item narratives.
const internalCommentary =
  /(?:\b(?:docs\/dev|todo|learnings)\/|\b(?:AGENTS|[\w-]+-done)\.md\b|\bP(?:\d|-[A-Z])[\w/{},-]*\b)/;

function plain(value = "") {
  return value
    .replaceAll("&", "&amp;")
    .replaceAll("<", "&lt;")
    .replaceAll(">", "&gt;")
    .replaceAll("|", "&#124;")
    .replace(/[\\`*_[\]]/g, "\\$&")
    .replace(/\s+/g, " ")
    .trim();
}

function table(headers, rows) {
  return [
    "<!-- prettier-ignore -->",
    "",
    `| ${headers.join(" | ")} |`,
    `| ${headers.map(() => "---").join(" | ")} |`,
    ...rows.map((row) => `| ${row.join(" | ")} |`),
    "",
  ].join("\n");
}

function details(node) {
  const deprecated = node.directives?.find(
    (directive) => directive.name.value === "deprecated",
  );
  const reason = deprecated?.arguments?.find(
    (argument) => argument.name.value === "reason",
  )?.value.value;
  return [
    plain(node.description?.value),
    deprecated
      ? `**Deprecated:** ${plain(reason ?? "No longer supported")}`
      : "",
  ]
    .filter(Boolean)
    .join(" ");
}

export async function generateArtifacts(source) {
  const byName = (a, b) => {
    const left = a.name?.value ?? a.kind;
    const right = b.name?.value ?? b.kind;
    return left < right ? -1 : left > right ? 1 : 0;
  };
  const ast = visit(parse(source), {
    StringValue(node, key) {
      if (key === "description" && internalCommentary.test(node.value)) {
        return null;
      }
    },
    leave(node) {
      const sorted = { ...node };
      for (const key of [
        "definitions",
        "fields",
        "arguments",
        "values",
        "types",
        "interfaces",
      ]) {
        if (Array.isArray(node[key]) && node.kind !== Kind.LIST) {
          sorted[key] = [...node[key]].sort(byName);
        }
      }
      return sorted;
    },
  });
  const schema = buildASTSchema(ast);
  assertValidSchema(schema);
  // Print the AST, not printSchema(schema): custom directive applications must
  // survive alongside OneOf, descriptions, defaults and deprecation reasons.
  const sdl = await format(print(ast) + "\n", { parser: "graphql" });
  const definitions = ast.definitions.filter(
    (definition) => kindGroups[definition.kind],
  );
  const roots = new Map(
    [
      [schema.getQueryType()?.name, "queries"],
      [schema.getMutationType()?.name, "mutations"],
      [schema.getSubscriptionType()?.name, "subscriptions"],
    ].filter(([name]) => name),
  );
  const groupOf = (definition) =>
    roots.get(definition.name.value) ?? kindGroups[definition.kind];
  const destination = (definition) =>
    `./${groupOf(definition)}.md#${definition.name.value.toLowerCase()}`;
  const destinations = new Map(
    definitions
      .filter((definition) => definition.kind !== Kind.DIRECTIVE_DEFINITION)
      .map((definition) => [definition.name.value, destination(definition)]),
  );
  const link = (name) =>
    destinations.has(name)
      ? `[${name}](${destinations.get(name)})`
      : `\`${name}\``;
  const type = (node) => {
    if (node.kind === Kind.NON_NULL_TYPE) return `${type(node.type)}!`;
    if (node.kind === Kind.LIST_TYPE) return `\\[${type(node.type)}\\]`;
    return link(node.name.value);
  };
  const defaultValue = (node) =>
    node.defaultValue === undefined
      ? ""
      : ` = ${plain(print(node.defaultValue))}`;
  const argumentsText = (args = []) =>
    args
      .map(
        (arg) =>
          `\`${arg.name.value}\`: ${type(arg.type)}${defaultValue(arg)}${details(arg) ? ` — ${details(arg)}` : ""}`,
      )
      .join("<br>");

  const files = new Map([["schema.graphql", sdl]]);
  const pages = [];
  for (const [group, title] of Object.entries(groups)) {
    const members = definitions.filter(
      (definition) => groupOf(definition) === group,
    );
    pages.push([`[${title}](./${group}.md)`, String(members.length)]);
    const sections = [
      `# ${title}`,
      "[Documentation](../../../README.md) / [API](../../README.md) / [Server API](../README.md) / [Schema reference](./README.md)",
      "This page lists the compiled schema definitions for this section. Use the type links to follow related fields and inputs.",
      "<!-- Generated by build/scripts/docs/generate-server-api.sh. -->",
    ];
    if (members.length === 0) sections.push("None defined in this schema.");
    for (const definition of members) {
      sections.push(`## ${definition.name.value}`);
      if (definition.description)
        sections.push(plain(definition.description.value));
      if (
        definition.directives?.some(
          (directive) => directive.name.value === "oneOf",
        )
      ) {
        sections.push(
          "**OneOf input:** supply exactly one field with a non-null value.",
        );
      }
      if (definition.interfaces?.length) {
        sections.push(
          `Implements: ${definition.interfaces.map((item) => link(item.name.value)).join(", ")}.`,
        );
      }
      if (definition.fields?.length) {
        const input = definition.kind === Kind.INPUT_OBJECT_TYPE_DEFINITION;
        sections.push(
          table(
            input
              ? ["Field", "Type", "Default", "Description"]
              : ["Field and return type", "Arguments and description"],
            definition.fields.map((field) =>
              input
                ? [
                    `\`${field.name.value}\``,
                    type(field.type),
                    defaultValue(field),
                    details(field),
                  ]
                : [
                    `\`${field.name.value}\`<br>${type(field.type)}`,
                    [argumentsText(field.arguments), details(field)]
                      .filter(Boolean)
                      .join("<br><br>"),
                  ],
            ),
          ),
        );
      }
      if (definition.values) {
        sections.push(
          table(
            ["Value", "Description"],
            definition.values.map((value) => [
              `\`${value.name.value}\``,
              details(value),
            ]),
          ),
        );
      }
      if (definition.types) {
        sections.push(
          `Possible types: ${definition.types.map((item) => link(item.name.value)).join(", ")}.`,
        );
      }
      if (definition.kind === Kind.DIRECTIVE_DEFINITION) {
        sections.push(
          `Locations: ${definition.locations.map((item) => `\`${item.value}\``).join(", ")}.`,
        );
        if (definition.repeatable)
          sections.push("This directive is repeatable.");
        if (definition.arguments?.length)
          sections.push(argumentsText(definition.arguments));
      }
    }
    files.set(
      `graphql/${group}.md`,
      await format(sections.join("\n\n") + "\n", { parser: "markdown" }),
    );
  }
  const index = [
    "# GraphQL schema reference",
    "[Documentation](../../../README.md) / [API](../../README.md) / [Server API](../README.md)",
    "<!-- Generated by build/scripts/docs/generate-server-api.sh. -->",
    "[Machine-readable SDL](../schema.graphql)",
    "This reference describes the compiled server schema. A trailing `!` means non-null; brackets denote a list. An omitted default differs from an explicit `null` default. Authorization and runtime validation remain server-enforced and cannot be inferred from type signatures alone.",
    "## Sections",
    table(["Reference", "Types / directives"], pages),
    "## Type index",
    table(
      ["Name", "Kind"],
      definitions.map((definition) => [
        `[${definition.name.value}](${destination(definition)})`,
        groups[groupOf(definition)],
      ]),
    ),
  ].join("\n\n");
  files.set(
    "graphql/README.md",
    await format(index + "\n", { parser: "markdown" }),
  );
  return files;
}

async function main() {
  const { values } = parseArgs({
    options: {
      schema: { type: "string" },
      "mcp-tools": { type: "string" },
      "mcp-doc": { type: "string" },
      output: { type: "string", default: outputRoot },
      "contracts-output": { type: "string" },
      check: { type: "boolean", default: false },
    },
  });
  if (!values.schema)
    throw new Error(
      "Usage: node build/scripts/docs/generate-server-api.mjs --schema <SDL file> [--mcp-tools <JSON file>] [--mcp-doc <README path>] [--output <directory>] [--contracts-output <directory>] [--check]",
    );
  const sdlSource = await readFile(values.schema, "utf8");
  const files = await generateArtifacts(sdlSource);
  const targets = [...files.entries()].map(([name, content]) => ({
    label: name,
    destination: path.join(values.output, name),
    content,
  }));
  const mcpCanonical = values["mcp-tools"]
    ? canonicalizeJson(JSON.parse(await readFile(values["mcp-tools"], "utf8")))
    : null;
  if (values["contracts-output"]) {
    const graphqlContract = await format(
      JSON.stringify(buildGraphqlContract(sdlSource), null, 2),
      { parser: "json" },
    );
    targets.push({
      label: "server/crates/contracts/inventory/graphql_contract.json",
      destination: path.join(
        values["contracts-output"],
        "graphql_contract.json",
      ),
      content: graphqlContract,
    });
    if (mcpCanonical) {
      const mcpContract = await format(JSON.stringify(mcpCanonical, null, 2), {
        parser: "json",
      });
      targets.push({
        label: "server/crates/contracts/inventory/mcp_tools.json",
        destination: path.join(values["contracts-output"], "mcp_tools.json"),
        content: mcpContract,
      });
    }
  }
  if (values["mcp-doc"] && mcpCanonical) {
    const currentDoc = await readFile(values["mcp-doc"], "utf8");
    const docPrettierOptions =
      (await resolveConfig(values["mcp-doc"], { editorconfig: true })) ?? {};
    const updatedDoc = await format(
      syncGeneratedMcpCatalog(currentDoc, mcpCanonical),
      { ...docPrettierOptions, parser: "markdown" },
    );
    targets.push({
      label: path.relative(repoRoot, values["mcp-doc"]) || values["mcp-doc"],
      destination: values["mcp-doc"],
      content: updatedDoc,
    });
  }
  const drift = [];
  for (const { label, destination, content } of targets) {
    if (values.check) {
      let existing;
      try {
        existing = await readFile(destination, "utf8");
      } catch (error) {
        if (error.code !== "ENOENT") throw error;
      }
      if (existing !== content) drift.push(label);
    } else {
      await mkdir(path.dirname(destination), { recursive: true });
      await writeFile(destination, content);
    }
  }
  if (drift.length) {
    throw new Error(
      `Generated API documentation or contracts differ: ${drift.join(", ")}. Run build/scripts/docs/generate-server-api.sh and commit the results.`,
    );
  }
  console.log(
    `${values.check ? "Verified" : "Generated"} ${targets.length} server API documentation and contract artifacts.`,
  );
}

if (process.argv[1] && path.resolve(process.argv[1]) === import.meta.filename) {
  await main();
}
