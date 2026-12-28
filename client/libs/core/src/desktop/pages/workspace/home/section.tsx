// SPDX-License-Identifier: AGPL-3.0-or-later

import { ArrowRightSmallIcon } from "@myoxus/icons/react";
import {
  Button,
  Card,
  CardContent,
  CardDescription,
  CardHeader,
  CardTitle,
  Group,
  Stack,
} from "@myoxus/ui-facade";
import type { ReactNode, Ref } from "react";

import { useDashboardEditChrome } from "./dashboard-edit-context";

export function DashboardSection({
  action,
  busy,
  children,
  headerRight,
  icon,
  scope,
  title,
  uiRole,
}: {
  action?: { label: string; onClick: () => void; ref?: Ref<HTMLButtonElement> };
  busy?: boolean;
  children: ReactNode;
  headerRight?: ReactNode;
  icon?: ReactNode;
  scope?: ReactNode;
  title: ReactNode;
  uiRole: string;
}) {
  const editChrome = useDashboardEditChrome();
  return (
    <Card
      component="section"
      display="flex"
      flexDirection="column"
      fullHeight
      padding="none"
      withBorder
      data-myoxus-ui-role={uiRole}
      aria-busy={busy}
    >
      <CardHeader>
        <Group align="flex-start" justify="space-between" wrap="nowrap">
          <Stack gap={0}>
            <CardTitle icon={icon} order={2}>
              {title}
            </CardTitle>
            {scope ? <CardDescription>{scope}</CardDescription> : null}
          </Stack>
          {editChrome ??
            headerRight ??
            (action ? (
              <Button
                ref={action.ref}
                suffix={<ArrowRightSmallIcon aria-hidden />}
                variant="plain"
                onClick={action.onClick}
              >
                {action.label}
              </Button>
            ) : null)}
        </Group>
      </CardHeader>
      <CardContent fill padding="sm">
        {children}
      </CardContent>
    </Card>
  );
}
