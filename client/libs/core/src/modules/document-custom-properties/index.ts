// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

export {
  DocumentPropertiesPanel,
  type DocumentPropertiesPanelProps,
} from "./document-properties-panel";
export { configureDocumentCustomPropertiesModule } from "./module";
export {
  type DocumentCustomPropertiesRecord,
  DocumentCustomPropertiesService,
  type DocumentCustomPropertyItem,
  normalizeAliasList,
  normalizeCustomPropertyKey,
} from "./service";
