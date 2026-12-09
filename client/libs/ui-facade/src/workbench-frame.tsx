// SPDX-License-Identifier: AGPL-3.0-or-later

import {
  Box,
  Center,
  Divider,
  Grid,
  Group,
  Paper,
  ScrollArea,
  Stack,
} from "@mantine/core";
import type {
  ComponentProps,
  HTMLAttributes,
  PropsWithChildren,
  ReactNode,
} from "react";
import { createContext, forwardRef, useContext } from "react";
import { joinClassName } from "./helpers/class-name";

const WorkbenchRouteHeaderContext = createContext<{ splitView: boolean }>({
  splitView: false,
});

export type WorkbenchHeaderFrameProps = Omit<
  ComponentProps<typeof Box>,
  "children" | "left" | "right" | "title"
> & {
  className?: string;
  left?: ReactNode;
  title?: ReactNode;
  right?: ReactNode;
  "data-myoxus-ui-role"?: string;
};

export function WorkbenchHeaderFrame({
  className,
  left,
  title,
  right,
  "data-myoxus-ui-role": uiRole = "workbench-header-frame",
  ...props
}: WorkbenchHeaderFrameProps) {
  const hasLeft = left != null;
  const hasRight = right != null;
  const onlyTitle = !hasLeft && !hasRight;
  const layout = onlyTitle
    ? "title-only"
    : hasLeft && hasRight
      ? "balanced"
      : hasRight
        ? "balance-right"
        : "balance-left";

  return (
    <Box
      {...props}
      className={joinClassName("myoxus-workbench-header-frame", className)}
      data-myoxus-ui-role={uiRole}
      flex="1 1 auto"
      miw={0}
      w="100%"
    >
      <Box
        className="myoxus-workbench-header-frame-grid"
        data-layout={layout}
        data-myoxus-ui-role={`${uiRole}:grid`}
        miw={0}
        w="100%"
      >
        {!onlyTitle ? (
          <Group
            data-myoxus-ui-role="workbench-header-frame-left"
            gap="xs"
            justify="flex-start"
            miw={0}
            wrap="nowrap"
          >
            {left}
          </Group>
        ) : null}
        <Group
          data-myoxus-ui-role="workbench-header-frame-title"
          justify="center"
          miw={0}
          w="100%"
          wrap="nowrap"
        >
          {title}
        </Group>
        {!onlyTitle ? (
          <Group
            data-myoxus-ui-role="workbench-header-frame-right"
            gap="xs"
            justify="flex-end"
            miw={0}
            wrap="nowrap"
          >
            {right}
          </Group>
        ) : null}
      </Box>
    </Box>
  );
}

export function WorkbenchHeaderTitleCluster({
  children,
  "data-myoxus-ui-role": uiRole = "workbench-header-title-cluster",
  ...props
}: PropsWithChildren<
  ComponentProps<typeof Group> & { "data-myoxus-ui-role"?: string }
>) {
  return (
    <Group
      {...props}
      align="center"
      data-myoxus-ui-role={uiRole}
      justify="center"
      wrap="nowrap"
    >
      {children}
    </Group>
  );
}

type WorkbenchRouteChromeProps = PropsWithChildren<
  HTMLAttributes<HTMLDivElement> & { "data-myoxus-ui-role"?: string }
>;

export function WorkbenchRouteRoot({
  children,
  "data-myoxus-ui-role": uiRole = "workbench-route-root",
  ...props
}: WorkbenchRouteChromeProps) {
  return (
    <Stack
      {...props}
      data-myoxus-ui-role={uiRole}
      gap={0}
      h="100%"
      maw="100dvw"
      mih={0}
      miw={0}
      pos="relative"
      w="100%"
    >
      {children}
    </Stack>
  );
}

export function WorkbenchRouteHeader({
  children,
  showSwitch = false,
  splitView = false,
  "data-myoxus-ui-role": uiRole = "workbench-route-header",
  ...props
}: WorkbenchRouteChromeProps & { showSwitch?: boolean; splitView?: boolean }) {
  return (
    <WorkbenchRouteHeaderContext.Provider value={{ splitView }}>
      <Box
        {...props}
        component="header"
        data-myoxus-ui-role={uiRole}
        data-split-view={splitView ? "true" : undefined}
        flex="0 0 auto"
        pb="sm"
        w="100%"
      >
        <Center
          data-myoxus-ui-role={`${uiRole}:content`}
          mih={
            splitView
              ? "calc(var(--mantine-spacing-2xl) + var(--mantine-spacing-xl) + var(--mantine-spacing-sm))"
              : "calc(var(--mantine-spacing-2xl) + var(--mantine-spacing-lg) + var(--mantine-spacing-xs))"
          }
          pl={showSwitch ? "xs" : splitView ? "sm" : "lg"}
          pr={splitView ? "sm" : "lg"}
          pt={splitView ? "lg" : "xs"}
          pb={splitView ? "sm" : "xs"}
          w="100%"
        >
          <Group
            align="center"
            data-myoxus-ui-role={`${uiRole}:grid`}
            gap={splitView ? "xs" : "sm"}
            w="100%"
            wrap="nowrap"
          >
            {children}
          </Group>
        </Center>
        <Divider data-myoxus-ui-role={`${uiRole}:divider`} />
      </Box>
    </WorkbenchRouteHeaderContext.Provider>
  );
}

