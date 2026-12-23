#!/usr/bin/env node
// SPDX-License-Identifier: AGPL-3.0-or-later

/**
 * Zero-dependency (Node 26 built-ins only) structural breaking-change diff gate
 * comparing committed v1 API/MCP baselines against current generated contracts
 * in `server/crates/contracts/inventory/`.
 */

import { readFileSync } from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { parseArgs } from "node:util";

/**
 * Parse a canonical GraphQL type expression (`T`, `T!`, `[T]`, `[T!]!`, nested lists)
 * into a structured AST without external dependencies.
 */
export function parseGraphqlType(raw) {
  if (typeof raw !== "string" || !raw.trim()) {
    throw new Error(`Invalid GraphQL type string: ${String(raw)}`);
  }
  const s = raw.trim();
  if (s.endsWith("!")) {
    return { kind: "NON_NULL", ofType: parseGraphqlType(s.slice(0, -1)) };
  }
  if (s.startsWith("[") && s.endsWith("]")) {
    return { kind: "LIST", ofType: parseGraphqlType(s.slice(1, -1)) };
  }
  if (!/^[A-Za-z_][A-Za-z0-9_]*$/.test(s)) {
    throw new Error(`Unsupported GraphQL type syntax: ${raw}`);
  }
  return { kind: "NAMED", name: s };
}

export function isNonNullType(typeString) {
  return parseGraphqlType(typeString).kind === "NON_NULL";
}

/**
 * Covariant compatibility for output positions (field return types):
 * - Narrowing nullability (`T` -> `T!`) is safe.
 * - Widening nullability (`T!` -> `T`) is BREAKING.
 * - Changing named type or list nesting is BREAKING.
 */
export function isOutputTypeCompatible(baselineTypeStr, currentTypeStr) {
  const base = parseGraphqlType(baselineTypeStr);
  const curr = parseGraphqlType(currentTypeStr);
  return checkOutputAst(base, curr);
}

function checkOutputAst(base, curr) {
  if (base.kind === "NON_NULL") {
    if (curr.kind !== "NON_NULL") return false;
    return checkOutputAst(base.ofType, curr.ofType);
  }
  // Baseline is nullable: current may be non-null (narrowing is safe) or nullable.
  const unwrappedCurr = curr.kind === "NON_NULL" ? curr.ofType : curr;
  if (base.kind === "LIST") {
    if (unwrappedCurr.kind !== "LIST") return false;
    return checkOutputAst(base.ofType, unwrappedCurr.ofType);
  }
  return unwrappedCurr.kind === "NAMED" && base.name === unwrappedCurr.name;
}

/**
 * Contravariant compatibility for input positions (arguments and input object fields):
 * - Widening nullability (`T!` -> `T`) is safe.
 * - Narrowing nullability (`T` -> `T!`) is BREAKING.
 * - Changing named type or list nesting is BREAKING.
 */
export function isInputTypeCompatible(baselineTypeStr, currentTypeStr) {
  const base = parseGraphqlType(baselineTypeStr);
  const curr = parseGraphqlType(currentTypeStr);
  return checkInputAst(base, curr);
}

function checkInputAst(base, curr) {
  if (curr.kind === "NON_NULL") {
    if (base.kind !== "NON_NULL") return false;
    return checkInputAst(base.ofType, curr.ofType);
  }
  // Current is nullable: baseline may be non-null (widening is safe) or nullable.
  const unwrappedBase = base.kind === "NON_NULL" ? base.ofType : base;
  if (curr.kind === "LIST") {
    if (unwrappedBase.kind !== "LIST") return false;
    return checkInputAst(unwrappedBase.ofType, curr.ofType);
  }
  return unwrappedBase.kind === "NAMED" && unwrappedBase.name === curr.name;
}

/**
 * Compare two GraphQL structural contract objects (`graphql_v1_baseline.json` vs `graphql_contract.json`).
 * Returns an array of human-readable breaking-change finding strings (empty = compatible).
 */
