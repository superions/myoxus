import {
  EdgelessFrameManager,
  EdgelessFrameManagerIdentifier,
  isFrameBlock,
} from "@virgultum/canvas/blocks";
import { Bound, getBoundWithRotation } from "@virgultum/core/primitives/gfx";
import type { FrameBlockProps } from "@virgultum/core/models";
import { encodeClipboardBlobs } from "@virgultum/core/adapters";
import type { BlockStdScope } from "@virgultum/core/runtime";
import {
  generateKeyBetweenV2,
  type GfxModel,
  type SerializedElement,
} from "@virgultum/core/runtime/gfx";
import { type BlockSnapshot, BlockSnapshotSchema } from "@virgultum/core/store";
import DOMPurify from "dompurify";

import {
  collectFrameMorphChildIds,
  getSortedCloneElements,
  serializeElement,
  stampMorphKeyOnSerializedData,
} from "../utils/clone-utils";
import { isAttachmentBlock, isImageBlock } from "../utils/query";

type FrameSnapshot = BlockSnapshot & {
  props: FrameBlockProps;
};

export function createNewPresentationIndexes(
  raw: (SerializedElement | BlockSnapshot)[],
  std: BlockStdScope,
) {
  const frames = raw
    .filter((block): block is FrameSnapshot => {
      const { data } = BlockSnapshotSchema.safeParse(block);
      return data?.flavour === "myoxus:frame";
    })
    .sort((a, b) => EdgelessFrameManager.framePresentationComparator(a, b));

  const result = new Map<string, string>();
  if (frames.length === 0) {
    return result;
  }

  const frameMgr = std.get(EdgelessFrameManagerIdentifier);
  let before = frameMgr.generatePresentationIndex();
  frames.forEach((frame) => {
    result.set(frame.id, before);
    before = generateKeyBetweenV2(before, null);
  });

  return result;
}

export async function prepareClipboardData(
  selectedAll: GfxModel[],
  std: BlockStdScope,
) {
  const hasFrames = selectedAll.some(isFrameBlock);
  const elements = hasFrames
    ? getSortedCloneElements(selectedAll, std)
    : selectedAll;
  const frameChildIds = hasFrames
    ? collectFrameMorphChildIds(elements, std)
    : new Set<string>();
  const job = std.store.getTransformer();
  const selected = await Promise.all(
    elements.map(async (selected) => {
      const data = serializeElement(selected, elements, job);
      if (!data) {
        return;
      }
      if (isAttachmentBlock(selected) || isImageBlock(selected)) {
        await job.assetsManager.readFromBlob(data.props.sourceId as string);
      }
      return stampMorphKeyOnSerializedData(data, selected, frameChildIds);
    }),
  );
  const blobs = await encodeClipboardBlobs(job.assetsManager.getAssets());
  return {
    snapshot: selected.filter((d) => !!d),
    blobs,
  };
}

export function isPureFileInClipboard(clipboardData: DataTransfer) {
  const types = clipboardData.types;
  const allowedTypes = new Set([
    "Files",
    "text/plain",
    "text/html",
    "application/x-moz-file",
  ]);

  return (
    types.includes("Files") && types.every((type) => allowedTypes.has(type))
  );
}

export function tryGetSvgFromClipboard(clipboardData: DataTransfer) {
  try {
    const parser = new DOMParser();
    const svgDoc = parser.parseFromString(
      clipboardData.getData("text/plain"),
      "image/svg+xml",
    );
    const svg = svgDoc.documentElement;

    if (svg.tagName !== "svg" || !svg.hasAttribute("xmlns")) {
      return null;
    }
    const svgContent = DOMPurify.sanitize(svgDoc.documentElement, {
      USE_PROFILES: { svg: true },
    });
    const blob = new Blob([svgContent], { type: "image/svg+xml" });
    const file = new File([blob], "pasted-image.svg", {
      type: "image/svg+xml",
    });
    return file;
  } catch {
    return null;
  }
}

export function edgelessElementsBoundFromRawData(
  elementsRawData: (SerializedElement | BlockSnapshot)[],
) {
  if (elementsRawData.length === 0) return new Bound();

  let prev: Bound | null = null;

  for (const data of elementsRawData) {
    const { data: blockSnapshot } = BlockSnapshotSchema.safeParse(data);
    const bound = blockSnapshot
      ? getBoundFromGfxBlockSnapshot(blockSnapshot)
      : getBoundFromSerializedElement(data as SerializedElement);

    if (!bound) continue;
    if (!prev) prev = bound;
    else prev = prev.unite(bound);
  }

  return prev ?? new Bound();
}

function getBoundFromSerializedElement(element: SerializedElement) {
  return Bound.from(
    getBoundWithRotation({
      ...Bound.deserialize(element.xywh),
      rotate: typeof element.rotate === "number" ? element.rotate : 0,
    }),
  );
}

function getBoundFromGfxBlockSnapshot(snapshot: BlockSnapshot) {
  if (typeof snapshot.props.xywh !== "string") return null;
  return Bound.deserialize(snapshot.props.xywh);
}
