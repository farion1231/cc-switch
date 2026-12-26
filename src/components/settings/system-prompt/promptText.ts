import { MAX_SECTION_TAG_LENGTH, REFUSAL_SECTION_TAG } from "./constants";

const SECTION_TAG_PATTERN = /^[A-Za-z_][A-Za-z0-9_.:-]*$/;
const TAG_ONLY_LINE_PATTERN = /^<\/?[A-Za-z_][A-Za-z0-9_.:-]*>$/;
const TAG_PATTERN = /<(\/?)([A-Za-z_][A-Za-z0-9_.:-]{0,63})>/g;
const TAG_NAME_SOURCE = "[A-Za-z_][A-Za-z0-9_.:-]{0,63}";
const CHILD_TAG_PATTERN = new RegExp(`</?${TAG_NAME_SOURCE}>`);
const LITERAL_TAG_PATTERN = new RegExp(`^<${TAG_NAME_SOURCE}>$`);

export type PromptSection = {
  tag: string;
  content: string;
};

export type SectionParts = {
  prefix: string;
  content: string;
  suffix: string;
};

type SectionRange = {
  contentStart: number;
  contentEnd: number;
};

export function normalizeSectionTag(raw: string): string {
  return raw.trim().replace(/^<\/?/, "").replace(/\/?>$/, "").trim();
}

export function isValidSectionTag(tag: string): boolean {
  return (
    tag.length > 0 &&
    tag.length <= MAX_SECTION_TAG_LENGTH &&
    SECTION_TAG_PATTERN.test(tag)
  );
}

export function isUnstablePromptHeader(line: string): boolean {
  return (
    /^x-anthropic-billing-header\s*:/i.test(line) ||
    /^cc_(version|entrypoint)\s*=/i.test(line)
  );
}

export function promptSnippet(text: string): string {
  const lines = text
    .split(/\r?\n/)
    .map((item) => item.trim())
    .filter(Boolean);
  const useful = lines.filter(
    (line) =>
      !isUnstablePromptHeader(line) && !TAG_ONLY_LINE_PATTERN.test(line),
  );
  const line =
    useful.find((item) => item.length >= 12) ?? useful[0] ?? lines[0] ?? "";
  return line.length > 160 ? `${line.slice(0, 160)}...` : line;
}

/** 生成不会随着客户端版本/请求头变化的稳定命中片段。 */
export function stableMatchSnippet(text: string): string {
  for (const tag of [
    REFUSAL_SECTION_TAG,
    "claude_behavior",
    "application_details",
  ]) {
    if (text.includes(`<${tag}>`)) return `<${tag}>`;
  }
  const lines = text
    .split(/\r?\n/)
    .map((item) => item.trim())
    .filter((line) => Boolean(line) && !isUnstablePromptHeader(line));
  const line =
    lines.find(
      (item) => item.length >= 16 && !TAG_ONLY_LINE_PATTERN.test(item),
    ) ??
    lines[0] ??
    text.trim();
  return line.length > 120 ? line.slice(0, 120) : line;
}

/** 与后端 `proxy::system_prompt::replace_section` 相同：匹配所有完整的同名段落。 */
function findSectionRanges(
  text: string,
  tagInput: string,
  blockEnds: number[] = [text.length],
): SectionRange[] {
  const tag = normalizeSectionTag(tagInput);
  if (!isValidSectionTag(tag)) return [];
  const open = `<${tag}>`;
  const close = `</${tag}>`;
  const ranges: SectionRange[] = [];
  let offset = 0;
  for (const end of blockEnds) {
    const block = text.slice(offset, end);
    let cursor = 0;
    while (cursor < block.length) {
      const start = block.indexOf(open, cursor);
      if (start < 0) break;
      const inner = start + open.length;
      const stop = block.indexOf(close, inner);
      if (stop < 0) break;
      ranges.push({ contentStart: offset + inner, contentEnd: offset + stop });
      cursor = stop + close.length;
    }
    offset = end + 2;
  }
  return ranges;
}

const utf8 = new TextEncoder();

export function sectionStatus(
  text: string,
  tag: string,
  replacement: string,
  blockEnds?: number[],
) {
  return checkRanges(
    text,
    findSectionRanges(text, tag, blockEnds),
    replacement,
  );
}

function checkRanges(
  text: string,
  ranges: SectionRange[],
  replacement: string,
) {
  if (!ranges.length) return "unmatched";
  const first = text.slice(ranges[0].contentStart, ranges[0].contentEnd);
  if (
    ranges.some(
      ({ contentStart, contentEnd }) =>
        text.slice(contentStart, contentEnd) !== first,
    )
  )
    return "differing";
  const growth =
    (utf8.encode(replacement).length - utf8.encode(first).length) *
    ranges.length;
  return growth > 2 * 1024 * 1024 ? "oversized" : "matched";
}

export function replaceSectionContent(
  text: string,
  tagInput: string,
  replacement: string,
  blockEnds?: number[],
): string | null {
  const ranges = findSectionRanges(text, tagInput, blockEnds);
  if (checkRanges(text, ranges, replacement) !== "matched") return null;
  let result = "";
  let cursor = 0;
  for (const range of ranges) {
    result += text.slice(cursor, range.contentStart) + replacement;
    cursor = range.contentEnd;
  }
  return result + text.slice(cursor);
}

