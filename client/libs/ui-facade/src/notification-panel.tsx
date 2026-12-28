// SPDX-License-Identifier: AGPL-3.0-or-later
// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
import {
  type PropsWithChildren,
  type HTMLAttributes,
  type ComponentProps,
  type ReactNode,
  forwardRef,
} from "react";
import {
  Box,
  Card as MantineCard,
  Divider as MantineDivider,
  Group,
  Center,
  Stack,
  EmptyState as MantineEmptyState,
  ThemeIcon as MantineThemeIcon,
} from "@mantine/core";
import { cssVar } from "@myoxus/theme";
import { type MyoxusTextProps, MyoxusText } from "./typography";
import { Scrollable } from "./scrollable";
import { Skeleton } from "./feedback";

export function NotificationPanelRoot({
  children,
  className,
  mode = "preview",
  mobile = false,
  style,
  ...props
}: PropsWithChildren<
  HTMLAttributes<HTMLDivElement> & {
    mode?: "embedded" | "preview" | "route";
    mobile?: boolean;
  }
>) {
  const isRoute = mode === "route";
  if (mode === "embedded") {
    return (
      <Box
        {...props}
        component="section"
        className={className}
        w="100%"
        style={style}
        data-mode={mode}
        data-myoxus-ui-role="notification-panel"
      >
        {children}
      </Box>
    );
  }
  return (
    <MantineCard
      {...props}
      component="section"
      className={className}
      mah={isRoute ? undefined : "min(30rem, calc(100dvh - 8rem))"}
      mih={isRoute ? undefined : "11.5rem"}
      p={0}
      w={mobile || isRoute ? "100%" : "min(30rem, calc(100vw - 2rem))"}
      withBorder={false}
      style={{
        display: "flex",
        flexDirection: "column",
        overflow: "hidden",
        ...style,
      }}
      data-mobile={mobile ? "true" : undefined}
      data-mode={mode}
      data-myoxus-ui-role="notification-panel"
    >
      {children}
    </MantineCard>
  );
}

export function NotificationPanelFooter({
  children,
  className,
  ...props
}: PropsWithChildren<HTMLAttributes<HTMLElement>>) {
  return (
    <>
      <MantineDivider />
      <Group
        {...props}
        component="footer"
        className={className}
        justify="flex-end"
        px="md"
        py="sm"
        data-myoxus-ui-role="notification-panel-footer"
      >
        {children}
      </Group>
    </>
  );
}

export function NotificationPanelHeader({
  children,
  className,
  ...props
}: PropsWithChildren<HTMLAttributes<HTMLElement>>) {
  return (
    <>
      <Group
        {...props}
        component="header"
        className={className}
        justify="space-between"
        px="md"
        py="sm"
        wrap="nowrap"
        data-myoxus-ui-role="notification-panel-header"
      >
        {children}
      </Group>
      <MantineDivider />
    </>
  );
}

export function NotificationPanelHeaderTitle({
  children,
  className,
  ...props
}: MyoxusTextProps) {
  return (
    <MyoxusText
      {...props}
      component={props.component ?? "span"}
      className={className}
      tone={props.tone ?? "primary"}
      typographySlot={props.typographySlot ?? "nav"}
      data-myoxus-ui-role="notification-panel-header-title"
    >
      {children}
    </MyoxusText>
  );
}

export function NotificationPanelScrollRoot({
  className,
  ...props
}: ComponentProps<typeof Scrollable.Root>) {
  return (
    <Scrollable.Root
      {...props}
      className={className}
      display="flex"
      flex="1 1 auto"
      flexDirection="column"
      minHeight={0}
      data-myoxus-ui-role="notification-panel-scroll-root"
    />
  );
}

export function NotificationPanelViewport({
  className,
  scrollFade = "y",
  style,
  ...props
}: ComponentProps<typeof Scrollable.Viewport>) {
  return (
    <Scrollable.Viewport
      {...props}
      className={className}
      fill
      padding="var(--mantine-spacing-xs) var(--mantine-spacing-sm) var(--mantine-spacing-md) var(--mantine-spacing-xs)"
      scrollFade={scrollFade}
      style={{ display: "flex", flexDirection: "column", ...style }}
      data-myoxus-ui-role="notification-panel-viewport"
    />
  );
}

