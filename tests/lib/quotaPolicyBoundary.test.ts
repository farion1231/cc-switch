import fs from "node:fs";
import path from "node:path";
import ts from "typescript";
import { describe, expect, it } from "vitest";

// 额度什么时候自己去查、多久之内不重查，只有两处决定：前端的 `quotaPolicy.ts`（「只手动
// 查询额度」时 hook 不自己发请求）和后端的统一刷新入口（策略、复用窗口、强制刷新）。别的
// 文件再去读这个设置、或者自己攒一个复用窗口 / 强制刷新的旁路，两边就又会走岔。

const SRC = path.resolve(__dirname, "../../src");
const POLICY = "lib/query/quotaPolicy.ts";

function sourceFiles(dir: string, out: string[] = []): string[] {
  for (const entry of fs.readdirSync(dir, { withFileTypes: true })) {
    const full = path.join(dir, entry.name);
    if (entry.isDirectory()) sourceFiles(full, out);
    else if (/\.(ts|tsx)$/.test(entry.name)) out.push(full);
  }
  return out;
}

const files = sourceFiles(SRC).map((file) => ({
  name: path.relative(SRC, file).split(path.sep).join("/"),
  text: fs.readFileSync(file, "utf8"),
}));

function filesMatching(
  pattern: RegExp,
  allowed: string[],
  within: (name: string) => boolean = () => true,
): string[] {
  return files
    .filter(
      ({ name, text }) =>
        within(name) && !allowed.includes(name) && pattern.test(text),
    )
    .map(({ name }) => name);
}

/** 发额度请求、画额度的地方：`skipCache` 这种通用的名字只在这些目录里才是额度的旁路。 */
const QUOTA_DIRS = [
  "lib/query/",
  "lib/api/",
  "components/quota/",
  "components/providers/",
  "components/settings/auth/",
  "hooks/",
];
const inQuotaDirs = (name: string) =>
  QUOTA_DIRS.some((dir) => name.startsWith(dir));

const sourceFile = (name: string, text: string) =>
  ts.createSourceFile(
    name,
    text,
    ts.ScriptTarget.Latest,
    true,
    name.endsWith("x") ? ts.ScriptKind.TSX : ts.ScriptKind.TS,
  );

function walk(node: ts.Node, visit: (node: ts.Node) => void) {
  visit(node);
  node.forEachChild((child) => walk(child, visit));
}

/** 调用的是谁：`fn(...)` 记成 `fn`，`api.method(...)` 记成 `api.method`。 */
function calleeName(call: ts.CallExpression): string | undefined {
  const callee = call.expression;
  if (ts.isIdentifier(callee)) return callee.text;
  if (
    ts.isPropertyAccessExpression(callee) &&
    ts.isIdentifier(callee.expression)
  ) {
    return `${callee.expression.text}.${callee.name.text}`;
  }
  return undefined;
}

/**
 * 谁给这条额度命令把「只手动查询额度」的关：
 * - `both`：官方账号额度。前端经 `useQuotaQuery`（开关开着就不自己发），后端的统一刷新入口
 *   再按 `trigger` 把一道；
 * - `backend`：供应商卡片按用量配置查的脚本额度。第三方余额 / 脚本不受这个开关约束，卡上存
 *   的是不是官方模板只有后端知道，所以前端照常发、带上 `trigger`，拦不拦由后端决定。
 *
 * 没有只靠前端把关的额度命令：每条都经后端的刷新入口、带着 `trigger`。
 */
type QuotaGate = "both" | "backend";

/** 取额度的 Tauri 命令。和后端 `quota::tests` 里的名单对应；新加额度命令要在这里登记。 */
const QUOTA_FETCH_COMMANDS: Record<string, QuotaGate> = {
  // 按来源键读展示模型（授权中心的账号、客户端登录）：都是官方账号接口
  get_source_quota_view: "both",
  // 任意一张卡的展示模型：卡上是不是官方接口只有后端知道，拦不拦由后端决定
  get_quota_view: "backend",
};

