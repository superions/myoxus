// SPDX-License-Identifier: AGPL-3.0-or-later
// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
import {
  type ComponentProps,
  type HTMLAttributes,
  type ReactNode,
} from "react";
import {
  Group,
  Table as MantineTable,
  Pagination as MantinePagination,
} from "@mantine/core";
import { useI18n } from "@myoxus/i18n";
import { cssVar, cssTypographyVar } from "@myoxus/theme";
import { Button } from "./button";
import { resolveFacadeI18n } from "./helpers/accessibility";
import { MyoxusText } from "./typography";

type MyoxusTableProps = ComponentProps<typeof MantineTable> & {
  "data-myoxus-ui-role"?: string;
};

type MyoxusTableHeaderProps = ComponentProps<typeof MantineTable.Thead> & {
  "data-myoxus-ui-role"?: string;
};

type MyoxusTableBodyProps = ComponentProps<typeof MantineTable.Tbody> & {
  "data-myoxus-ui-role"?: string;
};

type MyoxusTableRowProps = ComponentProps<typeof MantineTable.Tr> & {
  "data-myoxus-ui-role"?: string;
};

type MyoxusTableHeadProps = ComponentProps<typeof MantineTable.Th> & {
  "data-myoxus-ui-role"?: string;
};

type MyoxusTableCellProps = ComponentProps<typeof MantineTable.Td> & {
  "data-myoxus-ui-role"?: string;
  mono?: boolean;
  muted?: boolean;
  selected?: boolean;
  selectionFocus?: boolean;
  tabular?: boolean;
  truncate?: boolean;
};

type MyoxusTableScrollContainerProps = Omit<
  ComponentProps<typeof MantineTable.ScrollContainer>,
  "minWidth"
> & {
  /** Prevents wide table content from widening an outer scroll owner. */
  containInlineSize?: boolean;
  "data-myoxus-ui-role"?: string;
  minWidth?: ComponentProps<typeof MantineTable.ScrollContainer>["minWidth"];
};

export const Table = ({
  "data-myoxus-ui-role": uiRole = "table",
  borderColor = cssVar("borderColor"),
  ...props
}: MyoxusTableProps) => (
  <MantineTable
    {...props}
    borderColor={borderColor}
    data-myoxus-ui-role={uiRole}
  />
);

export const TableHeader = ({
  "data-myoxus-ui-role": uiRole = "table-header",
  ...props
}: MyoxusTableHeaderProps) => (
  <MantineTable.Thead {...props} data-myoxus-ui-role={uiRole} />
);

export const TableBody = ({
  "data-myoxus-ui-role": uiRole = "table-body",
  ...props
}: MyoxusTableBodyProps) => (
  <MantineTable.Tbody {...props} data-myoxus-ui-role={uiRole} />
);

export const TableRow = ({
  "data-myoxus-ui-role": uiRole = "table-row",
  ...props
}: MyoxusTableRowProps) => (
  <MantineTable.Tr {...props} data-myoxus-ui-role={uiRole} />
);

export const TableHead = ({
  "data-myoxus-ui-role": uiRole = "table-head",
  ...props
}: MyoxusTableHeadProps) => (
  <MantineTable.Th {...props} data-myoxus-ui-role={uiRole} />
);

export const TableCell = ({
  "data-myoxus-ui-role": uiRole = "table-cell",
  mono,
  muted,
  selected,
  selectionFocus,
  style,
  tabular,
  truncate,
  ...props
}: MyoxusTableCellProps) => (
  <MantineTable.Td
    {...props}
    data-myoxus-ui-role={uiRole}
    style={{
      color: muted ? cssVar("textSecondaryColor") : undefined,
      background: selected ? cssVar("hoverColor") : undefined,
      boxShadow: selectionFocus
        ? `inset 0 0 0 1px ${cssVar("primaryColor")}`
        : undefined,
      fontFamily: mono
        ? cssTypographyVar(
            "monospace",
            "family",
            cssTypographyVar("body-small", "family", cssVar("fontFamily")),
          )
        : undefined,
      fontVariantNumeric: tabular ? "tabular-nums" : undefined,
      maxWidth: truncate ? "24rem" : undefined,
      overflow: truncate ? "hidden" : undefined,
      textOverflow: truncate ? "ellipsis" : undefined,
      whiteSpace: truncate ? "nowrap" : undefined,
      ...style,
    }}
  />
);

