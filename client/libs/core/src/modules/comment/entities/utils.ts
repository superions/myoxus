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

export function findMentions(snapshot: BlockSnapshot): string[] {
  const mentionedUserIds = new Set<string>();
  if (
    snapshot.props.text &&
    typeof snapshot.props.text === "object" &&
    "delta" in (snapshot.props.text as Record<string, unknown>)
  ) {
    const delta = (snapshot.props.text as any)
      .delta as DeltaInsert<ExtendedTextAttributes>[];
    for (const op of delta) {
      if (op.attributes?.[MentionAttribute]) {
        mentionedUserIds.add(op.attributes[MentionAttribute].member);
      }
    }
  }

  for (const block of snapshot.children) {
    findMentions(block).forEach((userId) => {
      mentionedUserIds.add(userId);
    });
  }

  return Array.from(mentionedUserIds);
}
