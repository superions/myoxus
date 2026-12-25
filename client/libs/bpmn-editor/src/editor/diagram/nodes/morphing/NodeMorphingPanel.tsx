/*
 * Licensed to the Apache Software Foundation (ASF) under one
 * or more contributor license agreements.  See the NOTICE file
 * distributed with this work for additional information
 * regarding copyright ownership.  The ASF licenses this file
 * to you under the Apache License, Version 2.0 (the
 * "License"); you may not use this file except in compliance
 * with the License.  You may obtain a copy of the License at
 *
 *  http://www.apache.org/licenses/LICENSE-2.0
 *
 * Unless required by applicable law or agreed to in writing,
 * software distributed under the License is distributed on an
 * "AS IS" BASIS, WITHOUT WARRANTIES OR CONDITIONS OF ANY
 * KIND, either express or implied.  See the License for the
 * specific language governing permissions and limitations
 * under the License.
 */
// SPDX-License-Identifier: Apache-2.0
// Modified by Myoxus; see provenance.json for retained source and patches.

import * as React from "react";
import { NodeToolbar, Position } from "@xyflow/react";
import {
  Box,
  Button,
  Group,
  IconButton,
  Paper,
  Popover,
  PopoverContent,
  PopoverTarget,
  Stack,
  Text,
} from "@myoxus/ui-facade";
import { useI18n } from "@myoxus/i18n";
import { WorkflowIcon as ProcessAutomationIcon } from "@myoxus/icons/react";
import { type MorphingAction } from "./MorphingAction";
import { useBpmnEditorStore } from "../../../store/StoreContext";
export function NodeMorphingPanel<A extends MorphingAction>({
  isToggleVisible,
  isExpanded,
  setExpanded,
  actions,
  selectedActionId,
  disabledActionIds,
}: {
  isToggleVisible: boolean;
  isExpanded: boolean;
  setExpanded: React.Dispatch<React.SetStateAction<boolean>>;
  disabledActionIds: Set<string>;
  actions: A[];
  selectedActionId?: A["id"];
}) {
  const isReadOnly = useBpmnEditorStore((s) => s.settings.isReadOnly);
  const t = useI18n();
  if (actions.length < 2) return null;
  return (
    <NodeToolbar
      position={Position.Left}
      isVisible={!isReadOnly && (isToggleVisible || isExpanded)}
    >
      <Popover
        open={isExpanded}
        onOpenChange={setExpanded}
        position="bottom-start"
        withRoles={false}
      >
        <PopoverTarget>
          <Paper withBorder shadow="xs" p={2} radius="md">
            <IconButton
              tooltip={t["com.myoxus.common.type"]()}
              aria-expanded={isExpanded}
              data-mantine-stop-propagation={isExpanded ? "true" : undefined}
              onKeyDown={(event) => {
                if (isExpanded && event.key === "Escape") {
                  event.preventDefault();
                  event.stopPropagation();
                  setExpanded(false);
                }
              }}
              onClick={() => setExpanded((previous) => !previous)}
            >
              <ProcessAutomationIcon />
            </IconButton>
          </Paper>
        </PopoverTarget>
        <PopoverContent
          data-mantine-stop-propagation="true"
          onKeyDown={(event) => {
            if (event.key === "Escape") {
              event.preventDefault();
              event.stopPropagation();
              setExpanded(false);
            }
          }}
        >
          <Stack gap={2}>
            {actions.map(({ id, key, action, icon, title }) => {
              const isSelected = selectedActionId === id;
              return (
                <Button
                  key={id}
                  variant={isSelected ? "secondary" : "plain"}
                  block
                  justifyContent="space-between"
                  aria-label={key ? `${title} (${key})` : title}
                  aria-pressed={isSelected}
                  disabled={disabledActionIds.has(id) || isSelected}
                  suffix={
                    key ? (
                      <Text component="span" size="xs" c="dimmed">
                        {key}
                      </Text>
                    ) : undefined
                  }
                  onClick={() => {
                    action();
                    setExpanded(false);
                  }}
                >
                  <Group gap="xs" wrap="nowrap">
                    <Box
                      w={18}
                      h={18}
                      style={{
                        display: "inline-flex",
                        alignItems: "center",
                        justifyContent: "center",
                        flexShrink: 0,
                      }}
                    >
                      {icon}
                    </Box>
                    <Text
                      component="span"
                      size="sm"
                      fw={isSelected ? 600 : undefined}
                    >
                      {title}
                    </Text>
                  </Group>
                </Button>
              );
            })}
          </Stack>
        </PopoverContent>
      </Popover>
    </NodeToolbar>
  );
}
