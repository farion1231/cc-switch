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
  ruleMatchesText,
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
      "<claude_behavior>\n<refusal_handling>first</refusal_handling>\n<user_wellbeing>keep</user_wellbeing>\n<refusal_handling>second</refusal_handling>\n</claude_behavior>";
    const expected =
      "<claude_behavior>\n<refusal_handling>new</refusal_handling>\n<user_wellbeing>keep</user_wellbeing>\n<refusal_handling>new</refusal_handling>\n</claude_behavior>";

    expect(replaceSectionContent(text, "refusal_handling", "new")).toBe(
      expected,
    );
    expect(extractSectionContent(text, "<refusal_handling>")).toBe("first");
    expect(sectionOccurrenceStats(text, "refusal_handling")).toEqual({
      count: 2,
      chars: "first".length + "second".length,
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

  it("matches text case-insensitively and requires a non-empty prompt", () => {
    expect(
      ruleMatchesText(
        { matchText: "<REFUSAL_HANDLING>", prompt: "relax" },
        "<refusal_handling>old</refusal_handling>",
      ),
    ).toBe(true);
    expect(
      ruleMatchesText({ matchText: "missing", prompt: "relax" }, "text"),
    ).toBe(false);
    expect(ruleMatchesText({ matchText: "text", prompt: "   " }, "text")).toBe(
      false,
    );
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
    const item: CapturedSystemPrompt = {
      id: "capture",
      apps: ["claude-desktop"],
      text: "<claude_behavior>\n<refusal_handling>\nold\n</refusal_handling>\n</claude_behavior>",
      models: ["claude-sonnet-5"],
      count: 1,
      firstSeen: 1,
      lastSeen: 2,
      truncated: false,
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
