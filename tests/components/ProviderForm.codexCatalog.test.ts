import { describe, expect, it } from "vitest";
import { normalizeCodexCatalogModelsForSave } from "@/components/providers/forms/ProviderForm";
import {
  mapCodexCatalogModelForForm,
  migrateLegacyOfficialSpeedTiers,
} from "@/components/providers/forms/hooks/useCodexConfigState";

describe("ProviderForm Codex catalog helpers", () => {
  it("normalizes catalog rows and removes empty or duplicate models", () => {
    expect(
      normalizeCodexCatalogModelsForSave([
        { model: " deepseek-v4-flash ", displayName: " DeepSeek " },
        { model: "deepseek-v4-flash", displayName: "Duplicate" },
        { model: "", displayName: "Empty" },
        { model: "kimi-k2", contextWindow: "128000 tokens" },
      ]),
    ).toEqual([
      { model: "deepseek-v4-flash", displayName: "DeepSeek" },
      // 非法 token 整字段丢弃，与后端 parse_codex_positive_u64 的弃值语义一致
      { model: "kimi-k2" },
    ]);
  });

  it("normalizes decimal and K/M context-window tokens and drops invalid values", () => {
    expect(
      normalizeCodexCatalogModelsForSave([
        { model: "a", contextWindow: "1M" },
        { model: "b", contextWindow: "256k" },
        { model: "c", contextWindow: "500000" },
        { model: "d", contextWindow: 1000000 },
        { model: "e", contextWindow: " 128K " },
        { model: "f", contextWindow: "0.5M" },
        { model: "g", contextWindow: "0" },
        { model: "h", contextWindow: "" },
        { model: "i" },
        // 小写 m / k 同样接受
        { model: "j", contextWindow: "2m" },
        // 超出 JS 安全整数范围，整字段丢弃
        // （数组/对象等非法形态编译期即被 CodexCatalogModel 类型拦下；
        //   运行时守卫兜底未经类型校验的数据）
        { model: "k", contextWindow: "99999999999999999999" },
        // 后端 parse_codex_positive_u64 用 u64::from_str，接受纯十进制的
        // 单个前导 +（旧版剥字实现同样得到 128000）；这里必须保留，
        // 否则手编的 "+128000" 只改供应商名称保存一次就会消失
        { model: "l", contextWindow: "+128000" },
        // 正号只兼容"整串十进制"：重复符号、符号后有空格、带 K/M 后缀
        // 都不属于后端 u64 的字符串契约，继续丢弃
        { model: "m", contextWindow: "++128" },
        { model: "n", contextWindow: "+ 128000" },
        { model: "o", contextWindow: "+1M" },
        { model: "p", contextWindow: "+" },
        // 负号与前导零：前者后端 unsigned 拒绝，后者按数值归一
        { model: "q", contextWindow: "-128000" },
        { model: "r", contextWindow: "+000128" },
        // 正数约束与安全整数边界
        { model: "s", contextWindow: "+0" },
        { model: "t", contextWindow: "+9007199254740992" },
      ]),
    ).toEqual([
      { model: "a", contextWindow: 1000000 },
      { model: "b", contextWindow: 256000 },
      { model: "c", contextWindow: 500000 },
      { model: "d", contextWindow: 1000000 },
      { model: "e", contextWindow: 128000 },
      { model: "f" },
      { model: "g" },
      { model: "h" },
      { model: "i" },
      { model: "j", contextWindow: 2000000 },
      { model: "k" },
      { model: "l", contextWindow: 128000 },
      { model: "m" },
      { model: "n" },
      { model: "o" },
      { model: "p" },
      { model: "q" },
      { model: "r", contextWindow: 128 },
      { model: "s" },
      { model: "t" },
    ]);
  });

  it("round-trips a hand-written string context window into a number instead of stripping it", () => {
    // 手编 JSON 的字符串窗口经加载映射保留原样，保存侧归一化为数值——
    // 旧的 [^\d] 剥字实现会把 "1M" 静默剥成 1。
    // +64000 额外避开 128000 恰等于后端默认值的盲区：若该字段被丢弃，
    // 运行时窗口会从 64000 变成默认值，这就不是"看起来没变"了。
    const roundTripped = normalizeCodexCatalogModelsForSave(
      [
        { model: "glm-5.2", context_window: "1M" },
        { model: "custom-a", context_window: "+128000" },
        { model: "custom-b", contextWindow: "+64000" },
      ].map(mapCodexCatalogModelForForm),
    );

    expect(roundTripped).toEqual([
      { model: "glm-5.2", contextWindow: 1000000 },
      { model: "custom-a", contextWindow: 128000 },
      { model: "custom-b", contextWindow: 64000 },
    ]);
  });

  it("preserves native-profile overrides (parallel tool calls + input modalities + base instructions)", () => {
    expect(
      normalizeCodexCatalogModelsForSave([
        {
          model: "MiniMax-M3",
          displayName: "MiniMax-M3",
          contextWindow: 1000000,
          supportsParallelToolCalls: true,
          inputModalities: ["text", "image"],
          baseInstructions:
            "  You are Codex, a coding agent based on MiniMax-M3.  ",
        },
        // false must be preserved (not dropped as falsy); empty modalities dropped;
        // empty/whitespace baseInstructions dropped
        {
          model: "mimo-v2.5-pro",
          supportsParallelToolCalls: false,
          inputModalities: [],
          baseInstructions: "   ",
        },
      ]),
    ).toEqual([
      {
        model: "MiniMax-M3",
        displayName: "MiniMax-M3",
        contextWindow: 1000000,
        supportsParallelToolCalls: true,
        inputModalities: ["text", "image"],
        baseInstructions: "You are Codex, a coding agent based on MiniMax-M3.",
      },
      { model: "mimo-v2.5-pro", supportsParallelToolCalls: false },
    ]);
  });

  it("preserves per-model reasoning levels and default level", () => {
    expect(
      normalizeCodexCatalogModelsForSave([
        {
          model: "deepseek-v4-flash",
          displayName: "DeepSeek V4 Flash",
          reasoningLevels: ["none", "low", "medium", "high", "xhigh", "max"],
          defaultReasoningLevel: " xhigh ",
        },
        // empty levels / whitespace default are dropped
        {
          model: "plain-model",
          reasoningLevels: [],
          defaultReasoningLevel: "   ",
        },
      ]),
    ).toEqual([
      {
        model: "deepseek-v4-flash",
        displayName: "DeepSeek V4 Flash",
        reasoningLevels: ["none", "low", "medium", "high", "xhigh", "max"],
        defaultReasoningLevel: "xhigh",
      },
      { model: "plain-model" },
    ]);
  });

  it("round-trips reasoning levels through load and save without loss", () => {
    // load→save 回环：加载映射（mapCodexCatalogModelForForm）与保存归一化
    // （normalizeCodexCatalogModelsForSave）各锁半边时，回环丢字段两边都测不出——
    // 而编辑保存丢表会让依赖逐模型档位的功能（zen 钳制）静默失效且 UI 无可察觉。
    const stored = [
      {
        model: "glm-5.2",
        displayName: "GLM 5.2",
        reasoningLevels: ["high", "max"],
      },
      // 手写/旧数据可能是 snake_case，加载侧兼容后保存侧同样要留住
      { model: "deepseek-v4-flash", reasoning_levels: ["low", "high", "max"] },
      { model: "glm-5.1" }, // toggle 型：无表，全程不得凭空造表
    ];

    const roundTripped = normalizeCodexCatalogModelsForSave(
      stored.map(mapCodexCatalogModelForForm),
    );

    expect(roundTripped).toEqual([
      {
        model: "glm-5.2",
        displayName: "GLM 5.2",
        reasoningLevels: ["high", "max"],
      },
      { model: "deepseek-v4-flash", reasoningLevels: ["low", "high", "max"] },
      { model: "glm-5.1" },
    ]);
  });

  it("round-trips per-model Fast and Lite flags without affecting other rows", () => {
    const stored = [
      { model: "fast-lite", fast: true, lite: true },
      { model: "disabled", fast: false, lite: false },
      { model: "legacy" },
    ];
    expect(
      normalizeCodexCatalogModelsForSave(
        stored.map(mapCodexCatalogModelForForm),
      ),
    ).toEqual(stored);
  });

  // 卡上旧的「保留官方 Fast 档」换成逐行 Fast：只补没单独设过的 GPT 模型。
  it("turns the legacy card Fast switch into per-model Fast on GPT rows", () => {
    const rows = [
      { model: "gpt-6-sol" },
      { model: "openai/gpt-5.5" },
      { model: "gpt-6", fast: false },
      { model: "glm-5" },
    ];
    expect(migrateLegacyOfficialSpeedTiers(rows, true)).toEqual([
      { model: "gpt-6-sol", fast: true },
      { model: "openai/gpt-5.5", fast: true },
      { model: "gpt-6", fast: false },
      { model: "glm-5" },
    ]);
    expect(migrateLegacyOfficialSpeedTiers(rows, false)).toBe(rows);
  });

  it("round-trips the per-model tool mode and drops unknown values", () => {
    const save = (models: unknown[]) =>
      normalizeCodexCatalogModelsForSave(
        models.map(mapCodexCatalogModelForForm),
      );
    const stored = [
      { model: "gemini", toolMode: "code_mode_only" },
      { model: "gpt-6-sol", toolMode: "direct" },
      { model: "unset" },
    ];
    expect(save(stored)).toEqual(stored);
    expect(
      save([
        { model: "snake", tool_mode: "code_mode_only" },
        { model: "unknown", toolMode: "code_mode" },
      ]),
    ).toEqual([
      { model: "snake", toolMode: "code_mode_only" },
      { model: "unknown" },
    ]);
  });

  it("ignores non-boolean tier values", () => {
    const stored = [
      { model: "invalid", fast: "true", lite: "false" },
      { model: "absent", fast: 1, lite: null },
    ];
    expect(
      normalizeCodexCatalogModelsForSave(
        stored.map(mapCodexCatalogModelForForm),
      ),
    ).toEqual([{ model: "invalid" }, { model: "absent" }]);
  });

  it("trims reasoning level values on save", () => {
    // 手编 JSON 里的 " high " 不得原样落库/发给上游。
    expect(
      normalizeCodexCatalogModelsForSave([
        { model: "glm-5.2", reasoningLevels: [" high ", "max"] },
      ]),
    ).toEqual([{ model: "glm-5.2", reasoningLevels: ["high", "max"] }]);
  });
});
