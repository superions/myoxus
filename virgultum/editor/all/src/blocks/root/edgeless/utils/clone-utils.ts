import {
  EdgelessFrameManagerIdentifier,
  isFrameBlock,
} from "@virgultum/canvas/blocks";
import {
  ConnectorElementModel,
  type FrameBlockProps,
  GroupElementModel,
  type SerializedConnectorElement,
  type SerializedGroupElement,
} from "@virgultum/core/models";
import { Bound, PointLocation } from "@virgultum/core/primitives/gfx";
import type { BlockStdScope } from "@virgultum/core/runtime";
import {
  getTopElements,
  getGfxManagedOwner,
  GfxBlockElementModel,
  type GfxModel,
  type GfxPrimitiveElementModel,
  isGfxGroupCompatibleModel,
  type SerializedElement,
} from "@virgultum/core/runtime/gfx";
import type { BlockSnapshot, Transformer } from "@virgultum/core/store";

/**
 * return all elements in the tree of the elements
 */
export function getSortedCloneElements(
  elements: GfxModel[],
  std?: BlockStdScope,
) {
  const frameManager = std?.getOptional(EdgelessFrameManagerIdentifier);
  const set = new Set<GfxModel>();
  elements.forEach((selected) => {
    const element = getGfxManagedOwner(selected) ?? selected;
    // Generic clone/image fallbacks retain semantic owners. Family clipboard
    // handlers own intentional subtree copies before this fallback.
    // this element subtree has been added
    if (set.has(element)) return;

    set.add(element);
    if (isFrameBlock(element) && frameManager) {
      frameManager
        .resolveFrameContents(element, { recursive: true })
        .forEach((descendant) => set.add(descendant));
    }
    if (isGfxGroupCompatibleModel(element)) {
      element.descendantElements.forEach((descendant) => set.add(descendant));
    }
  });
  return sortEdgelessElements([...set]);
}

export interface PrepareCloneDataOptions {
  /**
   * When duplicating one or more `myoxus:frame` slides, stamps
   * `morphKey: source.morphKey ?? source.id` onto every cloned child in the new
   * frame without mutating the source frame so Keynote/PowerPoint-style Morph
   * transitions match elements automatically.
   */
  readonly stampFrameMorphKeys?: boolean;
}

function readSourceMorphKey(element: GfxModel): string | undefined {
  const direct = (element as unknown as { morphKey?: unknown }).morphKey;
  if (typeof direct === "string" && direct.trim().length > 0) {
    return direct.trim();
  }
  const fromProps = (element as unknown as { props?: { morphKey?: unknown } })
    .props?.morphKey;
  if (typeof fromProps === "string" && fromProps.trim().length > 0) {
    return fromProps.trim();
  }
  const fromYMap = (
    element as unknown as { yMap?: { get?: (key: string) => unknown } }
  ).yMap?.get?.("morphKey");
  if (typeof fromYMap === "string" && fromYMap.trim().length > 0) {
    return fromYMap.trim();
  }
  return undefined;
}

export function collectFrameMorphChildIds(
  elements: readonly GfxModel[],
  std: BlockStdScope,
): Set<string> {
  const frameManager = std.getOptional(EdgelessFrameManagerIdentifier);
  const frameChildIds = new Set<string>();
  for (const element of elements) {
    if (isFrameBlock(element)) {
      if (frameManager) {
        for (const descendant of frameManager.resolveFrameContents(element, {
          recursive: true,
        })) {
          frameChildIds.add(descendant.id);
        }
      }
      if (isGfxGroupCompatibleModel(element)) {
        for (const descendant of element.descendantElements) {
          frameChildIds.add(descendant.id);
        }
      }
    }
  }
  return frameChildIds;
}

export function stampMorphKeyOnSerializedData<
  T extends SerializedElement | BlockSnapshot,
>(data: T, element: GfxModel, frameChildIds: ReadonlySet<string>): T {
  if (!frameChildIds.has(element.id)) {
    return data;
  }
  const stampedMorphKey = readSourceMorphKey(element) ?? element.id;
  if ("flavour" in data) {
    return {
      ...data,
      props: {
        ...data.props,
        morphKey: stampedMorphKey,
      },
    };
  }
  return {
    ...data,
    morphKey: stampedMorphKey,
  };
}

export function prepareCloneData(
  elements: GfxModel[],
  std: BlockStdScope,
  options?: PrepareCloneDataOptions,
) {
  elements = sortEdgelessElements(elements);
  const job = std.store.getTransformer();
  const frameChildIds = options?.stampFrameMorphKeys
    ? collectFrameMorphChildIds(elements, std)
    : new Set<string>();

  const res = elements.map((element) => {
    const data = serializeElement(element, elements, job);
    if (!data) {
      return data;
    }
    return stampMorphKeyOnSerializedData(data, element, frameChildIds);
  });
  return res.filter((d): d is SerializedElement | BlockSnapshot => !!d);
}

export function serializeElement(
  element: GfxModel,
  elements: GfxModel[],
  job: Transformer,
) {
  if (element instanceof GfxBlockElementModel) {
    const snapshot = job.blockToSnapshot(element);
    if (!snapshot) {
      return;
    }
    return { ...snapshot };
  } else if (element instanceof ConnectorElementModel) {
    return serializeConnector(element, elements);
  } else {
    return element.serialize();
  }
}

