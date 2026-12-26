// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

import type {
  GroupByParams,
  OrderByParams,
} from "@myoxus/core/modules/collection-rules/types";
import type { DocCustomPropertyInfo } from "@myoxus/core/modules/db";
import type { DocRecord } from "@myoxus/core/modules/doc";
import { WorkspaceLocalState } from "@myoxus/core/modules/workspace";
import { LiveData, useService } from "@myoxus/infra";
import { createContext, useCallback, useState } from "react";

import { SystemPropertyTypes } from "../../system-property-types";

export type DocListItemView = "grid" | "list" | "masonry";
export type AllContentView = DocListItemView | "graph";
export type ExplorerPreviewSize = "compact" | "large" | "normal";
export type AllDocsViewMode = DocListItemView;
export type ExplorerListDensity = "compact" | "medium" | "regular";

export interface DocExplorerRowView {
  readonly view: "card" | "list";
  readonly density?: ExplorerListDensity;
}

/**
 * Lightweight presentation context provided by `DocProperties` so individual
 * property cells (`controls.tsx`, `folder-path.tsx`) adapt between single-row
 * truncating list pills and multi-line card layouts without changing property
 * registry signatures.
 */
export const DocExplorerRowViewContext = createContext<DocExplorerRowView>({
  view: "list",
});

const BOOL_PREF_KEYS = [
  "showDocIcon",
  "showDocPreview",
  "showMoreOperation",
  "showDragHandle",
  "quickFavorite",
  "quickPublicStatus",
  "quickTrash",
  "quickSplit",
  "quickTab",
  "quickSelect",
  "quickDeletePermanently",
  "quickRestore",
] as const;
export type QuickActionFlag = Extract<
  (typeof BOOL_PREF_KEYS)[number],
  `quick${string}`
>;

export type ExplorerDisplayPreference = {
  displayProperties?: string[];
  groupBy?: GroupByParams;
  orderBy?: OrderByParams;
  previewSize?: ExplorerPreviewSize;
  view?: DocListItemView;
} & Partial<Record<(typeof BOOL_PREF_KEYS)[number], boolean>>;

export type DocListPropertyProps = {
  doc: DocRecord;
  propertyInfo: DocCustomPropertyInfo;
  value: unknown;
};
export type GroupHeaderProps = {
  collapsed: boolean;
  docCount: number;
  groupId: string;
  interactive?: boolean;
};
export type DocListItemProps = {
  docId: string;
  dragSelectionDocIds?: string[];
  getDragSelectionDocIds?: () => string[];
  groupId: string;
  inventoryPreview?: "grid" | "masonry";
  selectionGroups?: ReadonlyArray<{ items: readonly string[]; key: string }>;
  selectionKey?: string;
};
export type ExplorerPropertyEntry = {
  systemProperty?: (typeof SystemPropertyTypes)[number] & { type: string };
  workspaceProperty?: DocCustomPropertyInfo;
};

export interface ExplorerSearchHitContext {
  readonly blockId?: string;
  readonly contextLabel?: string;
  readonly excerpt?: string;
  readonly isDatabaseRow?: boolean;
  readonly route?: string;
  readonly title?: string;
  readonly updatedAt?: string;
}

export interface ExplorerSearchContext {
  readonly query: string;
  readonly hitsByDocId: ReadonlyMap<string, ExplorerSearchHitContext>;
}

type StringListStream = LiveData<string[]>;
export type DocExplorerContextType = {
  collapsedGroups$: StringListStream;
  displayPreference$: LiveData<ExplorerDisplayPreference>;
  groups$: LiveData<Array<{ items: string[]; key: string }>>;
  prevCheckAnchorId$?: LiveData<string | null>;
  searchContext$?: LiveData<ExplorerSearchContext | null>;
  selectedDocIds$: StringListStream;
  /** Typed `document:<id>` / `database:<id>` identities for mixed surfaces. */
  selectedItemKeys$: StringListStream;
  selectMode$?: LiveData<boolean>;
  /**
   * Tag that defines the current surface. Rows omit its chip because every
   * listed document carries it; other assigned tags remain visible.
   */
  scopeTagId?: string;
} & {
  [K in keyof ExplorerDisplayPreference as `${K}$`]: LiveData<
    ExplorerDisplayPreference[K]
  >;
};

export const EXPLORER_MORE_MENU_OFFSET = {
  align: "end",
  alignOffset: -4,
  side: "bottom",
  sideOffset: 12,
} as const;

const DELIM = "||";
export const MixId = {
  connector: DELIM,
  create: (group: string, doc: string) => `${group}${DELIM}${doc}`,
  parse(raw: string) {
    if (!raw) return { docId: null, groupId: null };
    const [groupId, docId] = raw.split(DELIM);
    return { docId, groupId };
  },
};

const presetFor = (mode: AllDocsViewMode): ExplorerDisplayPreference => ({
  displayProperties: [
    "system:createdAt",
    "system:updatedAt",
    "system:createdBy",
    "system:tags",
  ],
  groupBy: mode === "list" ? { key: "updatedAt", type: "system" } : undefined,
  orderBy: { desc: true, key: "updatedAt", type: "system" },
  previewSize: "normal",
  quickFavorite: true,
  quickPublicStatus: false,
  showDocIcon: true,
  showDocPreview: true,
  showDragHandle: true,
  showMoreOperation: true,
  view: mode,
});