/** 名字里带 quota / usage / balance，但不是「取某张卡、某个账号的额度」的命令，各有原因。 */
const NOT_QUOTA_FETCH: Record<string, string> = {
  agy_account_last_quota: "只读后端存下的上一次结果画成什么，不取数",
  quota_store_snapshot: "诊断信息",
  get_balance:
    "用量配置弹窗的「测试」：拿表单里的地址和 Key 试查，用户点了才发",
  get_coding_plan_quota: "同上，试查 Coding Plan",
  testUsageScript: "用量配置弹窗的「测试」：试跑还没保存的脚本",
  update_pi_provider_usage_script: "保存用量配置",
  get_usage_summary: "用量统计（本地会话日志）",
  get_usage_summary_by_app: "用量统计",
  get_usage_trends: "用量统计",
  get_usage_first_date: "用量统计",
  get_session_usage_summary: "用量统计",
  get_session_usage_last_sync: "用量统计",
  sync_session_usage: "用量统计",
  rebuild_codex_usage: "用量统计",
  get_codex_sessions_disk_usage: "磁盘占用",
};

const QUOTA_LIKE = /quota|usage|balance/i;

interface InvokeSite {
  file: string;
  command: string;
  /** 包着这次 invoke 的封装：`api.method` 或函数名；不在封装里时为 undefined */
  wrapper: string | undefined;
  /** 封装的形参里有没有 `trigger` */
  takesTrigger: boolean;
  /** invoke 的参数对象里有没有 `trigger` */
  passesTrigger: boolean;
}

const hasTriggerParameter = (fn: ts.SignatureDeclaration) =>
  fn.parameters.some(
    (parameter) =>
      ts.isIdentifier(parameter.name) && parameter.name.text === "trigger",
  );

/** 包着 `node` 的封装：对象上的方法记成 `api.method`，函数声明记成函数名。 */
function enclosingWrapper(
  node: ts.Node,
): { name: string; fn: ts.SignatureDeclaration } | undefined {
  for (let parent = node.parent; parent; parent = parent.parent) {
    if (ts.isFunctionDeclaration(parent) && parent.name) {
      return { name: parent.name.text, fn: parent };
    }
    if (!ts.isPropertyAssignment(parent) && !ts.isMethodDeclaration(parent)) {
      continue;
    }
    const fn = ts.isPropertyAssignment(parent) ? parent.initializer : parent;
    const holder = parent.parent.parent;
    if (
      ts.isFunctionLike(fn) &&
      ts.isIdentifier(parent.name) &&
      ts.isVariableDeclaration(holder) &&
      ts.isIdentifier(holder.name)
    ) {
      return { name: `${holder.name.text}.${parent.name.text}`, fn };
    }
  }
  return undefined;
}

/** 这段源码里所有 `invoke("命令", …)`。 */
function invokeSites(file: string, text: string): InvokeSite[] {
  const sites: InvokeSite[] = [];
  walk(sourceFile(file, text), (node) => {
    if (!ts.isCallExpression(node) || calleeName(node) !== "invoke") return;
    const [command, args] = node.arguments;
    if (!command || !ts.isStringLiteralLike(command)) return;
    const wrapper = enclosingWrapper(node);
    sites.push({
      file,
      command: command.text,
      wrapper: wrapper?.name,
      takesTrigger: wrapper ? hasTriggerParameter(wrapper.fn) : false,
      passesTrigger:
        !!args &&
        ts.isObjectLiteralExpression(args) &&
        args.properties.some(
          (property) =>
            property.name !== undefined &&
            ts.isIdentifier(property.name) &&
            property.name.text === "trigger",
        ),
    });
  });
  return sites;
}

const allInvokeSites = files.flatMap(({ name, text }) =>
  invokeSites(name, text),
);

