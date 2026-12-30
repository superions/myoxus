import type {
  BaseTextAttributes,
  BlockSnapshot,
  DeltaInsert,
} from "@virgultum/editor/store";

const MentionAttribute = "mention";
type ExtendedTextAttributes = BaseTextAttributes & {
  [MentionAttribute]: {
    member: string;
  };
};

export function findMentions(
  snapshot: BlockSnapshot | null | undefined,
): string[] {
  if (!snapshot || typeof snapshot !== "object") {
    return [];
  }
  const mentionedUserIds = new Set<string>();
  const textProp = snapshot.props?.text;
  if (
    textProp &&
    typeof textProp === "object" &&
    "delta" in (textProp as Record<string, unknown>)
  ) {
    const rawDelta = (textProp as { delta?: unknown }).delta;
    if (Array.isArray(rawDelta)) {
      for (const op of rawDelta as DeltaInsert<ExtendedTextAttributes>[]) {
        const member = op?.attributes?.[MentionAttribute]?.member;
        if (typeof member === "string" && member.length > 0) {
          mentionedUserIds.add(member);
        }
      }
    }
  }

  if (Array.isArray(snapshot.children)) {
    for (const block of snapshot.children) {
      findMentions(block).forEach((userId) => {
        mentionedUserIds.add(userId);
      });
    }
  }

  return Array.from(mentionedUserIds);
}
