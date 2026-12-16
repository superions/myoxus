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

import {
  Button,
  Group,
  IconButton,
  Paper,
  Popover,
  PopoverTarget,
  PopoverContent,
} from "@myoxus/ui-facade";
import { Settings2Icon, SidebarIcon, Trash2Icon } from "@myoxus/icons/react";
import { useCallback, useLayoutEffect, useRef } from "react";
import * as RF from "@xyflow/react";
import { OverlaysPanel } from "../overlaysPanel/OverlaysPanel";
import {
  useBpmnEditorStore,
  useBpmnEditorStoreApi,
} from "../store/StoreContext";
import { useBpmnEditorI18n } from "../i18n";
import { useBpmnEditor } from "../BpmnEditorContext";
import { useI18n } from "@myoxus/i18n";
export function TopRightCornerPanels() {
  const { i18n } = useBpmnEditorI18n();
  const t = useI18n();
  const flow = RF.useReactFlow();
  const hasSelectedNode = RF.useNodesStore((state) =>
    state.nodes.some((node) => node.selected),
  );
  const hasSelectedEdge = RF.useEdgesStore((state) =>
    state.edges.some((edge) => edge.selected),
  );
  const hasSelection = hasSelectedNode || hasSelectedEdge;
  const locked = RF.useOptionsStore((state) => state.nodesDraggable === false);
  const readOnly = useBpmnEditorStore((state) => state.settings.isReadOnly);
  const diagram = useBpmnEditorStore((s) => s.diagram);
  const propertiesPanel = useBpmnEditorStore((s) => s.propertiesPanel);
  const bpmnEditorStoreApi = useBpmnEditorStoreApi();
  const { propertiesPanelFocusRef } = useBpmnEditor();
  const invokerRef = useRef<HTMLButtonElement | null>(null);
  // Capture before DOM removal: a settled field commit may replace the canvas
  // after Close has already handed focus back to its invoker.
  useLayoutEffect(() => {
    if (
      propertiesPanelFocusRef.current === "invoker" &&
      document.activeElement === document.body &&
      invokerRef.current
    ) {
      invokerRef.current.focus();
      propertiesPanelFocusRef.current = null;
    }
    return () => {
      if (
        !propertiesPanel.isOpen &&
        propertiesPanelFocusRef.current !== "panel" &&
        invokerRef.current &&
        document.activeElement === invokerRef.current
      )
        propertiesPanelFocusRef.current = "invoker";
    };
  });
  const propertiesInvoker = useCallback(
    (button: HTMLButtonElement | null) => {
      invokerRef.current = button;
      if (button && propertiesPanelFocusRef.current === "invoker") {
        propertiesPanelFocusRef.current = null;
        button.focus();
      }
    },
    [propertiesPanelFocusRef],
  );
  const togglePropertiesPanel = useCallback(() => {
    propertiesPanelFocusRef.current = propertiesPanel.isOpen
      ? "invoker"
      : "panel";
    bpmnEditorStoreApi.setState((state) => {
      state.propertiesPanel.isOpen = !state.propertiesPanel.isOpen;
    });
  }, [bpmnEditorStoreApi, propertiesPanel.isOpen, propertiesPanelFocusRef]);
  const toggleOverlaysPanel = useCallback(() => {
    bpmnEditorStoreApi.setState((state) => {
      state.diagram.overlaysPanel.isOpen = !state.diagram.overlaysPanel.isOpen;
    });
  }, [bpmnEditorStoreApi]);
  return (
    <RF.Panel position="top-right">
      <Paper withBorder shadow="xs" p={4} radius="md">
        <Group gap={4} wrap="nowrap">
          <Button
            variant="plain"
            prefix={<Trash2Icon />}
            disabled={!hasSelection || readOnly || locked}
            onClick={(event) => {
              const canvas =
                event.currentTarget.closest<HTMLElement>(".react-flow");
              const nodes = flow.getNodes().filter((node) => node.selected);
              const edges = flow.getEdges().filter((edge) => edge.selected);
              if (readOnly || locked || (!nodes.length && !edges.length))
                return;
              // The fork's onBeforeDelete owns one atomic semantic + DI command,
              // including incident flows and rejected-command rollback.
              void flow.deleteElements({ nodes, edges }).then(() => {
                // The controlled graph may remove elements in onBeforeDelete,
                // before RF returns its deleted arrays. Check the committed graph
                // instead, so a rejected command never steals focus.
                requestAnimationFrame(() => {
                  const currentCanvas = canvas?.isConnected
                    ? canvas
                    : document.querySelector<HTMLElement>(
                        ".myoxus-bpmn-diagram.react-flow",
                      );
                  const remaining = new Set(
                    [
                      ...(currentCanvas?.querySelectorAll<HTMLElement>(
                        ".react-flow__node, .react-flow__edge",
                      ) ?? []),
                    ].map((element) => element.dataset.id),
                  );
                  if (
                    currentCanvas &&
                    (nodes.some((node) => !remaining.has(node.id)) ||
                      edges.some((edge) => !remaining.has(edge.id)))
                  ) {
                    propertiesPanelFocusRef.current = null;
                    currentCanvas.focus({ preventScroll: true });
                    // The 500 ms settled-model emission can replace React Flow
                    // after a delete, dropping focus back to body. Do not steal
                    // focus if the user has entered another control meanwhile.
                    setTimeout(() => {
                      const nextCanvas = document.querySelector<HTMLElement>(
                        ".myoxus-bpmn-diagram.react-flow",
                      );
                      if (document.activeElement === document.body)
                        nextCanvas?.focus({ preventScroll: true });
                    }, 650);
                  }
                });
              });
            }}
          >
            {t.Delete()}
          </Button>
          <Popover
            open={diagram.overlaysPanel.isOpen}
            position="bottom-end"
            onOpenChange={(open) =>
              bpmnEditorStoreApi.setState((state) => {
                state.diagram.overlaysPanel.isOpen = open;
              })
            }
          >
            <PopoverTarget>
              <IconButton
                tooltip={i18n.bpmnTopRightPanels.overlays}
                aria-expanded={diagram.overlaysPanel.isOpen}
                data-mantine-stop-propagation={
                  diagram.overlaysPanel.isOpen ? "true" : undefined
                }
                onKeyDown={(event) => {
                  if (diagram.overlaysPanel.isOpen && event.key === "Escape") {
                    event.preventDefault();
                    event.stopPropagation();
                    bpmnEditorStoreApi.setState((state) => {
                      state.diagram.overlaysPanel.isOpen = false;
                    });
                  }
                }}
                onClick={toggleOverlaysPanel}
              >
                <Settings2Icon />
              </IconButton>
            </PopoverTarget>
            <PopoverContent
              data-mantine-stop-propagation="true"
              onKeyDown={(event) => {
                if (event.key === "Escape") {
                  event.preventDefault();
                  event.stopPropagation();
                  bpmnEditorStoreApi.setState((state) => {
                    state.diagram.overlaysPanel.isOpen = false;
                  });
                }
              }}
            >
              <OverlaysPanel />
            </PopoverContent>
          </Popover>
          {!propertiesPanel.isOpen && (
            <Button
              ref={propertiesInvoker}
              variant="secondary"
              prefix={<SidebarIcon />}
              aria-label={i18n.bpmnTopRightPanels.propertiesPanel}
              aria-expanded={false}
              onClick={togglePropertiesPanel}
            >
              {i18n.bpmnTopRightPanels.propertiesPanel}
            </Button>
          )}
        </Group>
      </Paper>
    </RF.Panel>
  );
}
