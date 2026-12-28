// SPDX-License-Identifier: AGPL-3.0-or-later
/**
 * @vitest-environment happy-dom
 */
import { cleanup, render, screen } from "@testing-library/react";
import { afterEach, describe, expect, test } from "vitest";

import {
  NotificationPanelEmpty,
  NotificationPanelEntity,
  NotificationPanelEntityIcon,
  NotificationPanelHeader,
  NotificationPanelHeaderTitle,
  NotificationPanelItemSkeleton,
  NotificationPanelLoadMoreIndicator,
  NotificationPanelRoot,
  NotificationPanelScrollRoot,
  NotificationPanelViewport,
  NotificationUnreadDot,
} from "./index";
import { MyoxusUIProvider } from "./provider";

afterEach(() => cleanup());

describe("NotificationPanel facade", () => {
  test("renders panel chrome, empty state and notification entity semantics", () => {
    render(
      <MyoxusUIProvider>
        <NotificationPanelRoot mobile>
          <NotificationPanelHeader>
            <NotificationPanelHeaderTitle>
              Notifications
            </NotificationPanelHeaderTitle>
          </NotificationPanelHeader>
          <NotificationPanelScrollRoot>
            <NotificationPanelViewport>
              <NotificationPanelEntity inactive>
                <NotificationPanelEntityIcon>@</NotificationPanelEntityIcon>
                Ada
              </NotificationPanelEntity>
              <NotificationUnreadDot data-testid="unread-dot" />
              <NotificationPanelLoadMoreIndicator>
                Loading more
              </NotificationPanelLoadMoreIndicator>
              <NotificationPanelItemSkeleton />
              <NotificationPanelEmpty
                title="No notifications"
                description="Done"
              />
            </NotificationPanelViewport>
          </NotificationPanelScrollRoot>
        </NotificationPanelRoot>
      </MyoxusUIProvider>,
    );

    const panel = screen
      .getByText("Notifications")
      .closest("[data-myoxus-ui-role='notification-panel']");
    expect(panel?.getAttribute("data-mobile")).toBe("true");

    const entity = screen
      .getByText("Ada")
      .closest("[data-myoxus-ui-role='notification-panel-entity']");
    expect(entity?.getAttribute("data-inactive")).toBe("true");
    expect(screen.getByTestId("unread-dot").dataset.myoxusUiRole).toBe(
      "notification-unread-dot",
    );
    expect(screen.getByText("No notifications")).not.toBeNull();
    expect(screen.getByText("Loading more")).not.toBeNull();
  });
});