export function diffGraphqlContracts(baseline, current) {
  const findings = [];
  if (!baseline?.types || !current?.types) {
    throw new Error("GraphQL contracts must contain a 'types' map");
  }

  for (const rootKey of ["query", "mutation", "subscription"]) {
    const baseRoot = baseline.roots?.[rootKey] ?? null;
    const currRoot = current.roots?.[rootKey] ?? null;
    if (baseRoot && baseRoot !== currRoot) {
      findings.push(
        `graphql: root ${rootKey} type changed from ${baseRoot} to ${currRoot ?? "null"}`,
      );
    }
  }

  for (const [typeName, baseType] of Object.entries(baseline.types)) {
    if (baseType.scope === "internal_diagnostic") continue;
    const currType = current.types[typeName];
    if (!currType) {
      findings.push(`graphql: removed type ${typeName} (${baseType.kind})`);
      continue;
    }
    if (currType.scope === "internal_diagnostic") {
      findings.push(
        `graphql: type ${typeName} moved from public contract to internal_diagnostic`,
      );
      continue;
    }
    if (baseType.kind !== currType.kind) {
      findings.push(
        `graphql: type ${typeName} changed kind from ${baseType.kind} to ${currType.kind}`,
      );
      continue;
    }

    if (baseType.kind === "ENUM") {
      const currValues = new Set((currType.values ?? []).map((v) => v.name));
      for (const value of baseType.values ?? []) {
        if (!currValues.has(value.name)) {
          findings.push(
            `graphql: removed enum value ${typeName}.${value.name}`,
          );
        }
      }
      continue;
    }

    if (baseType.kind === "UNION") {
      const currMembers = new Set(currType.possibleTypes ?? []);
      for (const member of baseType.possibleTypes ?? []) {
        if (!currMembers.has(member)) {
          findings.push(`graphql: removed union member ${typeName}.${member}`);
        }
      }
      continue;
    }

    if (baseType.kind === "INPUT_OBJECT") {
      const baseFields = baseType.fields ?? {};
      const currFields = currType.fields ?? {};
      for (const [fieldName, baseField] of Object.entries(baseFields)) {
        const currField = currFields[fieldName];
        if (!currField) {
          findings.push(
            `graphql: removed input field ${typeName}.${fieldName}`,
          );
          continue;
        }
        if (!isInputTypeCompatible(baseField.type, currField.type)) {
          findings.push(
            `graphql: incompatible input field type ${typeName}.${fieldName} (${baseField.type} -> ${currField.type})`,
          );
        }
        if (
          baseField.hasDefault &&
          !currField.hasDefault &&
          isNonNullType(currField.type)
        ) {
          findings.push(
            `graphql: removed default from non-null input field ${typeName}.${fieldName} (${currField.type})`,
          );
        }
      }
      for (const [fieldName, currField] of Object.entries(currFields)) {
        if (Object.hasOwn(baseFields, fieldName)) continue;
        if (isNonNullType(currField.type) && !currField.hasDefault) {
          findings.push(
            `graphql: added required non-null input field without default ${typeName}.${fieldName}: ${currField.type}`,
          );
        }
      }
      continue;
    }

    if (baseType.kind === "OBJECT" || baseType.kind === "INTERFACE") {
      const currIfaces = new Set(currType.interfaces ?? []);
      for (const iface of baseType.interfaces ?? []) {
        if (!currIfaces.has(iface)) {
          findings.push(
            `graphql: ${typeName} no longer implements interface ${iface}`,
          );
        }
      }
      const baseFields = baseType.fields ?? {};
      const currFields = currType.fields ?? {};
      for (const [fieldName, baseField] of Object.entries(baseFields)) {
        const currField = currFields[fieldName];
        if (!currField) {
          findings.push(`graphql: removed field ${typeName}.${fieldName}`);
          continue;
        }
        if (!isOutputTypeCompatible(baseField.type, currField.type)) {
          findings.push(
            `graphql: incompatible output field type ${typeName}.${fieldName} (${baseField.type} -> ${currField.type})`,
          );
        }
        const baseArgs = baseField.args ?? {};
        const currArgs = currField.args ?? {};
        for (const [argName, baseArg] of Object.entries(baseArgs)) {
          const currArg = currArgs[argName];
          if (!currArg) {
            findings.push(
              `graphql: removed argument ${typeName}.${fieldName}(${argName})`,
            );
            continue;
          }
          if (!isInputTypeCompatible(baseArg.type, currArg.type)) {
            findings.push(
              `graphql: incompatible argument type ${typeName}.${fieldName}(${argName}: ${baseArg.type} -> ${currArg.type})`,
            );
          }
          if (
            baseArg.hasDefault &&
            !currArg.hasDefault &&
            isNonNullType(currArg.type)
          ) {
            findings.push(
              `graphql: removed default from non-null argument ${typeName}.${fieldName}(${argName}: ${currArg.type})`,
            );
          }
        }
        for (const [argName, currArg] of Object.entries(currArgs)) {
          if (Object.hasOwn(baseArgs, argName)) continue;
          if (isNonNullType(currArg.type) && !currArg.hasDefault) {
            findings.push(
              `graphql: added required non-null argument without default ${typeName}.${fieldName}(${argName}: ${currArg.type})`,
            );
          }
        }
      }
    }
  }

  return findings;
}