export const TableScrollContainer = ({
  "data-myoxus-ui-role": uiRole = "table-scroll-container",
  containInlineSize = false,
  minWidth = "100%",
  scrollAreaProps,
  style,
  type = "scrollarea",
  ...props
}: MyoxusTableScrollContainerProps) => (
  <MantineTable.ScrollContainer
    {...props}
    data-myoxus-ui-role={uiRole}
    miw={0}
    minWidth={minWidth}
    scrollAreaProps={
      type === "scrollarea"
        ? {
            // Keep horizontal scrollbars visible whenever a wide table overflows
            // and size ScrollArea content as a table so ResizeObserver observes
            // intrinsic table growth when columns are added or widened.
            type: "auto",
            ...scrollAreaProps,
            styles:
              typeof scrollAreaProps?.styles === "function"
                ? scrollAreaProps.styles
                : {
                    ...scrollAreaProps?.styles,
                    content: {
                      display: "table",
                      minWidth: "100%",
                      ...scrollAreaProps?.styles?.content,
                    },
                  },
          }
        : scrollAreaProps
    }
    style={{
      contain: containInlineSize ? "inline-size" : undefined,
      ...(type === "native" ? { scrollbarWidth: "thin" } : undefined),
      ...style,
    }}
    type={type}
    w="100%"
  />
);

export function Pagination({
  totalCount,
  pageNum = 0,
  countPerPage,
  onPageChange,
  disabled = false,
  withEdges = false,
  previousLabel,
  nextLabel,
  firstLabel,
  lastLabel,
}: {
  totalCount: number;
  pageNum?: number;
  countPerPage: number;
  onPageChange: (skip: number, pageNum: number) => void;
  disabled?: boolean;
  withEdges?: boolean;
  previousLabel?: string;
  nextLabel?: string;
  firstLabel?: string;
  lastLabel?: string;
}) {
  const t = useI18n();
  const total = Math.max(1, Math.ceil(totalCount / countPerPage));
  return (
    <MantinePagination
      total={total}
      value={pageNum + 1}
      disabled={disabled}
      withEdges={withEdges}
      getControlProps={(control) => {
        if (control === "previous") {
          return {
            "aria-label":
              previousLabel || resolveFacadeI18n(t, "common.previous-page"),
          };
        }
        if (control === "next") {
          return {
            "aria-label": nextLabel || resolveFacadeI18n(t, "common.next-page"),
          };
        }
        if (control === "first") {
          return {
            "aria-label":
              firstLabel || resolveFacadeI18n(t, "common.first-page"),
          };
        }
        if (control === "last") {
          return {
            "aria-label": lastLabel || resolveFacadeI18n(t, "common.last-page"),
          };
        }
        return {};
      }}
      onChange={(page) =>
        !disabled &&
        onPageChange(totalCount > 0 ? (page - 1) * countPerPage : 0, page - 1)
      }
      data-myoxus-ui-role="settings-pagination"
    />
  );
}

type ListPaginationBarBaseProps = Omit<
  HTMLAttributes<HTMLDivElement>,
  "children"
> & {
  summary?: ReactNode;
  disabled?: boolean;
  "data-myoxus-ui-role"?: string;
};

