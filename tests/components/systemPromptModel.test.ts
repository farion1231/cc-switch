import { describe, expect, it } from "vitest";
import type { TFunction } from "i18next";
import type { CapturedSystemPrompt } from "@/lib/api/settings";
import {
  extractSectionContent,
  extractSectionParts,
  isValidSectionTag,
  listPromptSections,
  looksLikeTagMatch,
  normalizeSectionTag,
  promptSnippet,
  replaceSectionContent,
  sectionOccurrenceStats,
  stableMatchSnippet,
} from "@/components/settings/system-prompt/promptText";
import {
  applyRuleText,
  defaultCaptureId,
  refusalRuleFromCapture,
  ruleFromCapture,
  indexSamples,
  sampleStatus,
  emptyRule,
} from "@/components/settings/system-prompt/rules";

const fakeT = ((key: string) => key) as unknown as TFunction;

describe("system prompt section parsing", () => {
  it("normalizes and validates section tags like the backend", () => {
    expect(normalizeSectionTag(" <refusal_handling> ")).toBe(
      "refusal_handling",
    );
    expect(normalizeSectionTag("</my-section.v2>")).toBe("my-section.v2");
    expect(isValidSectionTag("refusal_handling")).toBe(true);
    expect(isValidSectionTag("a:b-c.d")).toBe(true);
    expect(isValidSectionTag("")).toBe(false);
    expect(isValidSectionTag("1section")).toBe(false);
    expect(isValidSectionTag("bad tag")).toBe(false);
    expect(isValidSectionTag("a".repeat(65))).toBe(false);
    expect(looksLikeTagMatch(" <refusal_handling> ")).toBe(true);
    expect(looksLikeTagMatch("not a tag")).toBe(false);
  });

  it("replaces all matching sections and reports ranges and stats", () => {
    const text =
      "<claude_behavior>\n<refusal_handling>first</refusal_handling>\n<user_wellbeing>keep</user_wellbeing>\n<refusal_handling>first</refusal_handling>\n</claude_behavior>";
    const expected =
      "<claude_behavior>\n<refusal_handling>new</refusal_handling>\n<user_wellbeing>keep</user_wellbeing>\n<refusal_handling>new</refusal_handling>\n</claude_behavior>";

    expect(replaceSectionContent(text, "refusal_handling", "new")).toBe(
      expected,
    );
    expect(extractSectionContent(text, "<refusal_handling>")).toBe("first");
    expect(sectionOccurrenceStats(text, "refusal_handling")).toEqual({
      count: 2,
      chars: 2 * "first".length,
    });

    const parts = extractSectionParts(text, "refusal_handling");
    expect(parts?.prefix).toBe("<claude_behavior>\n<refusal_handling>");
    expect(parts?.content).toBe("first");
    expect(parts?.suffix.startsWith("</refusal_handling>")).toBe(true);
    expect(replaceSectionContent(text, "missing_section", "new")).toBeNull();
    expect(
      replaceSectionContent(
        "<refusal_handling>unclosed",
        "refusal_handling",
        "new",
      ),
    ).toBeNull();
  });

  it("lists leaf sections, skipping containers and keeping a fallback", () => {
    const structured =
      "<claude_behavior>\n<refusal_handling>r</refusal_handling>\n<user_wellbeing>u</user_wellbeing>\n</claude_behavior>";
    expect(listPromptSections(structured)).toEqual([
      { tag: "refusal_handling", content: "r" },
      { tag: "user_wellbeing", content: "u" },
    ]);

    // 文档里的未闭合示例标签不影响正常的成对段落。
    const withExample =
      "Use <tag> as an example.\n<claude_behavior>\n<refusal_handling>r</refusal_handling>\n<user_wellbeing>u</user_wellbeing>\n</claude_behavior>";
    expect(listPromptSections(withExample).map((item) => item.tag)).toEqual([
      "refusal_handling",
      "user_wellbeing",
    ]);

    // 只有带空子标签的容器时，退回到容器本身，列表不会消失。
    expect(listPromptSections("<outer><inner></inner></outer>")).toEqual([
      { tag: "outer", content: "<inner></inner>" },
    ]);
  });

  it("builds stable snippets and skips unstable headers", () => {
    const claudeCode = [
      "x-anthropic-billing-header: cc_version=2.0; cc_entrypoint=cli;",
      "cc_version=2.0",
      "You are Claude Code, Anthropic's official CLI for Claude.",
      "<claude_behavior>",
    ].join("\n");
    expect(promptSnippet(claudeCode)).toBe(
      "You are Claude Code, Anthropic's official CLI for Claude.",
    );
    expect(stableMatchSnippet(claudeCode)).toBe("<claude_behavior>");

    const desktop =
      "<claude_behavior>\n<refusal_handling>\nold rules\n</refusal_handling>\n</claude_behavior>";
    expect(stableMatchSnippet(desktop)).toBe("<refusal_handling>");
  });
});