/**
 * 额度取数的封装 → 谁把关。从 `src/lib/api/` 里实际 `invoke` 额度命令的封装得出：对象上的
 * 方法是 `api.method`；导出的函数是函数名，经 `export * as ns from "./file"` 再导出的另记
 * 一份 `ns.函数名`。
 */
function quotaFetchers(): Map<string, QuotaGate> {
  const fetchers = new Map<string, QuotaGate>();
  const index = files.find(({ name }) => name === "lib/api/index.ts")?.text;
  const namespaces = new Map(
    [...(index ?? "").matchAll(/export \* as (\w+) from "\.\/(\w+)"/g)].map(
      (match): [string, string] => [`lib/api/${match[2]}.ts`, match[1]],
    ),
  );
  for (const site of allInvokeSites) {
    const gate = QUOTA_FETCH_COMMANDS[site.command];
    if (!gate || !site.wrapper || !site.file.startsWith("lib/api/")) continue;
    fetchers.set(site.wrapper, gate);
    const namespace = namespaces.get(site.file);
    if (namespace && !site.wrapper.includes(".")) {
      fetchers.set(`${namespace}.${site.wrapper}`, gate);
    }
  }
  return fetchers;
}

/**
 * 这种把关方式的额度取数可以写在哪个查询 hook 里面。`quotaQuerySpec` 只是把键和取数函数
 * 放在一起的声明（查询 hook 和用户点的「测试」共用），请求仍由下面的 hook 或
 * `fetchQuotaManually` 发出；声明给了哪个 hook，见后面单独的那条测试。
 */
const GATING_HOOKS: Record<QuotaGate, string[]> = {
  both: ["useQuotaQuery", "quotaQuerySpec"],
  backend: ["useQuotaQuery", "useBackendGatedQuotaQuery", "quotaQuerySpec"],
};

/** 这段源码里不在该用的查询 hook 调用之内的额度取数调用。 */
function ungatedQuotaFetches(
  name: string,
  text: string,
  fetchers: Map<string, QuotaGate>,
): string[] {
  const found: string[] = [];
  walk(sourceFile(name, text), (node) => {
    if (!ts.isCallExpression(node)) return;
    const callee = calleeName(node);
    const gate = callee ? fetchers.get(callee) : undefined;
    if (!callee || !gate) return;
    for (let parent = node.parent; parent; parent = parent.parent) {
      if (
        ts.isCallExpression(parent) &&
        GATING_HOOKS[gate].includes(calleeName(parent) ?? "")
      ) {
        return;
      }
    }
    found.push(`${name}: ${callee}`);
  });
  return found;
}

/**
 * 上游 #10022 的两条状态查询：命令本身不是额度命令（读本机登录 / 账号列表），但带一个
 * 「要不要顺带联网」的参数，由「只手动查询额度」决定——DeepSeek Harness 的登录状态顺带向
 * 平台问资料和余额（`dsh_account_status(remote)`），Kimi 的账号列表顺带问昵称
 * （`kimi_oauth_status(identify)`）。它们各自读策略开关、各自定参数，不经额度查询 hook，
 * 也不进额度仓库。这里按上游的行为原样留着并明确豁免；DeepSeek 余额并进统一刷新入口之后
 * 这两条豁免要跟着收（Kimi 昵称不是额度，只读开关）。
 */
const DSH_ACCOUNT_STATUS = "components/providers/DshAccount.tsx";
const STATUS_COMMANDS_WITH_A_NETWORK_SIDE: Record<string, RegExp> = {
  [DSH_ACCOUNT_STATUS]: /dshApi\.accountStatus\(remote\)/,
  "components/providers/forms/hooks/useKimiOAuth.ts":
    /kimiOAuthApi\.status\(autoAllowed\)/,
};