export function WorkbenchRouteEdgeActionSlot({
  children,
  visible = true,
  "data-myoxus-ui-role": uiRole = "workbench-route-edge-action-slot",
  ...props
}: WorkbenchRouteChromeProps & { visible?: boolean }) {
  if (!visible) return null;
  return (
    <Group
      {...props}
      align="center"
      data-myoxus-ui-role={uiRole}
      flex="0 0 auto"
      gap="xs"
      wrap="nowrap"
    >
      {children}
    </Group>
  );
}

export function WorkbenchRouteHeaderSlot({
  children,
  "data-myoxus-ui-role": uiRole = "workbench-route-header-slot",
  ...props
}: WorkbenchRouteChromeProps) {
  const { splitView } = useContext(WorkbenchRouteHeaderContext);
  return (
    <Box
      {...props}
      data-myoxus-ui-role={uiRole}
      flex="1 1 auto"
      miw={0}
      w="100%"
    >
      <Box
        data-myoxus-ui-role="workbench-route-header-slot-inner"
        display="flex"
        miw={0}
        px={splitView ? 0 : "sm"}
        w="100%"
      >
        {children}
      </Box>
    </Box>
  );
}

/**
 * Fixed bottom chrome slot on `WorkbenchRouteRoot`, symmetric with
 * `WorkbenchRouteHeader`. Keeps route footers outside the scrolling surface so
 * `100cqh` context rails and sidecards always stop above the footer.
 */
export function WorkbenchRouteFooter({
  children,
  splitView = false,
  "data-myoxus-ui-role": uiRole = "workbench-route-footer",
  ...props
}: WorkbenchRouteChromeProps & { splitView?: boolean }) {
  return (
    <Paper
      {...props}
      component="footer"
      data-myoxus-ui-role={uiRole}
      data-split-view={splitView ? "true" : undefined}
      flex="0 0 auto"
      miw={0}
      radius={0}
      w="100%"
    >
      <Divider data-myoxus-ui-role={`${uiRole}:divider`} />
      <Box
        data-myoxus-ui-role={`${uiRole}:content`}
        miw={0}
        px={splitView ? "sm" : "lg"}
        py="2xs"
        w="100%"
      >
        {children}
      </Box>
    </Paper>
  );
}

export type WorkbenchRouteSurfaceProps = PropsWithChildren<
  Omit<ComponentProps<typeof ScrollArea>, "children" | "viewportRef"> & {
    context?: ReactNode;
    contextVisible?: boolean;
    viewportBounded?: boolean;
  }
>;

/**
 * Single page-scrolling owner for a Workbench route. The main target and an
 * optional contextual tool share one Mantine Grid so a tool never creates a
 * second page frame or reserves an invisible column.
 */
export const WorkbenchRouteSurface = forwardRef<
  HTMLDivElement,
  WorkbenchRouteSurfaceProps
>(function WorkbenchRouteSurface(
  {
    children,
    context,
    contextVisible = false,
    viewportBounded = false,
    viewportProps,
    ...props
  },
  ref,
) {
  return (
    <ScrollArea
      {...props}
      data-context-visible={contextVisible ? "true" : "false"}
      data-myoxus-ui-role="workbench-route-surface"
      flex="1 1 0"
      mih={0}
      miw={0}
      scrollbars="y"
      // Page-scrolling routes keep their intrinsic height so Firefox observes
      // content growth. Split panes explicitly opt into a bounded viewport and
      // let their own native ScrollAreas own the overflow instead.
      styles={{
        content: {
          display: "flex",
          flexDirection: "column",
          flex: viewportBounded ? "1 1 0" : "1 0 auto",
          minHeight: viewportBounded ? 0 : undefined,
          height: viewportBounded ? "100%" : undefined,
        },
      }}
      type="auto"
      viewportRef={ref}
      viewportProps={{
        ...viewportProps,
        // Column growth gives the content its intrinsic height while still
        // filling short routes and providing a definite height for canvases.
        style: {
          ...viewportProps?.style,
          display: "flex",
          flexDirection: "column",
          // Context tools measure their native scroll cap against this bounded
          // surface, not the window that also includes the Workbench header.
          containerType: "size",
        },
      }}
      w="100%"
    >
      <Grid
        // Stretch sibling columns to the scrolling document height so the
        // sticky desktop context rail stays pinned through long documents.
        align="stretch"
        columns={12}
        data-myoxus-ui-role="workbench-route-surface-grid"
        display="flex"
        flex="1 1 auto"
        gap={0}
        mih={viewportBounded ? 0 : "100%"}
        h={viewportBounded ? "100%" : undefined}
        // Fill short routes, but let long content resize the observed wrapper.
        styles={{
          root: { flexDirection: "column" },
          inner: { flex: 1, minHeight: viewportBounded ? 0 : undefined },
        }}
      >
        <Grid.Col
          data-myoxus-ui-role="workbench-view-body-target-owner"
          display="flex"
          mih={viewportBounded ? 0 : "100%"}
          h={viewportBounded ? "100%" : undefined}
          miw={0}
          span={contextVisible ? { base: 12, md: 8 } : 12}
        >
          {children}
        </Grid.Col>
        {context}
      </Grid>
    </ScrollArea>
  );
});