function normalizedJsonTypes(schema) {
  if (!schema || typeof schema !== "object") return null;
  if (typeof schema.type === "string") return new Set([schema.type]);
  if (Array.isArray(schema.type)) return new Set(schema.type);
  return null;
}

function checkMcpInputProperties(
  toolName,
  prefix,
  baseSchema,
  currSchema,
  findings,
) {
  const baseProps = baseSchema?.properties ?? {};
  const currProps = currSchema?.properties ?? {};
  const baseRequired = new Set(baseSchema?.required ?? []);
  const currRequired = new Set(currSchema?.required ?? []);

  for (const reqKey of currRequired) {
    if (!baseRequired.has(reqKey)) {
      findings.push(
        `mcp: tool ${toolName} added newly required input parameter ${prefix}${reqKey}`,
      );
    }
  }

  for (const [propName, baseProp] of Object.entries(baseProps)) {
    const currProp = currProps[propName];
    if (!currProp) {
      findings.push(
        `mcp: tool ${toolName} removed input parameter ${prefix}${propName}`,
      );
      continue;
    }
    const baseTypes = normalizedJsonTypes(baseProp);
    const currTypes = normalizedJsonTypes(currProp);
    if (baseTypes && currTypes) {
      for (const allowedType of baseTypes) {
        if (!currTypes.has(allowedType)) {
          findings.push(
            `mcp: tool ${toolName} narrowed input type for ${prefix}${propName} (dropped ${allowedType})`,
          );
        }
      }
    }
    if (baseProp?.properties && currProp?.properties) {
      checkMcpInputProperties(
        toolName,
        `${prefix}${propName}.`,
        baseProp,
        currProp,
        findings,
      );
    }
  }
}

function checkMcpOutputProperties(
  toolName,
  prefix,
  baseSchema,
  currSchema,
  findings,
) {
  const baseProps = baseSchema?.properties ?? {};
  const currProps = currSchema?.properties ?? {};
  const baseRequired = new Set(baseSchema?.required ?? []);
  const currRequired = new Set(currSchema?.required ?? []);

  for (const reqKey of baseRequired) {
    if (!currRequired.has(reqKey)) {
      findings.push(
        `mcp: tool ${toolName} dropped required output property ${prefix}${reqKey}`,
      );
    }
  }

  for (const [propName, baseProp] of Object.entries(baseProps)) {
    const currProp = currProps[propName];
    if (!currProp) {
      findings.push(
        `mcp: tool ${toolName} removed output property ${prefix}${propName}`,
      );
      continue;
    }
    const baseTypes = normalizedJsonTypes(baseProp);
    const currTypes = normalizedJsonTypes(currProp);
    if (baseTypes && currTypes) {
      // Output widening (adding a new type like null that baseline did not emit) is breaking.
      for (const emittedType of currTypes) {
        if (!baseTypes.has(emittedType)) {
          findings.push(
            `mcp: tool ${toolName} widened output type for ${prefix}${propName} (added ${emittedType})`,
          );
        }
      }
    }
    if (baseProp?.properties && currProp?.properties) {
      checkMcpOutputProperties(
        toolName,
        `${prefix}${propName}.`,
        baseProp,
        currProp,
        findings,
      );
    }
  }
}

