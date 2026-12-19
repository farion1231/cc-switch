//! Static default and repair pricing rows for model_pricing.
//!
//! Kept separate from schema.rs so table/migration code stays readable and pricing data
//! changes have a focused review surface.

pub(super) type SeedPricingRow = (
    &'static str,
    &'static str,
    &'static str,
    &'static str,
    &'static str,
    &'static str,
);

pub(super) const SEED_PRICING_ROWS: &[SeedPricingRow] = &[
    // Claude Fable 5.2（2026-11-11 核对官方标准价；缓存写入为 5 分钟 TTL）
    // 来源：https://www.anthropic.com/pricing#api；fast mode 为 2x 标准价，不入表。
    (
        "claude-fable-5-2",
        "Claude Fable 5.2",
        "8",
        "40",
        "0.20",
        "10",
    ),
    // Claude Mythos 5.2（2026-11-09 发布，仅限验证机构；与 Fable 5.2 同规格同价）
    // 来源：https://platform.claude.com/docs/en/about-claude/pricing
    (
        "claude-mythos-5-2",
        "Claude Mythos 5.2",
        "8",
        "40",
        "0.20",
        "10",
    ),
    // Claude Fable 5.1 / Mythos 5.1（2026-09-01 发布；同 Fable 5 价，
    // 但缓存读为 0.025x = $0.25，非 Fable 5 的 $1）
    (
        "claude-fable-5-1",
        "Claude Fable 5.1",
        "10",
        "50",
        "0.25",
        "12.50",
    ),
    (
        "claude-mythos-5-1",
        "Claude Mythos 5.1",
        "10",
        "50",
        "0.25",
        "12.50",
    ),
    // Claude Fable 5（Opus 之上的新档）
    (
        "claude-fable-5",
        "Claude Fable 5",
        "10",
        "50",
        "1.00",
        "12.50",
    ),
    (
        "claude-mythos-5",
        "Claude Mythos 5",
        "10",
        "50",
        "1.00",
        "12.50",
    ),
    // Claude Opus 5.5（2026-09-23 发布；缓存读为 0.05x = $0.20，非常规 0.1x 的
    // $0.40，也非 Opus 5 的 $0.50；fast mode $8/$40 不入表）
    ("claude-opus-5-5", "Claude Opus 5.5", "4", "20", "0.20", "5"),
    // Claude Opus 5（与 Opus 4.8 同价位；fast mode $10/$50 不入表）
    ("claude-opus-5", "Claude Opus 5", "5", "25", "0.50", "6.25"),
    // Claude 4.8 系列
    (
        "claude-opus-4-8",
        "Claude Opus 4.8",
        "5",
        "25",
        "0.50",
        "6.25",
    ),
    // Claude Sonnet 5.5（2026-09-28 发布；同 Sonnet 5 价，但缓存读为
    // 0.05x = $0.10，非 Sonnet 5 的 $0.20）
    (
        "claude-sonnet-5-5",
        "Claude Sonnet 5.5",
        "2",
        "10",
        "0.10",
        "2.50",
    ),
    // Claude Haiku 5.5（2026-10-07 发布；按提示词长度分档，表内只存
    // 10 万 token 以内的标准档，超过时 $0.50/$2.50 的高档不入表）
    (
        "claude-haiku-5-5",
        "Claude Haiku 5.5",
        "0.10",
        "0.50",
        "0.01",
        "0.125",
    ),
    // Claude Sonnet 5（官方定价页 2026-09 确认：$2/$10 介绍价转为正式价，
    // 原定 09-01 涨至 $3/$15 取消）
    (
        "claude-sonnet-5",
        "Claude Sonnet 5",
        "2",
        "10",
        "0.20",
        "2.50",
    ),
    // Claude 4.7 系列
    (
        "claude-opus-4-7",
        "Claude Opus 4.7",
        "5",
        "25",
        "0.50",
        "6.25",
    ),
    // Claude 4.6 系列（裸 id 行覆盖无日期后缀的日志变体，与 dated 行同价）
    (
        "claude-opus-4-6",
        "Claude Opus 4.6",
        "5",
        "25",
        "0.50",
        "6.25",
    ),
    (
        "claude-sonnet-4-6",
        "Claude Sonnet 4.6",
        "3",
        "15",
        "0.30",
        "3.75",
    ),
    (
        "claude-opus-4-6-20260206",
        "Claude Opus 4.6",
        "5",
        "25",
        "0.50",
        "6.25",
    ),
    (
        "claude-sonnet-4-6-20260217",
        "Claude Sonnet 4.6",
        "3",
        "15",
        "0.30",
        "3.75",
    ),
    // Claude 4.5 系列
    (
        "claude-opus-4-5-20251101",
        "Claude Opus 4.5",
        "5",
        "25",
        "0.50",
        "6.25",
    ),
    (
        "claude-sonnet-4-5-20250929",
        "Claude Sonnet 4.5",
        "3",
        "15",
        "0.30",
        "3.75",
    ),
    (
        "claude-haiku-4-5-20251001",
        "Claude Haiku 4.5",
        "1",
        "5",
        "0.10",
        "1.25",
    ),
    // Claude 4 系列 (Legacy Models)
    (
        "claude-opus-4-20250514",
        "Claude Opus 4",
        "15",
        "75",
        "1.50",
        "18.75",
    ),
    (
        "claude-opus-4-1-20250805",
        "Claude Opus 4.1",
        "15",
        "75",
        "1.50",
        "18.75",
    ),
    (
        "claude-sonnet-4-20250514",
        "Claude Sonnet 4",
        "3",
        "15",
        "0.30",
        "3.75",
    ),
    // Claude 3.5 系列
    (
        "claude-3-5-haiku-20241022",
        "Claude 3.5 Haiku",
        "0.80",
        "4",
        "0.08",
        "1",
    ),
    (
        "claude-3-5-sonnet-20241022",
        "Claude 3.5 Sonnet",
        "3",
        "15",
        "0.30",
        "3.75",
    ),
    // GPT-6 系列（Astra 2026-09-04 发布，1.05M 窗口；Sol / Luna 2026-09-22 发布）
    // 2026-09-23 核对官方价页 + 模型页 + models.dev：录入 Standard 短上下文价，
    // cache read 0.1×、cache write 1.25× 输入价。>272K 长上下文档（输入与缓存 2×、输出 1.5×）、
    // Batch/Flex、Fast mode、区域加价本表无法表达，与 gpt-5.5 同样忽略。
    // effort 档 low/medium/high/xhigh 由查价剥后缀回落到本行；max 不在剥离列表
    //（会与 *-max 真 id 撞名），不另加后缀行。
    ("gpt-6-astra", "GPT-6 Astra", "10", "50", "1", "12.5"),
    // GPT-6.2 Sol / Astra（2026-11-17 发布）：2026-11-17 核对官方模型页 + 价页 + models.dev，
    // 取 Standard ≤272K 短上下文价，cache write 取 30 分钟档（12 小时档为 2 倍）。
    // 长上下文档、Batch/Fast/Ultrafast 与 astra-law 配置本表无法表达，同 GPT-6 一样忽略。
    // https://developers.openai.com/api/docs/models/gpt-6.2-sol
    // https://developers.openai.com/api/docs/models/gpt-6.2-astra
    ("gpt-6.2-sol", "GPT-6.2 Sol", "2", "10", "0.10", "2.50"),
    ("gpt-6.2-astra", "GPT-6.2 Astra", "8", "40", "0.40", "10"),
    // Standard 短上下文价，缓存写入按 30 分钟计。
    // https://developers.openai.com/api/docs/models/gpt-6.3-astra
    ("gpt-6.3-astra", "GPT-6.3 Astra", "8", "40", "0.40", "10"),
    // GPT-6.1 Sol: Standard short-context pricing; cached input is 0.05× input.
    // https://developers.openai.com/api/docs/models/gpt-6.1-sol
    ("gpt-6.1-sol", "GPT-6.1 Sol", "2", "10", "0.10", "2.50"),
    // GPT-6.1 Terra（2026-10-26 发布）：2026-11-02 核对官方模型页 + 价页，取 Standard 短上下文价，
    // cache write 取 30 分钟档（12 小时档为 2 倍）。
    // https://developers.openai.com/api/docs/models/gpt-6.1-terra
    ("gpt-6.1-terra", "GPT-6.1 Terra", "1", "5", "0.05", "1.25"),
    ("gpt-6-sol", "GPT-6 Sol", "2", "10", "0.20", "2.50"),
    ("gpt-6-luna", "GPT-6 Luna", "0.10", "0.50", "0.01", "0.125"),
    // GPT-5.6 系列（Sol / Terra / Luna，2026-06 发布）
    // 5.6 家族起 cache write 收 1.25× 输入价（此前 GPT 模型写缓存免费，勿回填旧系列）
    // 2026-09-06 审计：Sol 改促销价 4/20/0.40/5（OpenAI 价页原文"至少持续到 2026-11-21"）。
    // 2026-12-02 审计：官方模型页已撤促销，恢复挂牌价 5/30/0.50/6.25（repair 把促销价行改回）。
    ("gpt-5.6-sol", "GPT-5.6 Sol", "5", "30", "0.50", "6.25"),
    // 2026-07-30 OpenAI 降价：luna -80%、terra -20%，sol 不变（Fast mode 2× 价不入表）
    ("gpt-5.6-terra", "GPT-5.6 Terra", "2", "12", "0.20", "2.50"),
    (
        "gpt-5.6-luna",
        "GPT-5.6 Luna",
        "0.20",
        "1.20",
        "0.02",
        "0.25",
    ),
    // GPT-5.6 Cyber（Daybreak 计划的网安模型，需 Trusted Access；2026-09-23 核对官方价页）。
    // 别名 gpt-daybreak-red-latest / gpt-daybreak-blue-latest 当前分别指向 gpt-5.6-cyber /
    // gpt-5.6-sol，官方明说别名改指向时价格随之改变，故别名不入表。
    (
        "gpt-5.6-cyber",
        "GPT-5.6 Cyber",
        "12.50",
        "75",
        "1.25",
        "15.625",
    ),
    // 裸名 gpt-5.6 是 sol 的官方别名；effort 后缀对齐 gpt-5.5 系列的记账形态。
    // 查价先精确匹配 id 再剥 effort 后缀，这些行必须与 sol 同步改价，否则旧价会压过基础行。
    ("gpt-5.6", "GPT-5.6 Sol", "5", "30", "0.50", "6.25"),
    ("gpt-5.6-low", "GPT-5.6 Sol", "5", "30", "0.50", "6.25"),
    ("gpt-5.6-medium", "GPT-5.6 Sol", "5", "30", "0.50", "6.25"),
    ("gpt-5.6-high", "GPT-5.6 Sol", "5", "30", "0.50", "6.25"),
    ("gpt-5.6-xhigh", "GPT-5.6 Sol", "5", "30", "0.50", "6.25"),
    ("gpt-5.6-minimal", "GPT-5.6 Sol", "5", "30", "0.50", "6.25"),
    // GPT-5.5 系列
    ("gpt-5.5", "GPT-5.5", "5", "30", "0.50", "0"),
    ("gpt-5.5-low", "GPT-5.5", "5", "30", "0.50", "0"),
    ("gpt-5.5-medium", "GPT-5.5", "5", "30", "0.50", "0"),
    ("gpt-5.5-high", "GPT-5.5", "5", "30", "0.50", "0"),
    ("gpt-5.5-xhigh", "GPT-5.5", "5", "30", "0.50", "0"),
    ("gpt-5.5-minimal", "GPT-5.5", "5", "30", "0.50", "0"),
    // GPT-5.4 系列
    ("gpt-5.4", "GPT-5.4", "2.50", "15", "0.25", "0"),
    ("gpt-5.4-mini", "GPT-5.4 Mini", "0.75", "4.50", "0.075", "0"),
    ("gpt-5.4-nano", "GPT-5.4 Nano", "0.20", "1.25", "0.02", "0"),
    // GPT-5.2 系列
    ("gpt-5.2", "GPT-5.2", "1.75", "14", "0.175", "0"),
    ("gpt-5.2-low", "GPT-5.2", "1.75", "14", "0.175", "0"),
    ("gpt-5.2-medium", "GPT-5.2", "1.75", "14", "0.175", "0"),
    ("gpt-5.2-high", "GPT-5.2", "1.75", "14", "0.175", "0"),
    ("gpt-5.2-xhigh", "GPT-5.2", "1.75", "14", "0.175", "0"),
    ("gpt-5.2-codex", "GPT-5.2 Codex", "1.75", "14", "0.175", "0"),
    (
        "gpt-5.2-codex-low",
        "GPT-5.2 Codex",
        "1.75",
        "14",
        "0.175",
        "0",
    ),
    (
        "gpt-5.2-codex-medium",
        "GPT-5.2 Codex",
        "1.75",
        "14",
        "0.175",
        "0",
    ),
    (
        "gpt-5.2-codex-high",
        "GPT-5.2 Codex",
        "1.75",
        "14",
        "0.175",
        "0",
    ),
    (
        "gpt-5.2-codex-xhigh",
        "GPT-5.2 Codex",
        "1.75",
        "14",
        "0.175",
        "0",
    ),
    // GPT-5.3 Codex 系列
    ("gpt-5.3-codex", "GPT-5.3 Codex", "1.75", "14", "0.175", "0"),
    (
        "gpt-5.3-codex-spark",
        "GPT-5.3 Codex Spark",
        "1.75",
        "14",
        "0.175",
        "0",
    ),
    (
        "gpt-5.3-codex-low",
        "GPT-5.3 Codex",
        "1.75",
        "14",
        "0.175",
        "0",
    ),
    (
        "gpt-5.3-codex-medium",
        "GPT-5.3 Codex",
        "1.75",
        "14",
        "0.175",
        "0",
    ),
    (
        "gpt-5.3-codex-high",
        "GPT-5.3 Codex",
        "1.75",
        "14",
        "0.175",
        "0",
    ),
    (
        "gpt-5.3-codex-xhigh",
        "GPT-5.3 Codex",
        "1.75",
        "14",
        "0.175",
        "0",
    ),
    // GPT-5.1 系列
    ("gpt-5.1", "GPT-5.1", "1.25", "10", "0.125", "0"),
    ("gpt-5.1-low", "GPT-5.1", "1.25", "10", "0.125", "0"),
    ("gpt-5.1-medium", "GPT-5.1", "1.25", "10", "0.125", "0"),
    ("gpt-5.1-high", "GPT-5.1", "1.25", "10", "0.125", "0"),
    ("gpt-5.1-minimal", "GPT-5.1", "1.25", "10", "0.125", "0"),
    ("gpt-5.1-codex", "GPT-5.1 Codex", "1.25", "10", "0.125", "0"),
    (
        "gpt-5.1-codex-mini",
        "GPT-5.1 Codex",
        "1.25",
        "10",
        "0.125",
        "0",
    ),
    (
        "gpt-5.1-codex-max",
        "GPT-5.1 Codex",
        "1.25",
        "10",
        "0.125",
        "0",
    ),
    (
        "gpt-5.1-codex-max-high",
        "GPT-5.1 Codex",
        "1.25",
        "10",
        "0.125",
        "0",
    ),
    (
        "gpt-5.1-codex-max-xhigh",
        "GPT-5.1 Codex",
        "1.25",
        "10",
        "0.125",
        "0",
    ),
    // GPT-5 系列
    ("gpt-5", "GPT-5", "1.25", "10", "0.125", "0"),
    ("gpt-5-low", "GPT-5", "1.25", "10", "0.125", "0"),
    ("gpt-5-medium", "GPT-5", "1.25", "10", "0.125", "0"),
    ("gpt-5-high", "GPT-5", "1.25", "10", "0.125", "0"),
    ("gpt-5-minimal", "GPT-5", "1.25", "10", "0.125", "0"),
    ("gpt-5-codex", "GPT-5 Codex", "1.25", "10", "0.125", "0"),
    ("gpt-5-codex-low", "GPT-5 Codex", "1.25", "10", "0.125", "0"),
    (
        "gpt-5-codex-medium",
        "GPT-5 Codex",
        "1.25",
        "10",
        "0.125",
        "0",
    ),
    (
        "gpt-5-codex-high",
        "GPT-5 Codex",
        "1.25",
        "10",
        "0.125",
        "0",
    ),
    (
        "gpt-5-codex-mini",
        "GPT-5 Codex",
        "1.25",
        "10",
        "0.125",
        "0",
    ),
    (
        "gpt-5-codex-mini-medium",
        "GPT-5 Codex",
        "1.25",
        "10",
        "0.125",
        "0",
    ),
    (
        "gpt-5-codex-mini-high",
        "GPT-5 Codex",
        "1.25",
        "10",
        "0.125",
        "0",
    ),
    // OpenAI Reasoning 系列
    ("o3", "OpenAI o3", "2", "8", "0.50", "0"),
    ("o4-mini", "OpenAI o4-mini", "1.10", "4.40", "0.275", "0"),
    // GPT-4.1 系列
    ("gpt-4.1", "GPT-4.1", "2", "8", "0.50", "0"),
    ("gpt-4.1-mini", "GPT-4.1 Mini", "0.40", "1.60", "0.10", "0"),
    ("gpt-4.1-nano", "GPT-4.1 Nano", "0.10", "0.40", "0.025", "0"),
    // OpenAI 文本模型补全（2026-09-23）：各模型页的标准 token 价。
    // 来源：https://developers.openai.com/api/docs/models/<model_id>
    // 已按 /api/docs/deprecations 排除弃用模型；不含工具调用费及多模态价格。
    // Pro 系列未提供缓存折扣，与 o3-pro 一样将未支持的缓存价格记为 0。
    // 有意不收：chat-latest 是滚动别名（改指向即改价）；gpt-rosalind-research 官方
    // 2026-10-05 才开始计费且仅限 Trusted Access，提前入表会给免费期用量记账。
    ("gpt-5.5-pro", "GPT-5.5 Pro", "30", "180", "0", "0"),
    ("gpt-5.4-pro", "GPT-5.4 Pro", "30", "180", "0", "0"),
    ("gpt-5.2-pro", "GPT-5.2 Pro", "21", "168", "0", "0"),
    ("gpt-4o", "GPT-4o", "2.50", "10", "1.25", "0"),
    ("gpt-4o-mini", "GPT-4o Mini", "0.15", "0.60", "0.075", "0"),
    // Gemini 4 系列
    // 来源：https://ai.google.dev/gemini-api/docs/pricing#gemini-4-neon
    // 标准档（Global）：输入 3.00 / 输出 15.00（含思考）/ 缓存读 0.15（仅隐式缓存，写入记 0），
    // 与 models.dev google/gemini-4-neon 一致。
    (
        "gemini-4-neon",
        "Gemini 4 Neon",
        "3.00",
        "15.00",
        "0.15",
        "0",
    ),
    // 来源：https://ai.google.dev/gemini-api/docs/pricing#gemini-4-argon
    // 原录标准档介绍价 2.00/10.00/0.10（2026-10-15 抓取），2026-11-30 到期。
    // 2026-12-02 审计：官方价页标准档已恢复挂牌价 4.00/20.00/0.20、无延期，seed + repair 双写改回。
    // 缓存仅支持隐式，不支持显式写入，cache_creation 记 0，与其他 Gemini 条目口径一致。
    // 免费层级不可用；批量档与 Flex 档（现为 2.00/10.00/0.10）不入表，仓库现有口径仅录标准档。
    (
        "gemini-4-argon",
        "Gemini 4 Argon",
        "4.00",
        "20.00",
        "0.20",
        "0",
    ),
    // Gemini 4 Carbon：与 Argon 同口径，介绍价 2.00/10.00/0.10 已于 2026-11-30 到期，
    // 2026-12-02 核对官方价页标准档为挂牌价 4.00/20.00/0.20（仅支持隐式缓存）。
    // 来源：https://aistudio.google.com/docs/pricing
    (
        "gemini-4-carbon",
        "Gemini 4 Carbon",
        "4.00",
        "20.00",
        "0.20",
        "0",
    ),
    // Hydrogen executes Orchestrator steps; standard API-equivalent estimate, not plan quota.
    // https://aistudio.google.com/docs/pricing#gemini-4-hydrogen (2026-11-13)
    // Output includes thinking; implicit cache only, so no cache-write charge.
    (
        "gemini-4-hydrogen",
        "Gemini 4 Hydrogen",
        "1.50",
        "7.50",
        "0.075",
        "0",
    ),
    // Gemini Helium (released 2026-12-18; successor to Gemini 4 Hydrogen, generation number dropped)
    // Standard paid tier: 1.50/7.50/0.075/0 (output includes thinking; implicit cache only, 95% off).
    // Source: https://ai.google.dev/gemini-api/docs/pricing#gemini-helium
    // Note: Gemini 4 cache-write surcharge (1.25x input) takes effect 2027-01-12; revisit then.
    (
        "gemini-helium",
        "Gemini Helium",
        "1.50",
        "7.50",
        "0.075",
        "0",
    ),
    // Gemini 3.8 系列（2026-09-02 发布，1M 窗口）
    // 介绍价 0.75/3.75/0.075 至 2026-12-31，2027-01-01 起挂牌价 1.50/7.50/0.15；口径同 3.7 Flash，勿加豁免。
    (
        "gemini-3.8-flash",
        "Gemini 3.8 Flash",
        "0.75",
        "3.75",
        "0.075",
        "0",
    ),
    // Gemini 3.7 系列
    // 录的是介绍价（官方公告 + ai.google.dev 价表 + models.dev 三源一致）。
    // ⚠️ 介绍价 2026-12-31 到期，2027-01-01 起恢复挂牌价 1.50/7.50/0.15（3.6/3.8 Flash 同此规则）。
    // 到期后需走 seed + repair 双写改回；届时 models.dev 会先更新，
    // /jason-update-model 审计的 A 段会自动报出这一行作为提醒——
    // 因此这一行刻意不进 audit-ignore.json，勿加豁免（会屏蔽掉该提醒）。
    (
        "gemini-3.7-flash",
        "Gemini 3.7 Flash",
        "0.75",
        "3.75",
        "0.075",
        "0",
    ),
    // Gemini 3.6 系列
    // 2026-09-06 审计：Google 价页已把 3.6 Flash 也改成介绍价 0.75/3.75/0.075（至 2026-12-31），
    // 2027-01-01 起恢复挂牌价 1.50/7.50/0.15。与 3.7/3.8 Flash 同口径，刻意不进 audit-ignore.json。
    (
        "gemini-3.6-flash",
        "Gemini 3.6 Flash",
        "0.75",
        "3.75",
        "0.075",
        "0",
    ),
    // Gemini 3.5 系列
    (
        "gemini-3.5-flash",
        "Gemini 3.5 Flash",
        "1.50",
        "9.00",
        "0.15",
        "0",
    ),
    (
        "gemini-3.5-flash-lite",
        "Gemini 3.5 Flash Lite",
        "0.30",
        "2.50",
        "0.03",
        "0",
    ),
    // Gemini 3.1 系列
    (
        "gemini-3.1-pro-preview",
        "Gemini 3.1 Pro Preview",
        "2",
        "12",
        "0.20",
        "0",
    ),
    (
        "gemini-3.1-flash-lite",
        "Gemini 3.1 Flash Lite",
        "0.25",
        "1.50",
        "0.025",
        "0",
    ),
    (
        "gemini-3.1-flash-lite-preview",
        "Gemini 3.1 Flash Lite Preview",
        "0.25",
        "1.50",
        "0.025",
        "0",
    ),
    // Gemini 3 系列
    (
        "gemini-3-pro-preview",
        "Gemini 3 Pro Preview",
        "2",
        "12",
        "0.2",
        "0",
    ),
    (
        "gemini-3-flash-preview",
        "Gemini 3 Flash Preview",
        "0.5",
        "3",
        "0.05",
        "0",
    ),
    // Gemini 2.5 系列
    // gemini-2.5-pro 已于 2026-12-01 停用，端点自动转给 gemini-3.8-flash 并按 3.8 Flash 计费
    // （官方弃用页）。故跟随 3.8 Flash 现行介绍价 0.75/3.75/0.075；⚠️ 2027-01-01 3.8 Flash
    // 恢复 1.50/7.50/0.15 时须与 gemini-3.8-flash 一起走 seed + repair 改价。
    (
        "gemini-2.5-pro",
        "Gemini 2.5 Pro",
        "0.75",
        "3.75",
        "0.075",
        "0",
    ),
    (
        "gemini-2.5-flash",
        "Gemini 2.5 Flash",
        "0.3",
        "2.5",
        "0.03",
        "0",
    ),
    (
        "gemini-2.5-flash-lite",
        "Gemini 2.5 Flash Lite",
        "0.10",
        "0.40",
        "0.01",
        "0",
    ),
    // Gemini 2.0 系列
    (
        "gemini-2.0-flash",
        "Gemini 2.0 Flash",
        "0.10",
        "0.40",
        "0.025",
        "0",
    ),
    // StepFun 系列：2026-12-15 核对国际站美元价页（platform.stepfun.ai/docs/en/guides/pricing/details），
    // 不再按人民币折算。step-5（2026-12-01 发布）与 step-5-preview 同价，输入价已含缓存写入。
    ("step-5", "Step 5", "1.00", "2.70", "0.10", "0"),
    (
        "step-5-preview",
        "Step 5 Preview",
        "1.00",
        "2.70",
        "0.10",
        "0",
    ),
    (
        "step-3.7-flash",
        "Step 3.7 Flash",
        "0.20",
        "1.15",
        "0.04",
        "0",
    ),
    (
        "step-3.5-flash",
        "Step 3.5 Flash",
        "0.10",
        "0.30",
        "0.02",
        "0",
    ),
    (
        "step-3.5-flash-2603",
        "Step 3.5 Flash 2603",
        "0.10",
        "0.30",
        "0.02",
        "0",
    ),
    // ====== 国产模型 (USD/1M tokens) ======
    // Doubao (字节跳动)
    // Seed 2.1 系列（2026-06 火山引擎官方 list 价，CNY 按 ~7.14 折算）：
    //   pro   输入 6 元 / 输出 30 元 / 命中 1.2 元
    //   turbo 输入 3 元 / 输出 15 元 / 命中 0.6 元
    // 「缓存存储 0.017 元/M/小时」是按时长计费的存储费，与本表 cache_creation（按 token 写入价）口径不同，置 0。
    (
        "doubao-seed-2-1-pro",
        "Doubao Seed 2.1 Pro",
        "0.84",
        "4.2",
        "0.17",
        "0",
    ),
    (
        "doubao-seed-2-1-turbo",
        "Doubao Seed 2.1 Turbo",
        "0.42",
        "2.1",
        "0.08",
        "0",
    ),
    (
        "doubao-seed-code",
        "Doubao Seed Code",
        "0.17",
        "1.11",
        "0.02",
        "0",
    ),
    (
        "doubao-seed-2-0-pro",
        "Doubao Seed 2.0 Pro",
        "0.47",
        "2.37",
        "0.09",
        "0",
    ),
    (
        "doubao-seed-2-0-code",
        "Doubao Seed 2.0 Code",
        "0.47",
        "2.37",
        "0.09",
        "0",
    ),
    (
        "doubao-seed-2-0-code-preview-latest",
        "Doubao Seed 2.0 Code Preview",
        "0.47",
        "2.37",
        "0.09",
        "0",
    ),
    (
        "doubao-seed-2-0-lite",
        "Doubao Seed 2.0 Lite",
        "0.08",
        "0.50",
        "0.017",
        "0",
    ),
    (
        "doubao-seed-2-0-mini",
        "Doubao Seed 2.0 Mini",
        "0.03",
        "0.31",
        "0.0056",
        "0",
    ),
    // DeepSeek 系列
    (
        "deepseek-v3.2",
        "DeepSeek V3.2",
        "0.28",
        "0.42",
        "0.028",
        "0",
    ),
    (
        "deepseek-v3.1",
        "DeepSeek V3.1",
        "0.55",
        "1.67",
        "0.055",
        "0",
    ),
    ("deepseek-v3", "DeepSeek V3", "0.28", "1.11", "0.028", "0"),
    // ── DeepSeek V4 系列：2026-08-16 16:00 UTC 起改为峰谷双档计价 ──
    // 官方价页（api-docs.deepseek.com/quick_start/pricing，中英一致）直接挂 USD，
    // 不再需要 CNY 折算。高峰时段 = 北京时间 9:00-12:00 与 14:00-18:00
    // （= UTC 01:00-04:00、06:00-10:00），共 7h/天；其余 17h 为空闲档。
    //
    // 🔴 本表每模型仅一行、无时段维度，**统一录高峰档**（Jason 2026-08-18 拍板）：
    //   ① 官方措辞是「空闲价为高峰价的一半」，高峰档才是基准挂牌价；
    //   ② 高峰时段正是中文用户的工作时间，是 AI 编程主力时段。
    //   代价=夜间/凌晨用量高估一倍。勿按「阶梯取低档」惯例改成空闲档。
    //
    // input=缓存未命中价，cache_read=缓存命中价；DeepSeek 不单收 cache write → 0。
    //
    // ── 2026-09-11：V4 Flash 退役，三个 id 全部由 DeepSeek-V4.1-Flash 承接 ──
    // 官方价页原文：legacy names `deepseek-v4-flash` / `deepseek-v4-flash-vision-exp`
    // 仍被接受，但「the corresponding models have been retired」，请求由 V4.1-Flash 服务
    // 并按 Flash 价计费 → 三者同价。V4.1 Flash 高峰档 0.3/1.2/0.006（空闲档 0.15/0.6/0.003
    // 恰为一半；models.dev 录的正是空闲档，故审计 A 段会长期报这几行，属预期）。
    // deepseek-flash 是官方当前唯一推荐名，必须单列：查价前缀兜底是 LIKE '{id}-%'，
    // 只命中更长的行，短 id 匹配不到 deepseek-v4-flash，缺行即静默按 0 计费。
    //
    // 🔴 deepseek-chat / deepseek-reasoner 停在 V4 Flash 高峰档不动（2026-09-11 复核）：
    // 官方文档站已全站搜不到这两个 id、models.dev 第一方条目也已删除 —— 无权威源可证
    // 「跟随 V4.1 Flash 降价」或「已下线」任一方向，按无源不动原则保留旧值。
    (
        "deepseek-chat",
        "DeepSeek Chat",
        "0.44",
        "1.32",
        "0.014",
        "0",
    ),
    (
        "deepseek-reasoner",
        "DeepSeek Reasoner",
        "0.44",
        "1.32",
        "0.014",
        "0",
    ),
    (
        "deepseek-flash",
        "DeepSeek V4.1 Flash",
        "0.3",
        "1.2",
        "0.006",
        "0",
    ),
    // 第三方上游（OpenCode Go、OpenRouter 的 deepseek/ 命名空间、Hermes 预设等）用带版本号的
    // deepseek-v4.1-flash。点号版本既剥不成 deepseek-flash，前缀兜底也只命中更长的行，
    // 不单列会显示「未定价」并按 0 计费
    (
        "deepseek-v4.1-flash",
        "DeepSeek V4.1 Flash",
        "0.3",
        "1.2",
        "0.006",
        "0",
    ),
    (
        "deepseek-v4-flash",
        "DeepSeek V4 Flash",
        "0.3",
        "1.2",
        "0.006",
        "0",
    ),
    // 部分上游（如阿里百炼）回传 4 位 MMDD 日期变体。查价的
    // strip_model_date_suffix 只剥 ISO / 8 位 YYYYMMDD / 6 位 YYMMDD，
    // 剥不到裸 id，前缀兜底也只匹配更长的行 —— 不补别名会静默按 0 计费
    (
        "deepseek-v4-flash-0731",
        "DeepSeek V4 Flash",
        "0.3",
        "1.2",
        "0.006",
        "0",
    ),
    // DeepSeek Harness 会话日志、DigitalOcean 等上游用带 4 位 MMDD 快照号的
    // deepseek-v4.1-flash-1017（同一个 V4.1 Flash），理由同上一条
    (
        "deepseek-v4.1-flash-1017",
        "DeepSeek V4.1 Flash",
        "0.3",
        "1.2",
        "0.006",
        "0",
    ),
    // 2026-12-14 起官方 deepseek-flash 由 V4.1-Flash-1214 承接，价格不变
    (
        "deepseek-v4.1-flash-1214",
        "DeepSeek V4.1 Flash",
        "0.3",
        "1.2",
        "0.006",
        "0",
    ),
    // 旧视觉实验名，官方定价页明示「仍被接受、由 V4.1-Flash 承接并按 Flash 价计费」。
    // 官方安装脚本 ≤1.2.0 写过这个 id，存量供应商仍在用；前缀兜底匹配不到更短的
    // deepseek-v4-flash，不单列会静默按 0 计费
    (
        "deepseek-v4-flash-vision-exp",
        "DeepSeek V4 Flash Vision Exp",
        "0.3",
        "1.2",
        "0.006",
        "0",
    ),
    // V4 Pro 高峰档 1.32/3.96/0.044（CNY 9/27/0.3）。官方 2026-09-12 撤回了「09-14 起
    // 路由到 V4.1 Flash」的公告，定价页注(2)：9 月 14 日之后继续提供 V4 Pro API，
    // 计费方式保持不变（2026-09-15 复核）。
    // 🔴 勿按未生效的厂商公告提前改价：v3.20.3 曾因此发出 0.3/1.2/0.006 错价。
    (
        "deepseek-v4-pro",
        "DeepSeek V4 Pro",
        "1.32",
        "3.96",
        "0.044",
        "0",
    ),
    // Kimi (月之暗面)
    (
        "kimi-k2-thinking",
        "Kimi K2 Thinking",
        "0.55",
        "2.20",
        "0.10",
        "0",
    ),
    ("kimi-k2-0905", "Kimi K2", "0.55", "2.20", "0.10", "0"),
    (
        "kimi-k2-turbo",
        "Kimi K2 Turbo",
        "1.11",
        "8.06",
        "0.14",
        "0",
    ),
    ("kimi-k2.5", "Kimi K2.5", "0.60", "3.00", "0.10", "0"),
    ("kimi-k2.6", "Kimi K2.6", "0.95", "4.00", "0.16", "0"),
    (
        "kimi-k2.7-code",
        "Kimi K2.7 Code",
        "0.95",
        "4.00",
        "0.19",
        "0",
    ),
    // HighSpeed 加速档=本体 2 倍价（Kimi 官方一贯模式，同 K2 Turbo）
    (
        "kimi-k2.7-code-highspeed",
        "Kimi K2.7 Code HighSpeed",
        "1.90",
        "8.00",
        "0.38",
        "0",
    ),
    // 2026-10-19 官方价页：K3 缓存写入按 TTL 计费，默认 5 分钟档 $3（1 小时档 $6，取默认档）
    ("kimi-k3", "Kimi K3", "3.00", "15.00", "0.30", "3.00"),
    // Kimi For Coding 套餐里 K3 的裸名（无 kimi- 前缀），同标准 list 价
    ("k3", "Kimi K3", "3.00", "15.00", "0.30", "3.00"),
    // 2026-10-24 官方价页：K3.1 Pro 缓存写入取默认 5 分钟档（1 小时档为 2 倍）。
    // HighSpeed 只有输入/输出/缓存写翻倍，缓存读仍是 $0.20，别按 K2.7 的 2 倍规律改
    (
        "kimi-k3.1-pro",
        "Kimi K3.1 Pro",
        "2.00",
        "10.00",
        "0.20",
        "2.00",
    ),
    (
        "kimi-k3.1-pro-highspeed",
        "Kimi K3.1 Pro HighSpeed",
        "4.00",
        "20.00",
        "0.20",
        "4.00",
    ),
    // Kimi Code 套餐里的裸名（无 kimi- 前缀），同标准 list 价
    ("k3.1-pro", "Kimi K3.1 Pro", "2.00", "10.00", "0.20", "2.00"),
    (
        "k3.1-pro-highspeed",
        "Kimi K3.1 Pro HighSpeed",
        "4.00",
        "20.00",
        "0.20",
        "4.00",
    ),
    // 腾讯混元 (Tencent Hunyuan)（官方 CNY 1/4/0.25 按 1 USD ≈ 7.14 折算；Hy3 阶梯计价取最低档）
    ("hunyuan-hy3", "Hunyuan Hy3", "0.14", "0.56", "0.035", "0"),
    ("hy3", "Hunyuan Hy3", "0.14", "0.56", "0.035", "0"),
    // Hy4 preview：官方广州地域 CNY 6/18/0.3（1823/130055，2026-09-11 版）按 7.14 折算，无阶梯
    (
        "hy4-preview",
        "Hunyuan Hy4 Preview",
        "0.84",
        "2.52",
        "0.042",
        "0",
    ),
    // MiniMax 系列
    // 2026-09-06 审计：官方按量价页（platform.minimax.io/docs/guides/pricing-paygo）
    // M2 / M2.1 / M2.5 均为 0.3/1.2/0.03/0.375，models.dev 一致；旧值 0.27/0.95 与 0.15 为早期误录。
    (
        "minimax-m2.1",
        "MiniMax M2.1",
        "0.30",
        "1.20",
        "0.03",
        "0.375",
    ),
    (
        "minimax-m2.1-lightning",
        "MiniMax M2.1 Lightning",
        "0.27",
        "2.33",
        "0.03",
        "0",
    ),
    ("minimax-m2", "MiniMax M2", "0.30", "1.20", "0.03", "0.375"),
    (
        "minimax-m2.5",
        "MiniMax M2.5",
        "0.30",
        "1.20",
        "0.03",
        "0.375",
    ),
    (
        "minimax-m2.5-lightning",
        "MiniMax M2.5 Lightning",
        "0.30",
        "2.40",
        "0.03",
        "0",
    ),
    (
        "minimax-m2.7",
        "MiniMax M2.7",
        "0.30",
        "1.20",
        "0.06",
        "0.375",
    ),
    (
        "minimax-m2.7-highspeed",
        "MiniMax M2.7 Highspeed",
        "0.60",
        "2.40",
        "0.06",
        "0.375",
    ),
    ("minimax-m3", "MiniMax M3", "0.30", "1.20", "0.06", "0"),
    (
        "minimax-m3.1-flash",
        "MiniMax M3.1 Flash",
        "0.15",
        "0.60",
        "0.015",
        "0",
    ),
    ("minimax-m4", "MiniMax M4", "0.80", "3.10", "0.05", "0"),
    // 2026-12-15 核对 MiniMax 官方按量价页：极速版为标准版两倍
    (
        "minimax-m4-highspeed",
        "MiniMax M4 Highspeed",
        "1.60",
        "6.20",
        "0.10",
        "0",
    ),
    // GLM (智谱)
    ("glm-4.7", "GLM-4.7", "0.6", "2.2", "0.11", "0"),
    ("glm-4.6", "GLM-4.6", "0.6", "2.2", "0.11", "0"),
    ("glm-5", "GLM-5", "1", "3.2", "0.2", "0"),
    ("glm-5.1", "GLM-5.1", "1.4", "4.4", "0.26", "0"),
    ("glm-5.2", "GLM-5.2", "1.4", "4.4", "0.26", "0"),
    ("glm-5.3", "GLM-5.3", "1.4", "4.4", "0.26", "0"),
    // GLM-5.4（2026-11-23 发布，1M 上下文）：2026-12-02 核对 Z.ai 官方价页，与 5.3 同价
    ("glm-5.4", "GLM-5.4", "1.4", "4.4", "0.26", "0"),
    (
        "glm-5.3-flash",
        "GLM-5.3-Flash",
        "0.15",
        "0.50",
        "0.03",
        "0",
    ),
    (
        "glm-5.3-flashx",
        "GLM-5.3-FlashX",
        "0.37",
        "1.25",
        "0.075",
        "0",
    ),
    ("glm-5-turbo", "GLM-5-Turbo", "1.2", "4", "0.24", "0"),
    ("glm-5v-turbo", "GLM-5V-Turbo", "1.2", "4", "0.24", "0"),
    // LongCat (美团)：2026-12-18 核对官方价页（longcat.chat/platform/docs/pricing/longcat-2.5），
    // 标注为上线限时折扣价、未给原价和截止日；无缓存写入项。官网已不再列 LongCat-2.0，
    // 但预设仍默认用它，暂按同价（models.dev 同为 0.30/1.20/0.006）
    ("longcat-2.5", "LongCat-2.5", "0.30", "1.20", "0.006", "0"),
    ("longcat-2.0", "LongCat-2.0", "0.30", "1.20", "0.006", "0"),
    // MiMo (小米)
    (
        "mimo-v2-flash",
        "MiMo V2 Flash",
        "0.09",
        "0.29",
        "0.009",
        "0",
    ),
    ("mimo-v2-pro", "MiMo V2 Pro", "0.435", "0.87", "0.0036", "0"),
    ("mimo-v2.5", "MiMo V2.5", "0.14", "0.28", "0.0028", "0"),
    (
        "mimo-v2.5-pro",
        "MiMo V2.5 Pro",
        "0.435",
        "0.87",
        "0.0036",
        "0",
    ),
    // Qwen 系列 (阿里巴巴)
    // 2026-11-16：https://www.qwencloud.com/models/qwen4-max（新加坡，USD/百万 token）；
    // 无阶梯，思考/非思考同价；缓存写入取默认 5 分钟档（1 小时档 $3）。
    ("qwen4-max", "Qwen4 Max", "1.50", "4.50", "0.075", "1.875"),
    // 2026-12-11：https://www.qwencloud.com/models/qwen4-35b-a3b（开放权重，2026-12 发布，
    // 新加坡 USD）；无阶梯，思考/非思考同价；缓存写入取 5 分钟档（1 小时档 $0.12）。
    (
        "qwen4-35b-a3b",
        "Qwen4 35B A3B",
        "0.06",
        "0.36",
        "0.003",
        "0.075",
    ),
    ("qwen3.8-max", "Qwen3.8 Max", "2", "6", "0.25", "2.50"),
    // 2026-09-06：阿里国际站价页 0.15/0.47 全区间（0<Token≤1M）平价、无阶梯；
    // 缓存两列官方只注明"非常规比例"未给数字，取 models.dev（与 qwen3.8-max 同口径）
    (
        "qwen3.8-flash",
        "Qwen3.8 Flash",
        "0.15",
        "0.47",
        "0.016",
        "0.20",
    ),
    // 2026-09-15：开放权重两款，取阿里国际站（新加坡）模型页单价，无阶梯；缓存两列为
    // 隐式缓存命中价与显式缓存创建价，与 qwen3.8-max 同口径
    (
        "qwen3.8-2.4t-a95b",
        "Qwen3.8 2.4T A95B",
        "2",
        "6",
        "0.25",
        "2.50",
    ),
    ("qwen3.8-27b", "Qwen3.8 27B", "0.50", "3", "0.10", "0.625"),
    // 2026-12-15 核对阿里国际站（新加坡）价页与 qwencloud.com 模型页：qwen3.7-max / 3.7-plus /
    // 3.6-plus / 3.6-flash / 3.5-plus / 3-coder-flash 取挂牌价，有阶梯的取最低档（3.7-plus 的
    // 八折促销不录）。缓存读优先取隐式命中价，价页未列的取显式命中价；缓存写为 5 分钟显式创建价。
    // 早先几行录的是 OpenRouter 折扣价，比官方低 25%～35%
    (
        "qwen3.7-max",
        "Qwen3.7 Max",
        "2.50",
        "7.50",
        "0.50",
        "3.125",
    ),
    (
        "qwen3.7-plus",
        "Qwen3.7 Plus",
        "0.40",
        "1.60",
        "0.08",
        "0.50",
    ),
    // 2026-10-19：阿里国际站（新加坡）价页。qwen3.7-flash 阶梯计价取最低档（≤32K），
    // 缓存两列按 qwen3.8 同口径（隐式命中 20%、显式创建 125%）；qwen3.6-27b 无阶梯、
    // 价页未列缓存价；qwen3.8-omni-flash 取文本价，价页只列缓存命中价
    (
        "qwen3.7-flash",
        "Qwen3.7 Flash",
        "0.03",
        "0.13",
        "0.006",
        "0.0375",
    ),
    ("qwen3.6-27b", "Qwen3.6 27B", "0.60", "3.60", "0", "0"),
    (
        "qwen3.8-omni-flash",
        "Qwen3.8 Omni Flash",
        "0.15",
        "0.47",
        "0.016",
        "0",
    ),
    ("qwen3.6-plus", "Qwen3.6 Plus", "0.50", "3", "0.05", "0.625"),
    (
        "qwen3.6-flash",
        "Qwen3.6 Flash",
        "0.25",
        "1.50",
        "0.025",
        "0.3125",
    ),
    (
        "qwen3.5-plus",
        "Qwen3.5 Plus",
        "0.40",
        "2.40",
        "0.04",
        "0.50",
    ),
    ("qwen3-max", "Qwen3 Max", "0.78", "3.90", "0", "0"),
    (
        "qwen3-235b-a22b",
        "Qwen3 235B-A22B",
        "0.70",
        "8.40",
        "0",
        "0",
    ),
    (
        "qwen3-coder-plus",
        "Qwen3 Coder Plus",
        "0.65",
        "3.25",
        "0.13",
        "0",
    ),
    (
        "qwen3-coder-480b",
        "Qwen3 Coder 480B",
        "0.65",
        "3.25",
        "0",
        "0",
    ),
    (
        "qwen3-coder-480b-a35b-instruct",
        "Qwen3 Coder 480B-A35B Instruct",
        "0.65",
        "3.25",
        "0",
        "0",
    ),
    (
        "qwen3-coder-flash",
        "Qwen3 Coder Flash",
        "0.30",
        "1.50",
        "0.06",
        "0.375",
    ),
    (
        "qwen3-coder-next",
        "Qwen3 Coder Next",
        "0.12",
        "0.75",
        "0",
        "0",
    ),
    ("qwq-plus", "QwQ Plus", "0.80", "2.40", "0", "0"),
    ("qwq-32b", "QwQ 32B", "0.20", "0.60", "0", "0"),
    ("qwen3-32b", "Qwen3 32B", "0.16", "0.64", "0", "0"),
    // Grok 系列 (xAI)
    // 4.5/4.6/4.7 均为分档计价：prompt ≥200K 时单价翻倍（4/12，cached 亦翻倍）。
    // 本表无档位列，统一取基础档（<200K），与其它分档厂商口径一致
    ("grok-4.7", "Grok 4.7", "2", "6", "0.50", "0"),
    ("grok-4.6", "Grok 4.6", "2", "6", "0.50", "0"),
    ("grok-4.5", "Grok 4.5", "2", "6", "0.30", "0"),
    // Grok CLI 官方 OAuth 态 modelUsage 上报的内部别名。定价由
    // costUsdTicks（1 tick = 1e-10 USD）双轮实测反推：input/output 与
    // grok-4.5 同为 2/6，cache read 同为 0.30
    ("grok-4.5-build", "Grok 4.5 Build", "2", "6", "0.30", "0"),
    // grok-4.6-build 同理：查价层不剥 -build，且 grok- 不走前缀匹配，
    // 必须单独 seed，否则会话导入只能用 CLI 自报 total、分项成本为 0
    ("grok-4.6-build", "Grok 4.6 Build", "2", "6", "0.50", "0"),
    ("grok-4.7-build", "Grok 4.7 Build", "2", "6", "0.50", "0"),
    // docs.x.ai：Grok 4.7 Fast（仅 Cursor / Grok Build）<200k 档 $4 / $12，cached $1
    (
        "grok-4.7-build-fast",
        "Grok 4.7 Build Fast",
        "4",
        "12",
        "1",
        "0",
    ),
    ("grok-4.3", "Grok 4.3", "1.25", "2.50", "0.20", "0"),
    (
        "grok-4.20-0309-reasoning",
        "Grok 4.20 Reasoning",
        "1.25",
        "2.50",
        "0.20",
        "0",
    ),
    (
        "grok-4.20-0309-non-reasoning",
        "Grok 4.20",
        "1.25",
        "2.50",
        "0.20",
        "0",
    ),
    (
        "grok-4-1-fast-reasoning",
        "Grok 4.1 Fast Reasoning",
        "0.20",
        "0.50",
        "0.05",
        "0",
    ),
    (
        "grok-4-1-fast-non-reasoning",
        "Grok 4.1 Fast",
        "0.20",
        "0.50",
        "0.05",
        "0",
    ),
    ("grok-4", "Grok 4", "3", "15", "0.75", "0"),
    (
        "grok-code-fast-1",
        "Grok Build 0.1 (Code Fast Alias)",
        "1",
        "2",
        "0.20",
        "0",
    ),
    ("grok-build-0.1", "Grok Build 0.1", "1", "2", "0.20", "0"),
    ("grok-3", "Grok 3", "3", "15", "0.75", "0"),
    ("grok-3-mini", "Grok 3 Mini", "0.25", "0.50", "0.075", "0"),
    // Mistral 系列
    (
        "mistral-medium-3.5",
        "Mistral Medium 3.5",
        "1.50",
        "7.50",
        "0",
        "0",
    ),
    // 2026-12-18 核对官方价页（docs.mistral.ai/inference/pricing）：Small 4 为 0.15/0.60；
    // 缓存命中价页未单列，按其 prompt caching 文档的默认规则（输入价 10%）取 0.015。
    // 预设和 API 实际发的是 mistral-small-2603（4 位尾巴不会被剥成日期），须单独一行
    (
        "mistral-small-4",
        "Mistral Small 4",
        "0.15",
        "0.60",
        "0.015",
        "0",
    ),
    (
        "mistral-small-2603",
        "Mistral Small 4",
        "0.15",
        "0.60",
        "0.015",
        "0",
    ),
    (
        "devstral-small-2-2512",
        "Devstral Small 2",
        "0.10",
        "0.30",
        "0.01",
        "0",
    ),
    (
        "magistral-small",
        "Magistral Small",
        "0.50",
        "1.50",
        "0",
        "0",
    ),
    ("codestral-2508", "Codestral", "0.30", "0.90", "0.03", "0"),
    (
        "devstral-small-1.1",
        "Devstral Small 1.1",
        "0.07",
        "0.28",
        "0.01",
        "0",
    ),
    ("devstral-2-2512", "Devstral 2", "0.40", "2", "0.04", "0"),
    (
        "devstral-medium",
        "Devstral Medium",
        "0.40",
        "2",
        "0.04",
        "0",
    ),
    // 2026-12-15 核对官方模型页（docs.mistral.ai/models/mistral-large-4-0）
    (
        "mistral-large-4",
        "Mistral Large 4",
        "0.70",
        "2.10",
        "0.07",
        "0",
    ),
    (
        "mistral-large-3-2512",
        "Mistral Large 3",
        "0.50",
        "1.50",
        "0.05",
        "0",
    ),
    (
        "mistral-medium-3.1",
        "Mistral Medium 3.1",
        "0.40",
        "2",
        "0.04",
        "0",
    ),
    (
        "mistral-small-3.2-24b",
        "Mistral Small 3.2",
        "0.075",
        "0.20",
        "0.01",
        "0",
    ),
    ("magistral-medium", "Magistral Medium", "2", "5", "0", "0"),
    // Cohere 系列
    ("command-a", "Cohere Command A", "2.50", "10", "0", "0"),
    (
        "command-r-plus",
        "Cohere Command R+",
        "2.50",
        "10",
        "0",
        "0",
    ),
    ("command-r", "Cohere Command R", "0.15", "0.60", "0", "0"),
    // OpenAI 补充
    ("o3-pro", "OpenAI o3-pro", "20", "80", "0", "0"),
    ("o3-mini", "OpenAI o3-mini", "1.10", "4.40", "0.55", "0"),
    ("o1", "OpenAI o1", "15", "60", "7.50", "0"),
    ("o1-mini", "OpenAI o1-mini", "0.55", "2.20", "0.55", "0"),
    ("codex-mini", "Codex Mini", "0.75", "3", "0.025", "0"),
    ("gpt-5-mini", "GPT-5 Mini", "0.25", "2", "0.025", "0"),
    ("gpt-5-nano", "GPT-5 Nano", "0.05", "0.40", "0.005", "0"),
    // MiMo 2.6：2026-09-23 核对官方标准价格，单位 USD / 百万 tokens。
    (
        "mimo-v2.6-pro",
        "MiMo V2.6 Pro",
        "0.435",
        "0.87",
        "0.0036",
        "0",
    ),
    (
        "mimo-v2.6-flash",
        "MiMo V2.6 Flash",
        "0.14",
        "0.28",
        "0.0028",
        "0",
    ),
    (
        "mimo-v2.6-pro-ultraspeed",
        "MiMo V2.6 Pro UltraSpeed",
        "4.35",
        "8.7",
        "0.036",
        "0",
    ),
];