export const DEFAULT_DISPLAY_PREFERENCES: Record<
  AllDocsViewMode,
  ExplorerDisplayPreference
> = {
  grid: presetFor("grid"),
  list: presetFor("list"),
  masonry: presetFor("masonry"),
};
export const DocExplorerContext = createContext<DocExplorerContextType>(
  {} as DocExplorerContextType,
);
const STREAM_FIELDS: ReadonlyArray<keyof ExplorerDisplayPreference> = [
  "view",
  "previewSize",
  "groupBy",
  "orderBy",
  "displayProperties",
  ...BOOL_PREF_KEYS,
];
const emptyList = (): StringListStream => new LiveData<string[]>([]);

/** Creates reactive state streams shared across unified Explorer list, card, and toolbar surfaces. */
export function createDocExplorerContext(
  initial?: ExplorerDisplayPreference,
  options: { scopeTagId?: string } = {},
): DocExplorerContextType {
  const displayPreference$ = new LiveData<ExplorerDisplayPreference>({
    ...DEFAULT_DISPLAY_PREFERENCES.list,
    ...initial,
  });
  const bag: Record<string, unknown> = {
    collapsedGroups$: emptyList(),
    displayPreference$,
    groups$: new LiveData<Array<{ items: string[]; key: string }>>([]),
    prevCheckAnchorId$: new LiveData<string | null>(null),
    scopeTagId: options.scopeTagId,
    searchContext$: new LiveData<ExplorerSearchContext | null>(null),
    selectedDocIds$: emptyList(),
    selectedItemKeys$: emptyList(),
    selectMode$: new LiveData<boolean>(false),
  };
  for (const field of STREAM_FIELDS) {
    bag[`${field}$`] = displayPreference$.selector((state) => state[field]);
  }
  return bag as DocExplorerContextType;
}

/** Merges canonical system properties with workspace custom properties for display/filter/sort menus. */
export function generateExplorerPropertyList(
  custom: DocCustomPropertyInfo[],
  config: { includeAllPagesOnly?: boolean } = {},
): ExplorerPropertyEntry[] {
  const pool = [...custom];
  const rows: ExplorerPropertyEntry[] = [];
  for (const [kind, def] of Object.entries(SystemPropertyTypes)) {
    if (def.allPagesOnly && !config.includeAllPagesOnly) continue;
    const hit = pool.findIndex((p) => p.type === kind);
    rows.push({
      systemProperty: { ...def, type: kind },
      workspaceProperty: hit >= 0 ? pool.splice(hit, 1)[0] : undefined,
    });
  }
  return [...rows, ...pool.map((workspaceProperty) => ({ workspaceProperty }))];
}

const VALID_SIZES = new Set<string>(["compact", "normal", "large"]);

/**
 * Explorer surfaces with independently persisted display state. Tag detail and
 * search results each keep their own layout defaults without overwriting All content.
 */
export type ExplorerPreferenceScope = "allDocs" | "tagDetail" | "searchResults";

const SCOPE_DEFAULTS: Record<
  ExplorerPreferenceScope,
  Partial<ExplorerDisplayPreference>
> = {
  allDocs: {},
  tagDetail: {
    displayProperties: [
      "system:folderPath",
      "system:createdAt",
      "system:updatedAt",
      "system:createdBy",
      "system:tags",
    ],
  },
  searchResults: {
    displayProperties: [
      "system:folderPath",
      "system:createdAt",
      "system:updatedAt",
      "system:createdBy",
      "system:tags",
    ],
    groupBy: undefined,
    orderBy: undefined,
    showDocPreview: true,
  },
};

/** Per-tab explorer display state backed by `WorkspaceLocalState`. */
export function useAllDocsOptions(scope: ExplorerPreferenceScope = "allDocs") {
  const store = useService(WorkspaceLocalState);
  const preferenceKey = useCallback(
    (mode: AllDocsViewMode) => `${scope}DisplayPreference:${mode}`,
    [scope],
  );
  const modeKey = `${scope}Mode`;
  const load = useCallback(
    (mode: AllDocsViewMode): ExplorerDisplayPreference => {
      const s = store.get<ExplorerDisplayPreference>(preferenceKey(mode));
      const sz = s?.previewSize;
      return {
        ...DEFAULT_DISPLAY_PREFERENCES[mode],
        ...SCOPE_DEFAULTS[scope],
        ...s,
        previewSize:
          typeof sz === "string" && VALID_SIZES.has(sz)
            ? (sz as ExplorerPreviewSize)
            : "normal",
        view: mode,
      };
    },
    [preferenceKey, scope, store],
  );
  const [viewMode, setMode] = useState<AllDocsViewMode>(
    () => store.get<AllDocsViewMode>(modeKey) ?? "list",
  );
  const [displayPreference, setPref] = useState(() => load(viewMode));
  const setDisplayPreference = useCallback(
    (pref: ExplorerDisplayPreference) => {
      store.set(preferenceKey(viewMode), pref);
      setPref(pref);
    },
    [preferenceKey, store, viewMode],
  );
  const setViewMode = useCallback(
    (mode: AllDocsViewMode) => {
      store.set(modeKey, mode);
      setMode(mode);
      setPref(load(mode));
    },
    [load, modeKey, store],
  );
  return {
    displayPreference,
    setDisplayPreference,
    setViewMode,
    viewMode,
  };
}