/** Semantic unread dot indicator owned by the notification Facade. */
export function NotificationUnreadDot({
  className,
  style,
  ...props
}: HTMLAttributes<HTMLSpanElement>) {
  return (
    <Box
      {...props}
      component="span"
      aria-hidden="true"
      className={className}
      data-myoxus-ui-role="notification-unread-dot"
      style={{
        backgroundColor: cssVar("primaryColor"),
        borderRadius: "var(--mantine-radius-xl)",
        display: "inline-block",
        flexShrink: 0,
        height: "calc(var(--mantine-spacing-xs) + var(--mantine-spacing-2xs))",
        width: "calc(var(--mantine-spacing-xs) + var(--mantine-spacing-2xs))",
        ...style,
      }}
    />
  );
}

export function NotificationPanelEmpty({
  description,
  icon,
  title,
}: {
  description?: ReactNode;
  icon?: ReactNode;
  title: ReactNode;
}) {
  return (
    <Center mih="11.5rem" px="xl" py="xl">
      <MantineEmptyState
        align="center"
        color="myoxus"
        size="sm"
        variant="light"
        withIndicatorBackground
        data-myoxus-ui-role="notification-panel-empty"
        styles={{
          root: { gap: "var(--mantine-spacing-xs)" },
          body: { gap: "var(--mantine-spacing-xs)" },
        }}
      >
        {icon ? (
          <MantineEmptyState.Indicator data-myoxus-ui-role="notification-panel-empty-icon">
            {icon}
          </MantineEmptyState.Indicator>
        ) : null}
        <MantineEmptyState.Title data-myoxus-ui-role="notification-panel-empty-title">
          <MyoxusText
            component="span"
            textAlign="center"
            tone="primary"
            typographySlot="nav"
          >
            {title}
          </MyoxusText>
        </MantineEmptyState.Title>
        {description ? (
          <MyoxusText
            component="div"
            textAlign="center"
            tone="secondary"
            typographySlot="body-small"
            data-myoxus-ui-role="notification-panel-empty-description"
          >
            {description}
          </MyoxusText>
        ) : null}
      </MantineEmptyState>
    </Center>
  );
}

export function NotificationPanelEntity({
  children,
  className,
  inactive = false,
  ...props
}: MyoxusTextProps & { inactive?: boolean }) {
  return (
    <MyoxusText
      {...props}
      component={props.component ?? "strong"}
      className={className}
      data-inactive={inactive ? "true" : undefined}
      tone={inactive ? "muted" : (props.tone ?? "primary")}
      typographySlot={props.typographySlot ?? "nav"}
      data-myoxus-ui-role="notification-panel-entity"
    >
      {children}
    </MyoxusText>
  );
}

export function NotificationPanelEntityIcon({
  children,
  className,
  ...props
}: PropsWithChildren<HTMLAttributes<HTMLSpanElement>>) {
  return (
    <MantineThemeIcon
      {...props}
      component="span"
      className={className}
      color="myoxus"
      mr="xs"
      size="xs"
      variant="transparent"
      data-myoxus-ui-role="notification-panel-entity-icon"
    >
      {children}
    </MantineThemeIcon>
  );
}

export const NotificationPanelLoadMoreIndicator = forwardRef<
  HTMLDivElement,
  MyoxusTextProps
>(function NotificationPanelLoadMoreIndicator(
  { children, className, ...props },
  ref,
) {
  return (
    <Center
      ref={ref}
      className={className}
      h={"var(--mantine-spacing-xl)"}
      data-myoxus-ui-role="notification-panel-load-more"
    >
      <MyoxusText
        {...props}
        component={props.component ?? "span"}
        tone={props.tone ?? "secondary"}
        typographySlot={props.typographySlot ?? "body-small"}
      >
        {children}
      </MyoxusText>
    </Center>
  );
});

export function NotificationPanelItemSkeleton() {
  return (
    <MantineCard
      component="div"
      p="sm"
      withBorder={false}
      data-disabled="true"
      data-skeleton="true"
      data-myoxus-ui-role="notification-panel-item"
    >
      <Group align="flex-start" gap="sm" wrap="nowrap">
        <Skeleton
          variant="circular"
          width={"var(--mantine-spacing-xl)"}
          height={"var(--mantine-spacing-xl)"}
          data-myoxus-ui-role="notification-panel-skeleton-avatar"
        />
        <Stack
          flex="1 1 auto"
          gap="xs"
          miw={0}
          data-myoxus-ui-role="notification-panel-item-main"
        >
          <Skeleton
            variant="text"
            width="12.5rem"
            data-myoxus-ui-role="notification-panel-skeleton-title"
          />
          <Skeleton
            variant="text"
            width="6.25rem"
            data-myoxus-ui-role="notification-panel-skeleton-date"
          />
        </Stack>
      </Group>
    </MantineCard>
  );
}