export function extractSectionContent(
  text: string,
  tagInput: string,
  blockEnds?: number[],
): string | null {
  const [range] = findSectionRanges(text, tagInput, blockEnds);
  return range ? text.slice(range.contentStart, range.contentEnd) : null;
}

/** 拆出目标段落的前文、内文与后文，用于在原文上下文中就地编辑。 */
export function extractSectionParts(
  text: string,
  tagInput: string,
  blockEnds?: number[],
): SectionParts | null {
  const [range] = findSectionRanges(text, tagInput, blockEnds);
  if (!range) return null;
  return {
    prefix: text.slice(0, range.contentStart),
    content: text.slice(range.contentStart, range.contentEnd),
    suffix: text.slice(range.contentEnd),
  };
}

/** 统计同名段落在原文中出现的次数与总字符数（后端会替换所有同名段落）。 */
export function sectionOccurrenceStats(
  text: string,
  tagInput: string,
  blockEnds?: number[],
): { count: number; chars: number } {
  const ranges = findSectionRanges(text, tagInput, blockEnds);
  return {
    count: ranges.length,
    chars: ranges.reduce(
      (total, range) => total + range.contentEnd - range.contentStart,
      0,
    ),
  };
}

/** 列出捕获提示词里成对且有实际内容的顶层段落（最多到第二层），供替换段落时挑选。 */
export function listPromptSections(
  text: string,
  blockEnds: number[] = [text.length],
): PromptSection[] {
  if (blockEnds.length !== 1) {
    const sections = new Map<string, PromptSection>();
    let offset = 0;
    for (const end of blockEnds) {
      for (const section of listPromptSections(text.slice(offset, end))) {
        if (!sections.has(section.tag)) sections.set(section.tag, section);
      }
      offset = end + 2;
    }
    return [...sections.values()];
  }
  type Candidate = {
    tag: string;
    content: string;
    order: number;
    depth: number;
    hasChildTag: boolean;
  };
  const candidates: Candidate[] = [];
  const pairs: Array<{
    tag: string;
    content: string;
    openStart: number;
    closeStart: number;
  }> = [];
  const stack: Array<{ tag: string; start: number }> = [];
  for (const match of text.matchAll(TAG_PATTERN)) {
    const tag = match[2];
    const start = match.index ?? 0;
    if (match[1] !== "/") {
      stack.push({ tag, start });
      continue;
    }
    let openIndex = -1;
    for (let i = stack.length - 1; i >= 0; i--) {
      if (stack[i].tag === tag) {
        openIndex = i;
        break;
      }
    }
    if (openIndex < 0) continue;
    const open = stack[openIndex];
    stack.length = openIndex;
    pairs.push({
      tag,
      content: text.slice(open.start + tag.length + 2, start),
      openStart: open.start,
      closeStart: start,
    });
  }
  // 深度按「成功配对的标签区间」重新计算：未闭合的示例标签（如文档里的 <tag>）
  // 不参与嵌套深度，否则会把真正的顶层段落全挤到深层筛掉。
  pairs.sort(
    (a, b) => a.openStart - b.openStart || b.closeStart - a.closeStart,
  );
  const openPairs: typeof pairs = [];
  for (const pair of pairs) {
    while (
      openPairs.length > 0 &&
      openPairs[openPairs.length - 1].closeStart < pair.openStart
    ) {
      openPairs.pop();
    }
    const depth = openPairs.length;
    openPairs.push(pair);
    if (!pair.content.trim()) continue;
    // 更深层或本身就是容器的段落（例如 <claude_behavior>）不适合列为「可替换段落」。
    const hasChildTag = CHILD_TAG_PATTERN.test(pair.content);
    candidates.push({
      tag: pair.tag,
      content: pair.content,
      order: pair.openStart,
      depth,
      hasChildTag,
    });
  }
  const byTag = new Map<string, Candidate>();
  for (const candidate of candidates) {
    const previous = byTag.get(candidate.tag);
    if (
      !previous ||
      candidate.depth < previous.depth ||
      (candidate.depth === previous.depth && candidate.order < previous.order)
    ) {
      byTag.set(candidate.tag, candidate);
    }
  }
  const unique = [...byTag.values()];
  const preferred = unique.filter(
    (item) => item.depth <= 1 && !(item.depth === 0 && item.hasChildTag),
  );
  if (preferred.length > 0) {
    return preferred
      .sort((a, b) => a.order - b.order)
      .map((item) => ({ tag: item.tag, content: item.content }));
  }
  // 非标准结构（存在未闭合的示例标签）时，至少保留叶子段落，避免列表整个消失。
  const leaf = unique.filter((item) => !item.hasChildTag);
  const fallback = leaf.length > 0 ? leaf : unique;
  return fallback
    .sort((a, b) => a.depth - b.depth || a.order - b.order)
    .slice(0, 40)
    .map((item) => ({ tag: item.tag, content: item.content }));
}

export function looksLikeTagMatch(raw: string): boolean {
  return LITERAL_TAG_PATTERN.test(raw.trim());
}