export function serializeConnector(
  connector: ConnectorElementModel,
  elements: GfxModel[],
) {
  const sourceId = connector.source?.id;
  const targetId = connector.target?.id;
  const serialized = connector.serialize();
  const absPath = connector.absolutePath;
  const fallbackBound =
    absPath.length === 0 ? Bound.deserialize(connector.xywh) : null;
  // if the source or target element not to be cloned
  // transfer connector position to absolute path (or serialized bound fallback)
  if (sourceId && elements.every((s) => s.id !== sourceId)) {
    serialized.source = {
      position:
        absPath.length > 0
          ? absPath[0]
          : new PointLocation([fallbackBound!.x, fallbackBound!.y]),
    };
  }
  if (targetId && elements.every((s) => s.id !== targetId)) {
    serialized.target = {
      position:
        absPath.length > 0
          ? absPath[absPath.length - 1]
          : new PointLocation([fallbackBound!.maxX, fallbackBound!.maxY]),
    };
  }
  return serialized;
}

/**
 * There are interdependencies between elements,
 * so they must be added in a certain order
 * @param elements edgeless model list
 * @returns sorted edgeless model list
 */
export function sortEdgelessElements(elements: GfxModel[]) {
  // Each element can depend on children (containers/frames) and connected
  // endpoints (connectors). Walk the full closure topologically so every
  // dependency — including cross-group/cross-frame connector endpoints — is
  // emitted before its consumer.

  if (elements.length === 0) return [];
  const result: GfxModel[] = [];

  const topElements = getTopElements(elements);

  const byId = new Map<string, GfxModel>();
  const collect = (element: GfxModel) => {
    if (byId.has(element.id)) return;
    byId.set(element.id, element);
    if (isGfxGroupCompatibleModel(element)) {
      element.childElements.forEach((child) => collect(child));
    }
  };
  topElements.forEach((element) => collect(element));

  // the connector element must be added after the connected elements
  const moveConnectorToEnd = (items: GfxModel[]) => {
    const connectors = items.filter(
      (element) => element instanceof ConnectorElementModel,
    );
    const rest = items.filter(
      (element) => !(element instanceof ConnectorElementModel),
    );
    return [...rest, ...connectors];
  };

  const visited = new Set<string>();
  const traverse = (element: GfxModel) => {
    if (visited.has(element.id)) return;
    visited.add(element.id);
    if (isGfxGroupCompatibleModel(element)) {
      moveConnectorToEnd(element.childElements).forEach((child) =>
        traverse(child),
      );
    }
    if (element instanceof ConnectorElementModel) {
      const sourceTarget = element.source.id
        ? byId.get(element.source.id)
        : undefined;
      if (sourceTarget) traverse(sourceTarget);
      const destTarget = element.target.id
        ? byId.get(element.target.id)
        : undefined;
      if (destTarget) traverse(destTarget);
    }
    result.push(element);
  };

  moveConnectorToEnd(topElements).forEach((element) => traverse(element));

  return result;
}

/**
 * map connector source & target ids
 * @param props serialized element props
 * @param ids old element id to new element id map
 * @returns updated element props
 */
export function mapConnectorIds(
  props: SerializedConnectorElement,
  ids: Map<string, string>,
) {
  if (props.source.id) {
    props.source.id = ids.get(props.source.id);
  }
  if (props.target.id) {
    props.target.id = ids.get(props.target.id);
  }
  return props;
}

/**
 * map group children ids
 * @param props serialized element props
 * @param ids old element id to new element id map
 * @returns updated element props
 */
export function mapGroupIds(
  props: SerializedGroupElement,
  ids: Map<string, string>,
) {
  if (props.children) {
    const newMap: Record<string, boolean> = {};
    for (const [key, value] of Object.entries(props.children)) {
      const newKey = ids.get(key);
      if (newKey) {
        newMap[newKey] = value;
      }
    }
    props.children = newMap;
  }
  return props;
}

/**
 * map frame children ids
 * @param props frame block props
 * @param ids old element id to new element id map
 * @returns updated frame block props
 */
export function mapFrameIds(props: FrameBlockProps, ids: Map<string, string>) {
  const oldChildIds = props.childElementIds
    ? Object.keys(props.childElementIds)
    : [];
  const newChildIds: Record<string, boolean> = {};
  oldChildIds.forEach((oldId) => {
    const newIds = ids.get(oldId);
    if (newIds) newChildIds[newIds] = true;
  });
  props.childElementIds = newChildIds;

  return props;
}

export function getElementProps(
  element: GfxPrimitiveElementModel,
  ids: Map<string, string>,
) {
  if (element instanceof ConnectorElementModel) {
    const props = element.serialize();
    const absPath = element.absolutePath;
    const fallbackBound =
      absPath.length === 0 ? Bound.deserialize(element.xywh) : null;
    if (props.source.id) {
      const mapped = ids.get(props.source.id);
      if (mapped) {
        props.source.id = mapped;
      } else {
        props.source = {
          position:
            absPath.length > 0
              ? absPath[0]
              : new PointLocation([fallbackBound!.x, fallbackBound!.y]),
        };
      }
    }
    if (props.target.id) {
      const mapped = ids.get(props.target.id);
      if (mapped) {
        props.target.id = mapped;
      } else {
        props.target = {
          position:
            absPath.length > 0
              ? absPath[absPath.length - 1]
              : new PointLocation([fallbackBound!.maxX, fallbackBound!.maxY]),
        };
      }
    }
    return props;
  }
  if (element instanceof GroupElementModel) {
    const props = element.serialize();
    return mapGroupIds(props, ids);
  }
  return element.serialize();
}
