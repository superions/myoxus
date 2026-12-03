export const ColumnMinWidth = 60;
/** Default upper bound for auto-sized columns without an explicit width. */
export const ColumnMaxWidth = 240;
/** Upper bound for double-click column auto-fit so long cells stay readable. */
export const ColumnAutoFitMaxWidth = 640;
/** Generous ceiling for manual column drag resizing across wide tables. */
export const ColumnResizeMaxWidth = 2000;
export const DefaultColumnWidth = 120;
export const DefaultRowHeight = 39;

// These values are table-content geometry, not application chrome. Keep the
// two density projections here so live cells, drag previews and HTML adapters
// cannot silently diverge.
export const TableCellPadding = {
  normal: { block: "8px", inline: "12px" },
  compact: { block: "4px", inline: "8px" },
} as const;
