export type PersonalMetadataUpdate = {
  id: string;
  notes: string | null;
  tags: string[];
};

export function parseTagInput(input: string, original?: string[]): string[] {
  // 旧标签本身可能包含逗号，未编辑时保留原数组。
  if (original && input === original.join(", ")) return original;
  return [
    ...new Set(
      input
        .split(/[,，]/)
        .map((tag) => tag.trim())
        .filter(Boolean),
    ),
  ];
}

type Tagged = { tags?: string[] };

export function countTags(items: readonly Tagged[]): Map<string, number> {
  const counts = new Map<string, number>();
  for (const { tags } of items) {
    if (!tags) continue;
    for (const tag of new Set(tags)) {
      counts.set(tag, (counts.get(tag) ?? 0) + 1);
    }
  }
  return counts;
}

export function matchesTag(item: Tagged, filter: string | null): boolean {
  return filter === null || !!item.tags?.includes(filter);
}
