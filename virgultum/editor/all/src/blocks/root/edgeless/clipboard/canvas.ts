import {
  CanvasElementType,
  type ClipboardConfigCreationContext,
  EdgelessCRUDIdentifier,
} from "@virgultum/canvas-runtime/surface";
import {
  Bound,
  type SerializedXYWH,
  Vec,
} from "@virgultum/core/primitives/gfx";
import type { Connection } from "@virgultum/core/models";
import { TelemetryProvider } from "@virgultum/core/services";
import type { BlockStdScope } from "@virgultum/core/runtime";
import type {
  GfxPrimitiveElementModel,
  SerializedElement,
} from "@virgultum/core/runtime/gfx";
import * as Y from "yjs";

const { GROUP, CONNECTOR } = CanvasElementType;

export type PendingConnectorEndpointRemap = {
  connectorId: string;
  oldSource?: Connection;
  oldTarget?: Connection;
};

export function createCanvasElement(
  std: BlockStdScope,
  clipboardData: SerializedElement,
  context: ClipboardConfigCreationContext,
  newXYWH: SerializedXYWH,
  pendingConnectorRemaps?: PendingConnectorEndpointRemap[],
) {
  let deferredSource: Connection | undefined;
  let deferredTarget: Connection | undefined;

  if (clipboardData.type === GROUP) {
    const yMap = new Y.Map();
    const children = clipboardData.children ?? {};

    for (const [key, value] of Object.entries(children)) {
      const newKey = context.oldToNewIdMap.get(key);
      if (!newKey) {
        console.error(
          `Copy failed: cannot find the copied child in group, key: ${key}`,
        );
        return null;
      }
      yMap.set(newKey, value);
    }
    clipboardData.children = yMap;
    clipboardData.xywh = newXYWH;
  } else if (clipboardData.type === CONNECTOR) {
    const source = clipboardData.source as Connection;
    const target = clipboardData.target as Connection;

    const oldBound = Bound.deserialize(clipboardData.xywh);
    const newBound = Bound.deserialize(newXYWH);
    const offset = Vec.sub([newBound.x, newBound.y], [oldBound.x, oldBound.y]);

    if (source.id) {
      const mapped = context.oldToNewIdMap.get(source.id);
      if (mapped) {
        source.id = mapped;
      } else {
        // Endpoint (e.g. an enclosing Frame/Group) has not been created yet or
        // failed creation: detach temporarily instead of tethering back to the
        // original canvas element, and remap once all pasted elements exist.
        deferredSource = { ...source };
        clipboardData.source = { position: [newBound.x, newBound.y] };
      }
    } else if (source.position) {
      source.position = Vec.add(source.position, offset);
    }

    if (target.id) {
      const mapped = context.oldToNewIdMap.get(target.id);
      if (mapped) {
        target.id = mapped;
      } else {
        deferredTarget = { ...target };
        clipboardData.target = { position: [newBound.maxX, newBound.maxY] };
      }
    } else if (target.position) {
      target.position = Vec.add(target.position, offset);
    }
    // Keep the initial pasted bound (including any persisted labelXYWH) aligned
    // with the paste target so synchronous frame attachment runs against the
    // destination slide before connector-watcher refines the routed path.
    clipboardData.xywh = newXYWH;
    if (
      Array.isArray(clipboardData.labelXYWH) &&
      clipboardData.labelXYWH.length === 4 &&
      clipboardData.labelXYWH.every((v) => typeof v === "number")
    ) {
      const [lx, ly, lw, lh] = clipboardData.labelXYWH as [
        number,
        number,
        number,
        number,
      ];
      clipboardData.labelXYWH = [lx + offset[0], ly + offset[1], lw, lh];
    }
  } else {
    clipboardData.xywh = newXYWH;
  }

  clipboardData.lockedBySelf = false;

  const crud = std.get(EdgelessCRUDIdentifier);

  const id = crud.addElement(
    clipboardData.type as CanvasElementType,
    clipboardData,
  );
  if (!id) {
    return null;
  }
  std.getOptional(TelemetryProvider)?.track("CanvasElementAdded", {
    control: "canvas:paste",
    page: "whiteboard editor",
    module: "toolbar",
    segment: "toolbar",
    type: clipboardData.type as string,
  });
  const element = crud.getElementById(id) as GfxPrimitiveElementModel;
  if (!element) {
    console.error(`Copy failed: cannot find the copied element, id: ${id}`);
    return null;
  }
  // Mermaid projection metadata is persisted beside the primitive fields.
  // Surface construction initializes only schema fields; restore this existing
  // namespace before a pasted Mermaid owner validates and adopts its children.
  for (const [key, value] of Object.entries(clipboardData))
    if (key.startsWith("mermaid")) element.yMap.set(key, value);
  if ((deferredSource || deferredTarget) && pendingConnectorRemaps) {
    pendingConnectorRemaps.push({
      connectorId: element.id,
      oldSource: deferredSource,
      oldTarget: deferredTarget,
    });
  }
  return element;
}
