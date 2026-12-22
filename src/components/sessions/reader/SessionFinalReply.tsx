import { memo, useCallback, useMemo, useState } from "react";
import { Copy } from "lucide-react";
import { useTranslation } from "react-i18next";

import { HoverTip } from "@/components/ui/hover-tip";
import { cn } from "@/lib/utils";
import type { SessionTextRange } from "@/types";
import {
  createHighlightedSnippet,
  findTextMatches,
  highlightTextRanges,
} from "../utils";
import { useReaderContext } from "./context";
import { useMoneyFormat } from "@/hooks/useMoneyFormat";
import { useReaderT } from "./i18n";
import {
  COLLAPSE_THRESHOLD,
  COLLAPSED_LENGTH,
  CollapseToggle,
  rowIconButton,
} from "./SessionQuestion";
import { SessionImage, SessionImageGrid } from "./SessionImage";
import {
  createCollapsedMarkdownPreview,
  hasHighlightableMarkdownMatch,
  SessionMarkdown,
} from "./SessionMarkdown";
import { formatTokens } from "./toolSummary";
import type { TurnFinal } from "./turns";

const SNIPPET_RADIUS = 60;

/** 原文中命中处前后各 60 字（命中藏在链接地址等不可见位置时兜底展示） */
const rawSnippets = (text: string, query: string, limit = 3) => {
  const snippets: ReturnType<typeof createHighlightedSnippet>[] = [];
  const matches = findTextMatches(text, query);
  let next = matches.next();
  let highlights: SessionTextRange[] = [];
  while (!next.done && snippets.length < limit) {
    const match = next.value;
    let start = Math.max(0, match.start - SNIPPET_RADIUS);
    let end = Math.min(text.length, match.end + SNIPPET_RADIUS);
    // 上下文边界也要保留完整码点，避免把 emoji 等代理对从中间切开。
    if (start > 0 && text.codePointAt(start - 1)! > 0xffff) start -= 1;
    if (end < text.length && text.codePointAt(end - 1)! > 0xffff) end += 1;
    // 相邻摘录的上下文可能重叠，保留上个窗口中仍可见的命中。
    highlights = highlights.filter((range) => range.end > start);
    while (!next.done && next.value.start < end) {
      highlights.push(next.value);
      next = matches.next();
    }
    snippets.push(createHighlightedSnippet(text, highlights, start, end));
  }
  return snippets;
};

export interface SessionFinalReplyProps {
  final: TurnFinal;
  /** 查找命中：长回复自动展开（规则 11） */
  forceExpanded: boolean;
}

/**
 * 最终回复：角色行（glyph + Agent 名 + 时间 + 模型）、Markdown 正文（视觉重点，无底色）、
 * 超过 3000 字折叠到 1500 字、复制。
 */
export const SessionFinalReply = memo(function SessionFinalReply({
  final,
  forceExpanded,
}: SessionFinalReplyProps) {
  const { t } = useTranslation();
  const rt = useReaderT();
  const { moneyCompact } = useMoneyFormat();
  const { style, projectDir, searchQuery, onCopy } = useReaderContext();
  const [expanded, setExpanded] = useState(false);
  const text = final.text;
  const long = text.length > COLLAPSE_THRESHOLD;
  const open = expanded || forceExpanded;
  const shown =
    long && !open
      ? createCollapsedMarkdownPreview(text, COLLAPSED_LENGTH)
      : text;

  const hiddenMatches = useMemo(() => {
    if (!searchQuery) return [];
    const terms =
      typeof searchQuery === "string" ? [searchQuery.trim()] : searchQuery;
    const normalized = text.toLowerCase();
    const snippets: ReturnType<typeof rawSnippets> = [];
    for (const term of terms) {
      if (!term || !normalized.includes(term.toLowerCase())) continue;
      if (hasHighlightableMarkdownMatch(text, term, projectDir)) continue;
      snippets.push(...rawSnippets(text, term, 3 - snippets.length));
      if (snippets.length === 3) break;
    }
    return snippets;
  }, [projectDir, searchQuery, text]);

  const renderLocalImage = useCallback(
    (path: string, alt: string) => (
      <SessionImage
        image={{
          source: { kind: "local_file", path },
          mediaType: "",
          size: 0,
          alt,
        }}
        alt={alt || path}
        variant="result"
        className="my-1"
      />
    ),
    [],
  );

  const cost = style.showStepCost ? final.cost : undefined;

  return (
    <div className="group/final relative min-w-0 px-1.5 py-1">
      {/* Agent 名、时间、模型已在头像旁那一行显示；这里只留悬停出现的复制 */}
      <div className="absolute end-0 top-0">
        <HoverTip
          content={t("sessionManager.copyShort", { defaultValue: "复制" })}
        >
          <button
            type="button"
            aria-label={t("sessionManager.copyReply", {
              defaultValue: "复制这条回复",
            })}
            onClick={() =>
              onCopy(
                text,
                t("sessionManager.messageCopied", {
                  defaultValue: "已复制这条消息",
                }),
              )
            }
            className={cn(rowIconButton, "group-hover/final:opacity-100")}
          >
            <Copy aria-hidden className="h-3.5 w-3.5" strokeWidth={1.5} />
          </button>
        </HoverTip>
      </div>
      <div className="pe-7">
        {text && (
          <SessionMarkdown
            content={shown}
            searchQuery={searchQuery}
            projectDir={projectDir}
            renderLocalImage={renderLocalImage}
          />
        )}
        {long && !forceExpanded && (
          <CollapseToggle
            expanded={expanded}
            total={text.length}
            onToggle={() => setExpanded((value) => !value)}
          />
        )}
        <SessionImageGrid
          images={final.images}
          variant="result"
          className="mt-2"
        />
        {cost && (cost.tokens !== undefined || cost.costUsd !== undefined) && (
          <div className="mt-1.5 text-caption tabular-nums text-fg-3">
            {cost.tokens !== undefined &&
              rt("summaryTokens", { tokens: formatTokens(cost.tokens) })}
            {cost.tokens !== undefined && cost.costUsd !== undefined && " · "}
            {cost.costUsd !== undefined && moneyCompact(cost.costUsd)}
          </div>
        )}
        {hiddenMatches.length > 0 && searchQuery && (
          <div className="mt-2 rounded-[8px] border border-border px-3 py-2 text-caption text-fg-2">
            <div className="mb-1 font-medium text-fg-3">{rt("rawMatch")}</div>
            {hiddenMatches.map((snippet, index) => (
              <p
                key={index}
                className="m-0 break-words font-mono [overflow-wrap:anywhere]"
              >
                {highlightTextRanges(snippet.text, snippet.highlights)}
              </p>
            ))}
          </div>
        )}
      </div>
    </div>
  );
});
