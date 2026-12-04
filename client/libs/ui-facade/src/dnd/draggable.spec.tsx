// SPDX-License-Identifier: AGPL-3.0-or-later
/** @vitest-environment happy-dom */

import { cleanup, render } from "@testing-library/react";
import { afterEach, expect, test, vi } from "vitest";

const { cleanupMock, draggableMock } = vi.hoisted(() => {
  const cleanupMock = vi.fn();
  const draggableMock = vi.fn(() => cleanupMock);
  return { cleanupMock, draggableMock };
});

vi.mock("@atlaskit/pragmatic-drag-and-drop/element/adapter", () => ({
  draggable: draggableMock,
}));

import { useDraggable } from "./draggable";

afterEach(() => {
  cleanup();
  vi.clearAllMocks();
});

function Probe({ id, tick }: { id: string; tick: number }) {
  const { dragRef } = useDraggable(
    () => ({
      canDrag: true,
      data: { entity: { id, type: "doc" } },
    }),
    [id],
  );
  return <div ref={dragRef}>{`${id}:${tick}`}</div>;
}

test("useDraggable does not tear down and re-bind Pragmatic DnD on parent re-renders with inline getOptions", () => {
  const { rerender } = render(<Probe id="doc-1" tick={1} />);
  expect(draggableMock).toHaveBeenCalledTimes(1);
  expect(cleanupMock).not.toHaveBeenCalled();

  // Re-render with a fresh inline `getOptions` arrow and identical `deps`.
  rerender(<Probe id="doc-1" tick={2} />);
  rerender(<Probe id="doc-1" tick={3} />);
  expect(draggableMock).toHaveBeenCalledTimes(1);
  expect(cleanupMock).not.toHaveBeenCalled();

  // Changing an explicit dependency re-binds once.
  rerender(<Probe id="doc-2" tick={4} />);
  expect(cleanupMock).toHaveBeenCalledTimes(1);
  expect(draggableMock).toHaveBeenCalledTimes(2);
});
