// SPDX-License-Identifier: AGPL-3.0-or-later

import { Button, Group, MyoxusText, Stack } from "@myoxus/ui-facade";
import {
  mermaidMessages as messages,
  type MermaidPacketReactHostProps,
} from "@virgultum/block-mermaid";
import { MermaidDataValue } from "../mermaid-data-value";
import { DIAGRAM_POPOVER_WIDTH } from "../editor-chrome/diagram-studio/popover-widths";
export function PacketDataPopover({
  props,
  onClose,
}: {
  props: MermaidPacketReactHostProps;
  onClose: () => void;
}) {
  return (
    <Stack gap="sm" p="sm" w={DIAGRAM_POPOVER_WIDTH.panel}>
      <MyoxusText typographySlot="dense-label">
        {messages.treemapData()}
      </MyoxusText>
      <MermaidDataValue
        label={messages.treemapData()}
        value={props.model.fields.map((field) => ({
          label: field.label,
          startBit: field.startBit,
          endBit: field.endBit,
          width: field.width,
          sourceForm: field.sourceForm,
        }))}
        readonly
        onChange={() => {}}
      />
      <Group justify="flex-end">
        <Button variant="plain" onClick={onClose}>
          {messages.cancel()}
        </Button>
      </Group>
    </Stack>
  );
}
