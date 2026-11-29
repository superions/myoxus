// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

/**
 * Structure tree — public AGPL exports for workspace folder hierarchy surfaces.
 *
 * - **`StructureTreeOrganizeTree`** — data-driven workspace folder hierarchy.
 * - **`StructureTreeRoot`** / **`StructureTreeNode`** — generic tree shell & row.
 * - **`StructureTreeContext`** — React context carrying shared tree state.
 * - **Types** — `BaseStructureTreeNodeProps`, `StructureTreeNodeIcon`,
 *   `NodeOperation` preserved for desktop and mobile tree consumers.
 */
export { StructureTreeOrganizeTree } from "./organize-tree";
export {
  type BaseStructureTreeNodeProps,
  type NodeOperation,
  StructureTreeContext,
  type StructureTreeNodeIcon,
} from "./tree-model";
export { StructureTreeNode, StructureTreeRoot } from "./tree-row";