/**
 * Compare two MCP tool catalog contracts (`mcp_v1_baseline.json` vs `mcp_tools.json`).
 * Returns an array of breaking-change finding strings (empty = compatible).
 */
export function diffMcpToolContracts(baseline, current) {
  const findings = [];
  if (!Array.isArray(baseline?.tools) || !Array.isArray(current?.tools)) {
    throw new Error("MCP tool contracts must contain a 'tools' array");
  }

  const currProtocols = new Set(current.protocolVersions ?? []);
  for (const protocol of baseline.protocolVersions ?? []) {
    if (!currProtocols.has(protocol)) {
      findings.push(`mcp: removed supported protocol version ${protocol}`);
    }
  }

  const currScopes = new Set(current.scopes ?? []);
  for (const scope of baseline.scopes ?? []) {
    if (!currScopes.has(scope)) {
      findings.push(`mcp: removed canonical OAuth scope ${scope}`);
    }
  }

  const currentTools = new Map(current.tools.map((tool) => [tool.name, tool]));
  for (const baseTool of baseline.tools) {
    const currTool = currentTools.get(baseTool.name);
    if (!currTool) {
      findings.push(`mcp: removed tool ${baseTool.name}`);
      continue;
    }
    if (baseTool.requiredScope !== currTool.requiredScope) {
      findings.push(
        `mcp: tool ${baseTool.name} changed required OAuth scope (${baseTool.requiredScope} -> ${currTool.requiredScope})`,
      );
    }
    if (baseTool.access === "read" && currTool.access !== "read") {
      findings.push(
        `mcp: tool ${baseTool.name} changed access from read to ${currTool.access}`,
      );
    }
    checkMcpInputProperties(
      baseTool.name,
      "",
      baseTool.inputSchema,
      currTool.inputSchema,
      findings,
    );
    checkMcpOutputProperties(
      baseTool.name,
      "",
      baseTool.outputSchema,
      currTool.outputSchema,
      findings,
    );
  }

  return findings;
}

export function verifyContractFiles({
  graphqlBaseline,
  graphqlCurrent,
  mcpBaseline,
  mcpCurrent,
}) {
  const gqlBase = JSON.parse(readFileSync(graphqlBaseline, "utf8"));
  const gqlCurr = JSON.parse(readFileSync(graphqlCurrent, "utf8"));
  const mcpBase = JSON.parse(readFileSync(mcpBaseline, "utf8"));
  const mcpCurr = JSON.parse(readFileSync(mcpCurrent, "utf8"));
  return [
    ...diffGraphqlContracts(gqlBase, gqlCurr),
    ...diffMcpToolContracts(mcpBase, mcpCurr),
  ];
}

function main() {
  const started = Date.now();
  const root = process.cwd();
  const defaultInventory = path.join(root, "server/crates/contracts/inventory");
  const { values } = parseArgs({
    options: {
      "graphql-baseline": {
        type: "string",
        default: path.join(defaultInventory, "graphql_v1_baseline.json"),
      },
      "graphql-current": {
        type: "string",
        default: path.join(defaultInventory, "graphql_contract.json"),
      },
      "mcp-baseline": {
        type: "string",
        default: path.join(defaultInventory, "mcp_v1_baseline.json"),
      },
      "mcp-current": {
        type: "string",
        default: path.join(defaultInventory, "mcp_tools.json"),
      },
    },
  });

  const findings = verifyContractFiles({
    graphqlBaseline: values["graphql-baseline"],
    graphqlCurrent: values["graphql-current"],
    mcpBaseline: values["mcp-baseline"],
    mcpCurrent: values["mcp-current"],
  });
  for (const finding of findings) {
    console.error(`[BREAKING] ${finding}`);
  }
  const elapsed = Date.now() - started;
  if (findings.length > 0) {
    console.error(
      `API/MCP breaking-change gate failed with ${findings.length} finding(s) in ${elapsed} ms.`,
    );
    process.exitCode = 1;
    return;
  }
  console.log(
    `API/MCP breaking-change gate passed (0 breaking changes, ${elapsed} ms).`,
  );
}

if (
  process.argv[1] &&
  path.resolve(process.argv[1]) === fileURLToPath(import.meta.url)
) {
  main();
}