pub(super) type PricingFixRow = (
    &'static str,
    &'static str,
    &'static str,
    &'static str,
    &'static str,
    &'static str,
    &'static str,
    &'static str,
    &'static str,
    &'static str,
);

pub(super) const PRICING_FIXES: &[PricingFixRow] = &[
    // 2026-12-18 官方价页核价：Mistral Small 4 早先按 0.10/0.30 录入
    (
        "mistral-small-4",
        "Mistral Small 4",
        "0.15",
        "0.60",
        "0.015",
        "0",
        "0.10",
        "0.30",
        "0.01",
        "0",
    ),
    // 2026-10-19 models.dev 审计核价：Kimi K3 官方价页列有缓存写入（默认 5 分钟档 $3），
    // 早先按 0 录入；Step 5 Preview 缓存读取 2026-10-14 起由 0.35 元上调至 0.70 元
    (
        "kimi-k3", "Kimi K3", "3.00", "15.00", "0.30", "3.00", "3.00", "15.00", "0.30", "0",
    ),
    (
        "k3", "Kimi K3", "3.00", "15.00", "0.30", "3.00", "3.00", "15.00", "0.30", "0",
    ),
    (
        "step-5-preview",
        "Step 5 Preview",
        "0.98",
        "2.80",
        "0.10",
        "0",
        "0.98",
        "2.80",
        "0.05",
        "0",
    ),
    // 2026-09-02 官方定价页确认 Sonnet 5 $2/$10 介绍价转为正式价、原定 09-01 涨至
    // $3/$15 取消：早先按 list 价 seed 的行改回正式价（用户手改过的行不匹配旧值，不动）
    (
        "claude-sonnet-5",
        "Claude Sonnet 5",
        "2",
        "10",
        "0.20",
        "2.50",
        "3",
        "15",
        "0.30",
        "3.75",
    ),
    // 2026-08-13 models.dev 审计核价：grok-4.5 的 cached input 官方挂牌为 0.30
    // （docs.x.ai 现行价表），与 grok-4.5-build 的实测计费一致；早先按 0.50
    // 录入的行在此校正。注意 0.50 是 grok-4.6 的 cached 价，勿两者互串
    (
        "grok-4.5", "Grok 4.5", "2", "6", "0.30", "0", "2", "6", "0.50", "0",
    ),
    // 2026-07-30 OpenAI GPT-5.6 降价：luna -80%、terra -20%（sol 不变）。
    // 每档两条守卫：主守卫匹配 ≥v3.19（已跑过 07-12 cache_write 修正），
    // 0 态守卫匹配 <v3.19 直升用户（cache_write 仍为旧 seed 的 0）
    (
        "gpt-5.6-luna",
        "GPT-5.6 Luna",
        "0.20",
        "1.20",
        "0.02",
        "0.25",
        "1",
        "6",
        "0.10",
        "1.25",
    ),
    (
        "gpt-5.6-luna",
        "GPT-5.6 Luna",
        "0.20",
        "1.20",
        "0.02",
        "0.25",
        "1",
        "6",
        "0.10",
        "0",
    ),
    (
        "gpt-5.6-terra",
        "GPT-5.6 Terra",
        "2",
        "12",
        "0.20",
        "2.50",
        "2.50",
        "15",
        "0.25",
        "3.125",
    ),
    (
        "gpt-5.6-terra",
        "GPT-5.6 Terra",
        "2",
        "12",
        "0.20",
        "2.50",
        "2.50",
        "15",
        "0.25",
        "0",
    ),
    // 2026-07-31 models.dev 审计核价：DeepSeek V4 发布后 chat/reasoner 降为 V4 Flash
    // 别名价；MiniMax M3 官方 standard 档 0.3/1.2（旧值疑似录了加速档）
    (
        "deepseek-chat",
        "DeepSeek Chat",
        "0.14",
        "0.28",
        "0.0028",
        "0",
        "0.27",
        "1.10",
        "0.07",
        "0",
    ),
    (
        "deepseek-reasoner",
        "DeepSeek Reasoner",
        "0.14",
        "0.28",
        "0.0028",
        "0",
        "0.55",
        "2.19",
        "0.14",
        "0",
    ),
    (
        "minimax-m3",
        "MiniMax M3",
        "0.30",
        "1.20",
        "0.06",
        "0",
        "0.60",
        "2.40",
        "0.12",
        "0",
    ),
    // 2026-07-12 GPT-5.6 家族 cache write=1.25× 输入价（OpenAI 5.6 起的新规），
    // 修正早期 seed 的 0 值；只匹配未被用户改过的行
    (
        "gpt-5.6-sol",
        "GPT-5.6 Sol",
        "5",
        "30",
        "0.50",
        "6.25",
        "5",
        "30",
        "0.50",
        "0",
    ),
    (
        "gpt-5.6-terra",
        "GPT-5.6 Terra",
        "2.50",
        "15",
        "0.25",
        "3.125",
        "2.50",
        "15",
        "0.25",
        "0",
    ),
    (
        "gpt-5.6-luna",
        "GPT-5.6 Luna",
        "1",
        "6",
        "0.10",
        "1.25",
        "1",
        "6",
        "0.10",
        "0",
    ),
    // 2026-06-10 全量核价（厂商官方 list 价；CNY 按 ~7.14 折算）
    // GLM 4.6/4.7：旧值是中转/OpenRouter 折扣价，统一到 Z.ai 官方（与 glm-5/5.1 一致）
    (
        "glm-4.7", "GLM-4.7", "0.6", "2.2", "0.11", "0", "0.39", "1.75", "0.04", "0",
    ),
    (
        "glm-4.6", "GLM-4.6", "0.6", "2.2", "0.11", "0", "0.28", "1.11", "0.03", "0",
    ),
    // Grok 4.20：xAI 已降价 2/6 → 1.25/2.50
    (
        "grok-4.20-0309-reasoning",
        "Grok 4.20 Reasoning",
        "1.25",
        "2.50",
        "0.20",
        "0",
        "2",
        "6",
        "0.20",
        "0",
    ),
    (
        "grok-4.20-0309-non-reasoning",
        "Grok 4.20",
        "1.25",
        "2.50",
        "0.20",
        "0",
        "2",
        "6",
        "0.20",
        "0",
    ),
    // Kimi K2.5 官方 output 3.00
    (
        "kimi-k2.5",
        "Kimi K2.5",
        "0.60",
        "3.00",
        "0.10",
        "0",
        "0.60",
        "2.50",
        "0.10",
        "0",
    ),
    // MiniMax M2.5 input 0.15
    (
        "minimax-m2.5",
        "MiniMax M2.5",
        "0.15",
        "0.95",
        "0.03",
        "0",
        "0.12",
        "0.95",
        "0.03",
        "0",
    ),
    // Mistral Devstral 2 output 0.90 → 2（与同表 devstral-medium 一致）
    (
        "devstral-2-2512",
        "Devstral 2",
        "0.40",
        "2",
        "0.04",
        "0",
        "0.40",
        "0.90",
        "0.04",
        "0",
    ),
    // Doubao Seed 2.0：lite 旧价贵 3-4 倍 + 全系补 cache 命中价
    (
        "doubao-seed-2-0-lite",
        "Doubao Seed 2.0 Lite",
        "0.08",
        "0.50",
        "0.017",
        "0",
        "0.25",
        "2",
        "0",
        "0",
    ),
    (
        "doubao-seed-2-0-pro",
        "Doubao Seed 2.0 Pro",
        "0.47",
        "2.37",
        "0.09",
        "0",
        "0.47",
        "2.37",
        "0",
        "0",
    ),
    (
        "doubao-seed-2-0-code",
        "Doubao Seed 2.0 Code",
        "0.47",
        "2.37",
        "0.09",
        "0",
        "0.47",
        "2.37",
        "0",
        "0",
    ),
    (
        "doubao-seed-2-0-code-preview-latest",
        "Doubao Seed 2.0 Code Preview",
        "0.47",
        "2.37",
        "0.09",
        "0",
        "0.47",
        "2.37",
        "0",
        "0",
    ),
    (
        "doubao-seed-2-0-mini",
        "Doubao Seed 2.0 Mini",
        "0.03",
        "0.31",
        "0.0056",
        "0",
        "0.03",
        "0.31",
        "0",
        "0",
    ),
    // MiMo：5/27 永久降价，旧值是旧价
    (
        "mimo-v2-pro",
        "MiMo V2 Pro",
        "0.435",
        "0.87",
        "0.0036",
        "0",
        "1",
        "3",
        "0",
        "0",
    ),
    (
        "mimo-v2.5",
        "MiMo V2.5",
        "0.14",
        "0.29",
        "0.0028",
        "0",
        "0.09",
        "0.29",
        "0.009",
        "0",
    ),
    (
        "mimo-v2.5-pro",
        "MiMo V2.5 Pro",
        "0.435",
        "0.87",
        "0.0036",
        "0",
        "1",
        "3",
        "0",
        "0",
    ),
    // Qwen：官方"隐式缓存 = 输入 20%"补 cache 命中价
    (
        "qwen3.6-plus",
        "Qwen3.6 Plus",
        "0.325",
        "1.95",
        "0.065",
        "0",
        "0.325",
        "1.95",
        "0",
        "0",
    ),
    (
        "qwen3.5-plus",
        "Qwen3.5 Plus",
        "0.26",
        "1.56",
        "0.052",
        "0",
        "0.26",
        "1.56",
        "0",
        "0",
    ),
    (
        "qwen3-coder-plus",
        "Qwen3 Coder Plus",
        "0.65",
        "3.25",
        "0.13",
        "0",
        "0.65",
        "3.25",
        "0",
        "0",
    ),
    (
        "qwen3-coder-flash",
        "Qwen3 Coder Flash",
        "0.195",
        "0.975",
        "0.039",
        "0",
        "0.195",
        "0.975",
        "0",
        "0",
    ),
    (
        "deepseek-v4-flash",
        "DeepSeek V4 Flash",
        "0.14",
        "0.28",
        "0.0028",
        "0",
        "0.14",
        "0.28",
        "0.028",
        "0",
    ),
    (
        "deepseek-v4-pro",
        "DeepSeek V4 Pro",
        "0.435",
        "0.87",
        "0.003625",
        "0",
        "1.68",
        "3.36",
        "0.14",
        "0",
    ),
    (
        "glm-5", "GLM-5", "1", "3.2", "0.2", "0", "0.72", "2.30", "0", "0",
    ),
    (
        "glm-5.1", "GLM-5.1", "1.4", "4.4", "0.26", "0", "0.95", "3.15", "0", "0",
    ),
    (
        "grok-code-fast-1",
        "Grok Build 0.1 (Code Fast Alias)",
        "1",
        "2",
        "0.20",
        "0",
        "0.20",
        "1.50",
        "0.02",
        "0",
    ),
    // 2026-08-16 16:00 UTC DeepSeek V4 全系改峰谷双档计价（本表统一录高峰档，
    // 理由见 seed_model_pricing 里 DeepSeek V4 段的注释）。涨幅很大：
    // flash 0.14/0.28/0.0028 → 0.44/1.32/0.014；pro 0.435/0.87/0.003625 → 1.32/3.96/0.044。
    //
    // 🔴 这五条必须留在数组末尾：上面 2026-07-31 的 chat/reasoner 条目与
    // 2026-07 的 v4-flash(cache_read 0.028→0.0028) / v4-pro(1.68/3.36→0.435/0.87)
    // 条目会先把各种历史形态收敛到同一个旧值，这里才能单守卫命中。
    // 若把本组挪到它们之前，老库会停在中间价位不再前进。
    (
        "deepseek-chat",
        "DeepSeek Chat",
        "0.44",
        "1.32",
        "0.014",
        "0",
        "0.14",
        "0.28",
        "0.0028",
        "0",
    ),
    (
        "deepseek-reasoner",
        "DeepSeek Reasoner",
        "0.44",
        "1.32",
        "0.014",
        "0",
        "0.14",
        "0.28",
        "0.0028",
        "0",
    ),
    (
        "deepseek-v4-flash",
        "DeepSeek V4 Flash",
        "0.44",
        "1.32",
        "0.014",
        "0",
        "0.14",
        "0.28",
        "0.0028",
        "0",
    ),
    (
        "deepseek-v4-flash-0731",
        "DeepSeek V4 Flash",
        "0.44",
        "1.32",
        "0.014",
        "0",
        "0.14",
        "0.28",
        "0.0028",
        "0",
    ),
    (
        "deepseek-v4-pro",
        "DeepSeek V4 Pro",
        "1.32",
        "3.96",
        "0.044",
        "0",
        "0.435",
        "0.87",
        "0.003625",
        "0",
    ),
    // 2026-09-06 审计。以下条目须排在上方所有旧条目之后（链式守卫，顺序由
    // tests.rs::model_pricing_seed_repairs_known_outdated_builtin_prices 锁住）：
    // - gpt-5.6-sol：<v3.19 老库先经 07-12 条目把 cache_write 0 补成 6.25，再由本条降到促销价
    // - minimax-m2.5：先经 0.12→0.15 条目，再由本条到 0.30
    // Google 3.6 Flash 改介绍价 0.75/3.75/0.075（至 2026-12-31，挂牌 1.50/7.50/0.15）
    (
        "gemini-3.6-flash",
        "Gemini 3.6 Flash",
        "0.75",
        "3.75",
        "0.075",
        "0",
        "1.50",
        "7.50",
        "0.15",
        "0",
    ),
    // 2026-12-02 审计：OpenAI 官方模型页已撤 GPT-5.6 Sol 促销价 4/20/0.40/5，恢复挂牌价
    // 5/30/0.50/6.25。原「挂牌→促销」的修复条目已删除，否则每次启动两条互相改来改去；
    // 裸名与 effort 后缀行同步
    (
        "gpt-5.6-sol",
        "GPT-5.6 Sol",
        "5",
        "30",
        "0.50",
        "6.25",
        "4",
        "20",
        "0.40",
        "5",
    ),
    (
        "gpt-5.6",
        "GPT-5.6 Sol",
        "5",
        "30",
        "0.50",
        "6.25",
        "4",
        "20",
        "0.40",
        "5",
    ),
    (
        "gpt-5.6-low",
        "GPT-5.6 Sol",
        "5",
        "30",
        "0.50",
        "6.25",
        "4",
        "20",
        "0.40",
        "5",
    ),
    (
        "gpt-5.6-medium",
        "GPT-5.6 Sol",
        "5",
        "30",
        "0.50",
        "6.25",
        "4",
        "20",
        "0.40",
        "5",
    ),
    (
        "gpt-5.6-high",
        "GPT-5.6 Sol",
        "5",
        "30",
        "0.50",
        "6.25",
        "4",
        "20",
        "0.40",
        "5",
    ),
    (
        "gpt-5.6-xhigh",
        "GPT-5.6 Sol",
        "5",
        "30",
        "0.50",
        "6.25",
        "4",
        "20",
        "0.40",
        "5",
    ),
    (
        "gpt-5.6-minimal",
        "GPT-5.6 Sol",
        "5",
        "30",
        "0.50",
        "6.25",
        "4",
        "20",
        "0.40",
        "5",
    ),
    // 2026-12-02 审计：Gemini 4 Argon / Carbon 介绍价 2.00/10.00/0.10 已于 2026-11-30 到期，
    // 官方价页标准档恢复挂牌价 4.00/20.00/0.20
    (
        "gemini-4-argon",
        "Gemini 4 Argon",
        "4.00",
        "20.00",
        "0.20",
        "0",
        "2.00",
        "10.00",
        "0.10",
        "0",
    ),
    (
        "gemini-4-carbon",
        "Gemini 4 Carbon",
        "4.00",
        "20.00",
        "0.20",
        "0",
        "2.00",
        "10.00",
        "0.10",
        "0",
    ),
    // 2026-12-02 审计：gemini-2.5-pro 于 2026-12-01 停用，请求转给 gemini-3.8-flash 并按其计费，
    // 跟随 3.8 Flash 现行价；2027-01-01 须随 3.8 Flash 一起再改
    (
        "gemini-2.5-pro",
        "Gemini 2.5 Pro",
        "0.75",
        "3.75",
        "0.075",
        "0",
        "1.25",
        "10",
        "0.125",
        "0",
    ),
    // MiniMax 官方按量价：M2 / M2.1 / M2.5 = 0.3/1.2/0.03/0.375
    (
        "minimax-m2",
        "MiniMax M2",
        "0.30",
        "1.20",
        "0.03",
        "0.375",
        "0.27",
        "0.95",
        "0.03",
        "0",
    ),
    (
        "minimax-m2.1",
        "MiniMax M2.1",
        "0.30",
        "1.20",
        "0.03",
        "0.375",
        "0.27",
        "0.95",
        "0.03",
        "0",
    ),
    (
        "minimax-m2.5",
        "MiniMax M2.5",
        "0.30",
        "1.20",
        "0.03",
        "0.375",
        "0.15",
        "0.95",
        "0.03",
        "0",
    ),
    // 2026-09-11 审计：DeepSeek V4 Flash 退役，打到 deepseek-v4-flash / -0731 的
    // 请求已由 V4.1-Flash 承接并按 Flash 价计费（官方定价页 quick_start/pricing），
    // 高峰档 0.44/1.32/0.014 → 0.3/1.2/0.006。
    //
    // 🔴 必须排在上方 2026-08-16 峰谷调价五条之后：老库要先被那一组推到
    // 0.44/1.32/0.014，本组的守卫才能命中；挪到其前老库会停在 0.44 不再前进。
    // deepseek-chat / deepseek-reasoner 刻意不在本组 —— 官方已全面下架、无权威源
    // 可证其跟随降价，见 seed_model_pricing 的 DeepSeek V4 段注释。
    (
        "deepseek-v4-flash",
        "DeepSeek V4 Flash",
        "0.3",
        "1.2",
        "0.006",
        "0",
        "0.44",
        "1.32",
        "0.014",
        "0",
    ),
    (
        "deepseek-v4-flash-0731",
        "DeepSeek V4 Flash",
        "0.3",
        "1.2",
        "0.006",
        "0",
        "0.44",
        "1.32",
        "0.014",
        "0",
    ),
    // 2026-09-15：撤销 09-11 提前执行的 V4 Pro → Flash 档回调（官方 09-12 撤回迁移公告，
    // V4 Pro 继续按原价计费）。v3.20.3 已把老库推到 0.3/1.2/0.006，本条修回高峰档。
    // 🔴 原 1.32→0.3 条目必须删除而非保留：两条并存会让每次启动都来回改写。
    (
        "deepseek-v4-pro",
        "DeepSeek V4 Pro",
        "1.32",
        "3.96",
        "0.044",
        "0",
        "0.3",
        "1.2",
        "0.006",
        "0",
    ),
    // 2026-09-23 核对标准价格，仅修正仍匹配旧内置值的记录。
    (
        "mimo-v2.5",
        "MiMo V2.5",
        "0.14",
        "0.28",
        "0.0028",
        "0",
        "0.14",
        "0.29",
        "0.0028",
        "0",
    ),
    (
        "o3-mini",
        "OpenAI o3-mini",
        "1.10",
        "4.40",
        "0.55",
        "0",
        "0.55",
        "2.20",
        "0.55",
        "0",
    ),
    // 2026-12-15 审计：Qwen 几行原录 OpenRouter 折扣价或漏了缓存价，改回阿里国际站挂牌价；
    // StepFun 改用国际站美元价。必须排在上方补缓存价的 Qwen 条目和 Step 5 Preview
    // 缓存上调条目之后，老库才能逐级走到位
    (
        "qwen3.6-plus",
        "Qwen3.6 Plus",
        "0.50",
        "3",
        "0.05",
        "0.625",
        "0.325",
        "1.95",
        "0.065",
        "0",
    ),
    (
        "qwen3.5-plus",
        "Qwen3.5 Plus",
        "0.40",
        "2.40",
        "0.04",
        "0.50",
        "0.26",
        "1.56",
        "0.052",
        "0",
    ),
    (
        "qwen3.6-flash",
        "Qwen3.6 Flash",
        "0.25",
        "1.50",
        "0.025",
        "0.3125",
        "0.1875",
        "1.125",
        "0.0375",
        "0",
    ),
    (
        "qwen3-coder-flash",
        "Qwen3 Coder Flash",
        "0.30",
        "1.50",
        "0.06",
        "0.375",
        "0.195",
        "0.975",
        "0.039",
        "0",
    ),
    (
        "qwen3.7-max",
        "Qwen3.7 Max",
        "2.50",
        "7.50",
        "0.50",
        "3.125",
        "2.50",
        "7.50",
        "0.25",
        "0",
    ),
    (
        "qwen3.7-plus",
        "Qwen3.7 Plus",
        "0.40",
        "1.60",
        "0.08",
        "0.50",
        "0.40",
        "1.60",
        "0.08",
        "0",
    ),
    (
        "step-5-preview",
        "Step 5 Preview",
        "1.00",
        "2.70",
        "0.10",
        "0",
        "0.98",
        "2.80",
        "0.10",
        "0",
    ),
    (
        "step-3.7-flash",
        "Step 3.7 Flash",
        "0.20",
        "1.15",
        "0.04",
        "0",
        "0.19",
        "1.13",
        "0.04",
        "0",
    ),
];