export type ListPaginationBarProps =
  | (ListPaginationBarBaseProps & {
      mode: "pages";
      totalCount: number;
      pageNum?: number;
      countPerPage: number;
      onPageChange: (skip: number, pageNum: number) => void;
      withEdges?: boolean;
      previousLabel?: string;
      nextLabel?: string;
      firstLabel?: string;
      lastLabel?: string;
    })
  | (ListPaginationBarBaseProps & {
      mode: "step";
      previousLabel: string;
      onPrevious: () => void;
      canGoPrevious: boolean;
      nextLabel: string;
      onNext: () => void;
      canGoNext: boolean;
      pageLabel?: ReactNode;
    })
  | (ListPaginationBarBaseProps & {
      mode: "loadMore";
      hasMore: boolean;
      loading?: boolean;
      onLoadMore: () => void;
      loadMoreLabel: string;
    });

/**
 * Shared footer pagination bar supporting numbered pages, step/cursor paging
 * without total counts, and cursor-based load-more lists.
 */
export function ListPaginationBar(props: ListPaginationBarProps) {
  const {
    summary,
    disabled = false,
    "data-myoxus-ui-role": uiRole = "list-pagination-bar",
    mode,
  } = props;

  let controls: ReactNode = null;
  let restProps: HTMLAttributes<HTMLDivElement>;

  if (props.mode === "pages") {
    const {
      mode: _mode,
      summary: _summary,
      disabled: _disabled,
      "data-myoxus-ui-role": _role,
      totalCount,
      pageNum,
      countPerPage,
      onPageChange,
      withEdges,
      previousLabel,
      nextLabel,
      firstLabel,
      lastLabel,
      ...rest
    } = props;
    restProps = rest;
    const totalPages = Math.ceil(totalCount / Math.max(1, countPerPage));
    controls =
      totalPages > 1 ? (
        <Pagination
          totalCount={totalCount}
          pageNum={pageNum}
          countPerPage={countPerPage}
          onPageChange={onPageChange}
          disabled={disabled}
          withEdges={withEdges}
          previousLabel={previousLabel}
          nextLabel={nextLabel}
          firstLabel={firstLabel}
          lastLabel={lastLabel}
        />
      ) : null;
  } else if (props.mode === "step") {
    const {
      mode: _mode,
      summary: _summary,
      disabled: _disabled,
      "data-myoxus-ui-role": _role,
      previousLabel,
      onPrevious,
      canGoPrevious,
      nextLabel,
      onNext,
      canGoNext,
      pageLabel,
      ...rest
    } = props;
    restProps = rest;
    controls =
      canGoPrevious || canGoNext ? (
        <Group gap="xs" align="center" wrap="nowrap">
          <Button
            variant="secondary"
            disabled={disabled || !canGoPrevious}
            onClick={onPrevious}
          >
            {previousLabel}
          </Button>
          {pageLabel ? (
            <MyoxusText
              tone="secondary"
              typographySlot="body-small"
              data-myoxus-ui-role="list-pagination-page-label"
            >
              {pageLabel}
            </MyoxusText>
          ) : null}
          <Button
            variant="secondary"
            disabled={disabled || !canGoNext}
            onClick={onNext}
          >
            {nextLabel}
          </Button>
        </Group>
      ) : null;
  } else {
    const {
      mode: _mode,
      summary: _summary,
      disabled: _disabled,
      "data-myoxus-ui-role": _role,
      hasMore,
      loading = false,
      onLoadMore,
      loadMoreLabel,
      ...rest
    } = props;
    restProps = rest;
    controls = hasMore ? (
      <Button
        variant="secondary"
        loading={loading}
        disabled={disabled || loading}
        onClick={onLoadMore}
      >
        {loadMoreLabel}
      </Button>
    ) : null;
  }

  if (!summary && !controls) {
    return null;
  }

  return (
    <Group
      {...restProps}
      justify={summary ? "space-between" : "center"}
      align="center"
      wrap="wrap"
      gap="sm"
      data-myoxus-ui-role={uiRole}
      data-pagination-mode={mode}
    >
      {summary ? (
        <MyoxusText
          tone="secondary"
          typographySlot="body-small"
          data-myoxus-ui-role="list-pagination-summary"
        >
          {summary}
        </MyoxusText>
      ) : null}
      {controls}
    </Group>
  );
}
