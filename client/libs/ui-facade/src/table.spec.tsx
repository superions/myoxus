// SPDX-License-Identifier: AGPL-3.0-or-later
/**
 * @vitest-environment happy-dom
 */

import { cleanup, fireEvent, render, screen } from "@testing-library/react";
import { afterEach, describe, expect, test, vi } from "vitest";

import {
  CloseButton,
  Highlight,
  ListPaginationBar,
  Mark,
  Pagination,
  PillsInput,
  Table,
  TableBody,
  TableCell,
  TableRow,
  TableScrollContainer,
} from "./index";
import { myoxusMantineTheme, MyoxusUIProvider } from "./provider";

describe("facade table", () => {
  afterEach(cleanup);

  test("constrains wide tables to a widget-owned horizontal scroll viewport", () => {
    render(
      <MyoxusUIProvider>
        <TableScrollContainer data-testid="table-scroll">
          <Table>
            <TableBody>
              <TableRow>
                <TableCell>Value</TableCell>
              </TableRow>
            </TableBody>
          </Table>
        </TableScrollContainer>
        <TableScrollContainer
          containInlineSize
          data-testid="table-scroll-native"
          type="native"
        >
          <Table>
            <TableBody>
              <TableRow>
                <TableCell>Native</TableCell>
              </TableRow>
            </TableBody>
          </Table>
        </TableScrollContainer>
      </MyoxusUIProvider>,
    );

    const scrollContainer = screen.getByTestId("table-scroll");
    expect(scrollContainer.dataset.myoxusUiRole).toBe("table-scroll-container");
    expect(scrollContainer.style.minWidth).toMatch(/^0(?:rem)?$/);
    expect(scrollContainer.style.width).toBe("100%");

    const scrollContent = scrollContainer.querySelector<HTMLElement>(
      ".mantine-ScrollArea-content",
    );
    expect(scrollContent).not.toBeNull();
    expect(scrollContent!.style.display).toBe("table");
    expect(scrollContent!.style.minWidth).toBe("100%");

    const nativeContainer = screen.getByTestId("table-scroll-native");
    expect(nativeContainer.style.contain).toBe("inline-size");
    expect(nativeContainer.style.scrollbarWidth).toBe("thin");
  });

  test("ListPaginationBar supports numbered pages mode with summary", () => {
    const onPageChange = vi.fn();
    render(
      <MyoxusUIProvider>
        <ListPaginationBar
          mode="pages"
          totalCount={45}
          countPerPage={20}
          pageNum={0}
          onPageChange={onPageChange}
          summary="Showing 1-20 of 45"
          previousLabel="Previous"
          nextLabel="Next"
        />
      </MyoxusUIProvider>,
    );

    expect(screen.getByText("Showing 1-20 of 45")).toBeInstanceOf(HTMLElement);
    fireEvent.click(screen.getByRole("button", { name: "2" }));
    expect(onPageChange).toHaveBeenCalledWith(20, 1);
  });

  test("Pagination resolves localized default ARIA labels while honoring explicit overrides", () => {
    const { rerender } = render(
      <MyoxusUIProvider>
        <Pagination
          totalCount={60}
          countPerPage={20}
          pageNum={1}
          withEdges
          onPageChange={vi.fn()}
        />
      </MyoxusUIProvider>,
    );

    expect(
      screen.getByRole("button", { name: "Previous page" }),
    ).not.toBeNull();
    expect(screen.getByRole("button", { name: "Next page" })).not.toBeNull();
    expect(screen.getByRole("button", { name: "First page" })).not.toBeNull();
    expect(screen.getByRole("button", { name: "Last page" })).not.toBeNull();

    rerender(
      <MyoxusUIProvider>
        <Pagination
          totalCount={60}
          countPerPage={20}
          pageNum={1}
          withEdges
          previousLabel="Custom previous"
          nextLabel="Custom next"
          firstLabel="Custom first"
          lastLabel="Custom last"
          onPageChange={vi.fn()}
        />
      </MyoxusUIProvider>,
    );

    expect(
      screen.getByRole("button", { name: "Custom previous" }),
    ).not.toBeNull();
    expect(screen.getByRole("button", { name: "Custom next" })).not.toBeNull();
    expect(screen.getByRole("button", { name: "Custom first" })).not.toBeNull();
    expect(screen.getByRole("button", { name: "Custom last" })).not.toBeNull();
  });

  test("ListPaginationBar supports step/cursor mode without totalCount", () => {
    const onPrevious = vi.fn();
    const onNext = vi.fn();
    render(
      <MyoxusUIProvider>
        <ListPaginationBar
          mode="step"
          previousLabel="Previous"
          onPrevious={onPrevious}
          canGoPrevious={false}
          nextLabel="Next"
          onNext={onNext}
          canGoNext
          pageLabel="Page 1"
          summary="20 loaded"
        />
      </MyoxusUIProvider>,
    );

    const prev = screen.getByRole("button", {
      name: "Previous",
    }) as HTMLButtonElement;
    const next = screen.getByRole("button", {
      name: "Next",
    }) as HTMLButtonElement;
    expect(prev.disabled).toBe(true);
    expect(next.disabled).toBe(false);
    expect(screen.getByText("Page 1")).toBeInstanceOf(HTMLElement);

    fireEvent.click(next);
    expect(onNext).toHaveBeenCalledOnce();
    expect(onPrevious).not.toHaveBeenCalled();
  });

  test("ListPaginationBar supports loadMore mode and omits empty footer", () => {
    const onLoadMore = vi.fn();
    const { rerender, container } = render(
      <MyoxusUIProvider>
        <ListPaginationBar
          mode="loadMore"
          hasMore
          onLoadMore={onLoadMore}
          loadMoreLabel="Load more"
          summary="Showing 25"
        />
      </MyoxusUIProvider>,
    );

    fireEvent.click(screen.getByRole("button", { name: "Load more" }));
    expect(onLoadMore).toHaveBeenCalledOnce();

    rerender(
      <MyoxusUIProvider>
        <ListPaginationBar
          mode="loadMore"
          hasMore={false}
          onLoadMore={onLoadMore}
          loadMoreLabel="Load more"
        />
      </MyoxusUIProvider>,
    );
    expect(
      container.querySelector('[data-myoxus-ui-role="list-pagination-bar"]'),
    ).toBeNull();

    rerender(
      <MyoxusUIProvider>
        <ListPaginationBar
          mode="pages"
          totalCount={10}
          countPerPage={20}
          pageNum={0}
          onPageChange={vi.fn()}
        />
      </MyoxusUIProvider>,
    );
    expect(
      container.querySelector('[data-myoxus-ui-role="list-pagination-bar"]'),
    ).toBeNull();

    rerender(
      <MyoxusUIProvider>
        <ListPaginationBar
          mode="step"
          previousLabel="Previous"
          onPrevious={vi.fn()}
          canGoPrevious={false}
          nextLabel="Next"
          onNext={vi.fn()}
          canGoNext={false}
        />
      </MyoxusUIProvider>,
    );
    expect(
      container.querySelector('[data-myoxus-ui-role="list-pagination-bar"]'),
    ).toBeNull();
  });

  test("projects PillsInput, Pagination, CloseButton, Highlight, and Mark onto Myoxus server theme tokens", () => {
    expect(myoxusMantineTheme.components?.PillsInput).toBeDefined();
    expect(myoxusMantineTheme.components?.Pagination).toBeDefined();
    expect(myoxusMantineTheme.components?.CloseButton).toBeDefined();
    expect(myoxusMantineTheme.components?.Highlight).toBeDefined();
    expect(myoxusMantineTheme.components?.Mark).toBeDefined();

    render(
      <MyoxusUIProvider>
        <CloseButton aria-label="Dismiss" />
        <PillsInput aria-label="Selected tags" />
        <Highlight highlight="wave">Wave 2 harmonization</Highlight>
        <Mark data-testid="themed-mark">Matched</Mark>
        <Mark data-testid="custom-color-mark" color="yellow">
          Custom
        </Mark>
      </MyoxusUIProvider>,
    );

    const mark = screen.getByTestId("themed-mark");
    expect(mark.style.color).not.toContain("--mantine-color-black");
    const customMark = screen.getByTestId("custom-color-mark");
    expect(customMark.style.backgroundColor).toBe("");
    expect(screen.getByRole("button", { name: "Dismiss" })).toBeInstanceOf(
      HTMLButtonElement,
    );
  });
});