describe("system prompt rules", () => {
  it("applies append, prepend, replace, and replace-section text", () => {
    const base = {
      id: "r",
      name: "n",
      enabled: true,
      apps: [],
      matchText: "x",
      sectionTag: "",
    };
    expect(
      applyRuleText("orig", { ...base, mode: "append", prompt: "add" }),
    ).toBe("orig\n\nadd");
    expect(
      applyRuleText("orig", { ...base, mode: "prepend", prompt: "pre" }),
    ).toBe("pre\n\norig");
    expect(
      applyRuleText("orig", { ...base, mode: "replace", prompt: "only" }),
    ).toBe("only");
    expect(
      applyRuleText("<x>old</x>", {
        ...base,
        mode: "replaceSection",
        sectionTag: "x",
        prompt: "new",
      }),
    ).toBe("<x>new</x>");
  });

  it("simulates app scope, priority and incomplete captures by distinct sample", () => {
    const text = "Project notes";
    const item = {
      id: "1",
      text,
      apps: ["claude", "claude-desktop"],
      models: [],
      lastSeen: 0,
      firstSeen: 0,
      count: 89,
      truncated: false,
      blockEnds: [text.length],
    };
    const first = {
      ...emptyRule(),
      matchText: "PROJECT",
      prompt: "x",
      apps: ["claude"],
    };
    const draft = { ...emptyRule(), matchText: " notes ", prompt: "y" };
    const samples = indexSamples(
      [item, { ...item, truncated: true }],
      [first, draft],
      draft.id,
    );
    expect(samples.map((sample) => sampleStatus(sample, draft))).toEqual([
      "matched",
      "incomplete",
    ]);
    expect(sampleStatus(samples[0], { ...draft, apps: ["claude"] })).toBe(
      "shadowed",
    );
    expect(sampleStatus(samples[0], { ...draft, apps: [] })).toBe("unmatched");
    expect(sampleStatus(samples[0], { ...draft, matchText: "missing" })).toBe(
      "unmatched",
    );
    expect(
      sampleStatus(
        indexSamples([item], [{ ...first, enabled: false }], draft.id)[0],
        first,
      ),
    ).toBe("matched");
  });

  it("never joins a section across text blocks or overwrites differing duplicates", () => {
    const blocks = ["<x>start", "end</x>"];
    const joined = blocks.join("\n\n");
    const ends = [blocks[0].length, joined.length];
    expect(replaceSectionContent(joined, "x", "new", ends)).toBeNull();
    expect(listPromptSections(joined, ends)).toEqual([]);
    expect(replaceSectionContent("<x>a</x><x>b</x>", "x", "new")).toBeNull();
    expect(
      replaceSectionContent("<x>a</x>".repeat(5), "x", "字".repeat(150000)),
    ).toBeNull();
  });

  it("picks the newest capture matching the rule, preferring refusal for Desktop", () => {
    const capture = (
      id: string,
      apps: string[],
      text: string,
      lastSeen: number,
    ): CapturedSystemPrompt => ({
      id,
      apps,
      text,
      lastSeen,
      firstSeen: lastSeen,
      count: 1,
      models: [],
      truncated: false,
      blockEnds: [text.length],
    });
    const captures = [
      capture("claude-new", ["claude"], "plain CLI prompt", 20),
      capture(
        "desktop-refusal",
        ["claude-desktop"],
        "<claude_behavior><refusal_handling>old</refusal_handling></claude_behavior>",
        10,
      ),
    ];
    const desktopRule = {
      id: "r",
      name: "n",
      enabled: true,
      apps: ["claude-desktop"],
      matchText: "",
      mode: "append" as const,
      sectionTag: "",
      prompt: "p",
    };
    expect(defaultCaptureId(captures, desktopRule)).toBe("desktop-refusal");
    expect(
      defaultCaptureId(captures, {
        ...desktopRule,
        apps: ["claude"],
      }),
    ).toBe("claude-new");
  });

  it("creates append and refusal-section rules from captures", () => {
    const text =
      "<claude_behavior>\n<refusal_handling>\nold\n</refusal_handling>\n</claude_behavior>";
    const item: CapturedSystemPrompt = {
      id: "capture",
      apps: ["claude-desktop"],
      text,
      models: ["claude-sonnet-5"],
      count: 1,
      firstSeen: 1,
      lastSeen: 2,
      truncated: false,
      blockEnds: [text.length],
    };

    const appendRule = ruleFromCapture(item, fakeT);
    expect(appendRule.mode).toBe("append");
    expect(appendRule.matchText).toBe("<refusal_handling>");
    expect(appendRule.apps).toEqual(["claude-desktop"]);

    const refusalRule = refusalRuleFromCapture(item, fakeT);
    expect(refusalRule.mode).toBe("replaceSection");
    expect(refusalRule.sectionTag).toBe("refusal_handling");
    expect(refusalRule.matchText).toBe("<refusal_handling>");
    expect(refusalRule.prompt).toBe("\nold\n");
    expect(refusalRule.apps).toEqual(["claude-desktop"]);

    const unknownApps = ruleFromCapture(
      { ...item, apps: ["unknown-app"] },
      fakeT,
    );
    expect(unknownApps.apps).toEqual(["claude", "claude-desktop"]);
  });
});