describe("quota refresh policy lives in quotaPolicy.ts and the backend", () => {
  it("only quotaPolicy.ts reads the manual-only setting", () => {
    expect(
      filesMatching(/officialQuotaManualOnly/, [
        POLICY,
        // 设置的类型定义
        "types.ts",
        // 这个设置自己的开关：显示它、保存它
        "components/settings/auth/AutoQuotaToggle.tsx",
      ]),
    ).toEqual([]);
  });

  it("quota hooks do not apply the policy themselves", () => {
    expect(
      filesMatching(/\buseQuotaPolicy\b|\bisManualIdle\b/, [
        POLICY,
        ...Object.keys(STATUS_COMMANDS_WITH_A_NETWORK_SIDE),
      ]),
    ).toEqual([]);
  });

  it("the frontend keeps no reuse window or force-refresh side channel", () => {
    const patterns: [string, RegExp][] = [
      ["a force-refresh counter", /ForceRefreshEpoch|QuotaForceRefresh/],
      ["a skip-cache flag for quota commands", /\bskipCache\b/],
      [
        "a reuse-window constant",
        /\bQUOTA_\w*(REUSE|CACHE_TTL|MAX_AGE)\w*\b|\b\w*QUOTA_REUSE\w*\b/,
      ],
      [
        "a force flag on a quota command",
        /(codebuddy|workbuddy)AccountQuota\([^)]*\b(true|false|force)\b/,
      ],
    ];
    for (const [what, pattern] of patterns) {
      // `skipCache` 在别的功能里是个普通名字，只在发额度请求的目录里查
      const within = what.startsWith("a skip-cache") ? inQuotaDirs : undefined;
      const allowed = what.startsWith("a force-refresh counter")
        ? [DSH_ACCOUNT_STATUS]
        : [];
      expect(filesMatching(pattern, allowed, within), what).toEqual([]);
    }
  });

  // 上面两条的豁免只许这两处用，而且各自只把开关交给登记的那一条状态命令：
  // 文件里出现别的额度封装、或者不再读开关了（名单该删了）都过不了
  it("the exempt status commands are the only policy readers outside quotaPolicy.ts", () => {
    for (const [name, command] of Object.entries(
      STATUS_COMMANDS_WITH_A_NETWORK_SIDE,
    )) {
      const text = files.find((file) => file.name === name)?.text ?? "";
      expect(text, name).toMatch(/\buseQuotaPolicy\(\)/);
      expect(text, name).toMatch(command);
      expect(text, name).not.toMatch(/subscriptionApi|usageApi|getQuotaView/);
    }
  });

  // 额度多久重查一次只有一个来源：后端随模型 / 来源下发的间隔（`refreshMinutes`、
  // `autoQueryMinutes`）。前端只有一个调度函数（`quotaView.ts` 的 `quotaSchedule`）按它排
  // 什么时候问，没有按展示面、按服务写死的间隔或「多久算旧」。
  it("the frontend has no quota interval of its own", () => {
    const VIEW = "lib/query/quotaView.ts";
    // 已经删掉的写死的窗口和按面选规则的开关
    expect(
      filesMatching(
        /\bQUOTA_STALE\w*\b|\bstaleAfterMs\b|\bautoRefetchOptions\b|\bstaleness\b|\bQUOTA_\w*(INTERVAL|MINUTES|POLL)\w*\b/,
        [],
      ),
    ).toEqual([]);
    // 额度查询的 hook 只在调度函数所在的文件里用：别的文件给不了它 staleTime / 轮询间隔
    expect(
      filesMatching(/\buseQuotaQuery\b|\buseBackendGatedQuotaQuery\b/, [
        POLICY,
        VIEW,
      ]),
    ).toEqual([]);
    const text = (name: string) =>
      files.find((file) => file.name === name)?.text ?? "";
    // 调度函数之外，这两个文件里没有给额度查询定「多久算旧 / 多久来问」的地方
    const outsideSchedule = (source: string) => {
      const start = source.indexOf("export function quotaSchedule(");
      if (start < 0) return source;
      const end = source.indexOf("\n}\n", start);
      return source.slice(0, start) + source.slice(end);
    };
    expect(text(VIEW)).toContain("export function quotaSchedule(");
    const timing = (source: string) =>
      [
        ...source.matchAll(/\b(staleTime|refetchInterval)\s*:\s*([^,\n]+)/g),
      ].map((match) => `${match[1]}: ${match[2].trim()}`);
    expect(timing(outsideSchedule(text(VIEW)))).toEqual([]);
    expect(timing(text(POLICY))).toEqual([
      // 用户点的一次性查询：不看缓存新旧
      "staleTime: 0",
      // 「只手动查询额度」：关掉定时
      "refetchInterval: false",
    ]);
    // 调度函数里的间隔只来自模型和后端下发的那张卡的间隔，没有写死的分钟数
    const schedule = text(VIEW).slice(
      text(VIEW).indexOf("export function nextRefreshAt("),
      text(VIEW).indexOf("/** 瞬时失败后隔多久再试一次"),
    );
    expect(schedule).toContain("refreshMinutes");
    expect(schedule.match(/\b\d+\s*\*\s*60/g) ?? []).toEqual([]);
    expect(
      [...schedule.matchAll(/\b(\d[\d_]*)\b/g)]
        .map((match) => match[1])
        .filter((n) => !["0", "60_000", "1000"].includes(n)),
    ).toEqual([]);
  });

  // 额度命令按一份显式名单认（不靠「封装有没有 trigger 形参」）：名单和 `src/lib/api/` 里
  // 实际调用的命令对得上，新加的额度封装没登记就过不了。
  it("the quota command list matches the wrappers in src/lib/api", () => {
    const apiSites = allInvokeSites.filter(({ file }) =>
      file.startsWith("lib/api/"),
    );
    const invoked = new Set(apiSites.map(({ command }) => command));

    // 名单里的命令都还有封装在调（删了命令要把名单一起删）
    for (const command of [
      ...Object.keys(QUOTA_FETCH_COMMANDS),
      ...Object.keys(NOT_QUOTA_FETCH),
    ]) {
      expect(invoked, command).toContain(command);
    }
    expect(
      Object.keys(QUOTA_FETCH_COMMANDS).filter(
        (command) => command in NOT_QUOTA_FETCH,
      ),
    ).toEqual([]);

    // 名字像额度的命令都表过态：是额度取数，还是有原因的例外
    const undeclared = [...invoked].filter(
      (command) =>
        QUOTA_LIKE.test(command) &&
        !(command in QUOTA_FETCH_COMMANDS) &&
        !(command in NOT_QUOTA_FETCH),
    );
    expect(undeclared).toEqual([]);

    // 带 trigger 的封装调的一定是名单里的额度命令（名字不像额度的也漏不掉）
    expect(
      apiSites
        .filter(
          (site) =>
            (site.takesTrigger || site.passesTrigger) &&
            !(site.command in QUOTA_FETCH_COMMANDS),
        )
        .map(({ command }) => command),
    ).toEqual([]);

    // 额度命令都经后端的刷新入口，封装都把 trigger 显式传给后端（后端的参数是必填的）
    expect(
      apiSites
        .filter(
          (site) =>
            QUOTA_FETCH_COMMANDS[site.command] !== undefined &&
            !(site.takesTrigger && site.passesTrigger),
        )
        .map(({ wrapper, command }) => `${wrapper ?? "?"} -> ${command}`),
    ).toEqual([]);

    // 额度命令只经 `src/lib/api/` 的封装调，别处不直接 invoke
    expect(
      allInvokeSites
        .filter(
          (site) =>
            site.command in QUOTA_FETCH_COMMANDS &&
            (!site.file.startsWith("lib/api/") || !site.wrapper),
        )
        .map(({ file, command }) => `${file}: ${command}`),
    ).toEqual([]);
  });

  // 「只手动查询额度」在前端由 `useQuotaQuery` 把关，后端的统一刷新入口再按 `trigger` 把
  // 一道。供应商卡片的脚本额度（第三方余额 / 脚本不受约束）只由后端把关，可以走
  // `useBackendGatedQuotaQuery`。
  it("every quota fetch is issued from inside its gating query hook", () => {
    const fetchers = quotaFetchers();
    expect(Object.fromEntries(fetchers)).toEqual({
      "subscriptionApi.getQuotaView": "backend",
      "subscriptionApi.getSourceQuotaView": "both",
    });
    // 查的是发查询的地方：`lib/query/` 下的 hook，和别处自己用 react-query 发查询的文件。
    // 用户点「测试」时直接调一次命令（用量配置弹窗，带着 `manual`）不是自动查询，不在此列
    const issuesQueries = ({ name, text }: { name: string; text: string }) =>
      !name.startsWith("lib/api/") &&
      (name.startsWith("lib/query/") ||
        /\b(useQuery|useQueries|useQuotaQuery|useBackendGatedQuotaQuery)\b/.test(
          text,
        ));
    const violations = files
      .filter(issuesQueries)
      .flatMap(({ name, text }) => ungatedQuotaFetches(name, text, fetchers));
    expect(violations).toEqual([]);
  });

  // 额度查询的声明（`quotaQuerySpec`）只在 `lib/query/` 里写，只交给会把关的地方：查询 hook
  // 自动发，`fetchQuotaManually` 替用户点的那一次发。官方账号额度的声明不能交给只由后端
  // 把关的 `useBackendGatedQuotaQuery`——只有脚本额度那一条走它。
  it("quota query specs are declared in lib/query and only the script one is backend-gated", () => {
    expect(
      filesMatching(
        /\bquotaQuerySpec\(/,
        [POLICY],
        (name) => !name.startsWith("lib/query/"),
      ),
    ).toEqual([]);
    expect(filesMatching(/\buseBackendGatedQuotaQuery\b/, [POLICY])).toEqual([
      "lib/query/quotaView.ts",
    ]);
    const views = files.find(({ name }) => name === "lib/query/quotaView.ts");
    expect(
      [
        ...(views?.text ?? "").matchAll(
          /useBackendGatedQuotaQuery[^(]*\(\{\s*\.\.\.(\w+)\(/g,
        ),
      ].map((match) => match[1]),
    ).toEqual(["cardQuotaViewQuery"]);
    // 一次性的手动查询只有额度登记表的「测试」在发
    expect(filesMatching(/\bfetchQuotaManually\(/, [POLICY])).toEqual([
      "components/quota/quotaRegistry.tsx",
    ]);
  });

  // 「测试」这类用户点了才发的调用不在上面那条的范围里，但经后端刷新入口的命令是带着
  // trigger 的：写死 `auto` 就会被「只手动查询额度」拦下、还吃复用窗口
  it("one-off quota calls outside query hooks are manual", () => {
    const fetchers = quotaFetchers();
    const offenders: string[] = [];
    for (const { name, text } of files) {
      if (name.startsWith("lib/api/") || name === POLICY) continue;
      walk(sourceFile(name, text), (node) => {
        if (!ts.isCallExpression(node)) return;
        const callee = calleeName(node);
        const gate = callee ? fetchers.get(callee) : undefined;
        if (!callee || !gate) return;
        const trigger = node.arguments[node.arguments.length - 1];
        if (
          trigger &&
          ts.isStringLiteralLike(trigger) &&
          trigger.text !== "manual"
        ) {
          offenders.push(`${name}: ${callee}("${trigger.text}")`);
        }
      });
    }
    expect(offenders).toEqual([]);
  });

  it("the invoke scanner reads commands, wrappers and trigger arguments", () => {
    const sites = invokeSites(
      "lib/api/sample.ts",
      `
        export const sampleApi = {
          quota: (id: string, trigger: QuotaTrigger) =>
            invoke<Quota>("sample_quota", { id, trigger }),
          plain: async (id: string): Promise<Quota> => {
            return invoke("sample_usage", { id });
          },
        };
        export async function sampleBalance(trigger: QuotaTrigger) {
          return await invoke("sample_balance", { other: 1 });
        }
        const bare = invoke("sample_bare");
      `,
    );
    expect(sites).toEqual([
      {
        file: "lib/api/sample.ts",
        command: "sample_quota",
        wrapper: "sampleApi.quota",
        takesTrigger: true,
        passesTrigger: true,
      },
      {
        file: "lib/api/sample.ts",
        command: "sample_usage",
        wrapper: "sampleApi.plain",
        takesTrigger: false,
        passesTrigger: false,
      },
      {
        file: "lib/api/sample.ts",
        command: "sample_balance",
        wrapper: "sampleBalance",
        takesTrigger: true,
        passesTrigger: false,
      },
      {
        file: "lib/api/sample.ts",
        command: "sample_bare",
        wrapper: undefined,
        takesTrigger: false,
        passesTrigger: false,
      },
    ]);
  });

  it("the gating guard tells a gated fetch from a bare one", () => {
    const fetchers = new Map<string, QuotaGate>([
      ["copilotGetUsage", "both"],
      ["subscriptionApi.getQuota", "both"],
      ["usageApi.query", "backend"],
    ]);
    const check = (text: string) =>
      ungatedQuotaFetches("sample.ts", text, fetchers);
    expect(
      check(`
        export const useA = (id: string) =>
          useQuotaQuery({
            queryKey: ["a", id],
            queryFn: async (trigger) => {
              const usage = await copilotGetUsage(trigger);
              return subscriptionApi.getQuota(id, trigger) ?? usage;
            },
          });
        export const useScript = (id: string) =>
          useBackendGatedQuotaQuery({
            queryKey: ["usage", id],
            queryFn: (trigger) => usageApi.query(id, "claude", trigger),
          });
      `),
    ).toEqual([]);
    expect(
      check(`
        export const useB = () =>
          useQuery({ queryKey: ["b"], queryFn: () => copilotGetUsage("auto") });
        export const once = () => subscriptionApi.getQuota("claude", "auto");
        // 官方账号额度不能只交给后端把关
        export const useC = (id: string) =>
          useBackendGatedQuotaQuery({
            queryKey: ["c", id],
            queryFn: async (trigger) => {
              await copilotGetUsage(trigger);
              return subscriptionApi.getQuota(id, trigger);
            },
          });
        export const useD = () =>
          useQuery({ queryKey: ["d"], queryFn: () => usageApi.query("p", "claude", "auto") });
        // 别的对象上同名的方法、只是提到名字都不算
        const key = subscriptionKeys.getQuota("x");
        const ref = copilotGetUsage;
      `),
    ).toEqual([
      "sample.ts: copilotGetUsage",
      "sample.ts: subscriptionApi.getQuota",
      "sample.ts: copilotGetUsage",
      "sample.ts: subscriptionApi.getQuota",
      "sample.ts: usageApi.query",
    ]);
  });

  it("the guard patterns catch what they are meant to", () => {
    const caught: [RegExp, string][] = [
      [/officialQuotaManualOnly/, "data?.officialQuotaManualOnly === true"],
      [
        /ForceRefreshEpoch|QuotaForceRefresh/,
        "let codebuddyForceRefreshEpoch = 0;",
      ],
      [
        /ForceRefreshEpoch|QuotaForceRefresh/,
        "export function markWorkBuddyQuotaForceRefresh() {",
      ],
      [/\bskipCache\b/, "authApi.workbuddyAccountQuota(accountId!, skipCache)"],
      [
        /\bQUOTA_\w*(REUSE|CACHE_TTL|MAX_AGE)\w*\b|\b\w*QUOTA_REUSE\w*\b/,
        "const AGY_QUOTA_REUSE_MS = 20_000;",
      ],
    ];
    for (const [pattern, line] of caught) {
      expect(pattern.test(line), line).toBe(true);
    }
  });
});
