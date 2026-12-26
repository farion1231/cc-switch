// Opt-in end-to-end runner. See docs/session-sync-testing.md for configuration.
// Each device runs this file with --worker, using its own native CLI and state.
import fs from "node:fs";
import path from "node:path";
import { spawn } from "node:child_process";
import { once } from "node:events";
import { createInterface } from "node:readline";
import assert from "node:assert/strict";
import { randomUUID } from "node:crypto";
import { fileURLToPath } from "node:url";

export async function execute(command, args, options = {}) {
  const child = spawn(command, args, {
    ...options,
    stdio: ["pipe", "pipe", "pipe"],
  });
  let out = "",
    err = "";
  child.stdout.on("data", (c) => (out += c));
  child.stderr.on("data", (c) => (err += c));
  child.stdin.end(options.input);
  const timer = setTimeout(() => child.kill("SIGKILL"), 240_000);
  const [code] = await once(child, "close");
  clearTimeout(timer);
  if (code !== 0)
    throw new Error(
      `${command} exited ${code}: ${err.slice(-2000)} ${out.slice(-1000)}`,
    );
  return out;
}

async function nativeTurn(request) {
  const { root, prompt, id, model } = request;
  const home = path.join(root, ".codex");
  const child = spawn(process.env.CODEX ?? "codex", ["app-server", "--stdio"], {
    cwd: path.join(root, "project"),
    env: {
      ...process.env,
      CODEX_HOME: home,
      NO_PROXY: "127.0.0.1,localhost,::1",
    },
    stdio: ["pipe", "pipe", "pipe"],
  });
  const stderr = fs.createWriteStream(path.join(root, "native-stderr.log"), {
    flags: "a",
  });
  child.stderr.pipe(stderr);
  let sequence = 0;
  const pending = new Map();
  const lines = createInterface({ input: child.stdout });
  lines.on("line", (line) => {
    const message = JSON.parse(line);
    const item = pending.get(message.id);
    if (item) {
      pending.delete(message.id);
      message.error
        ? item.reject(new Error(JSON.stringify(message.error)))
        : item.resolve(message.result);
    }
  });
  const rpc = (method, params) =>
    new Promise((resolve, reject) => {
      const id = ++sequence;
      pending.set(id, { resolve, reject });
      child.stdin.write(JSON.stringify({ id, method, params }) + "\n");
    });
  const timer = setTimeout(() => {
    for (const item of pending.values())
      item.reject(new Error("native turn timed out"));
    child.kill("SIGKILL");
  }, 180_000);
  try {
    await rpc("initialize", {
      clientInfo: { name: "cc_switch_sync_test", version: "1" },
      capabilities: { experimentalApi: true },
    });
    child.stdin.write('{"method":"initialized"}\n');
    const { thread } = await rpc(id ? "thread/resume" : "thread/start", {
      ...(id ? { threadId: id } : {}),
      cwd: fs.realpathSync(path.join(root, "project")),
      model,
      approvalPolicy: "never",
      sandbox: "danger-full-access",
      runtimeWorkspaceRoots: [fs.realpathSync(root)],
    });
    await rpc("turn/start", {
      threadId: thread.id,
      input: [{ type: "text", text: prompt, text_elements: [] }],
    });
    const deadline = Date.now() + 175_000;
    while (Date.now() < deadline) {
      let current;
      try {
        ({ thread: current } = await rpc("thread/read", {
          threadId: thread.id,
          includeTurns: true,
        }));
      } catch (error) {
        // A new thread may be returned before its rollout has been flushed.
        if (!/is empty|list_turns is not supported yet/.test(error.message))
          throw error;
        await new Promise((resolve) => setTimeout(resolve, 200));
        continue;
      }
      const last = current.turns.at(-1);
      if (last?.status === "completed") return current;
      if (last?.status === "failed")
        throw new Error(JSON.stringify(last.error));
      await new Promise((resolve) => setTimeout(resolve, 200));
    }
    throw new Error("native turn did not finish");
  } finally {
    clearTimeout(timer);
    lines.close();
    const closed =
      child.exitCode === null ? once(child, "close") : Promise.resolve();
    child.stdin.end();
    await closed;
    stderr.end();
  }
}

async function worker(request) {
  const { root } = request;
  if (request.action === "init") {
    fs.mkdirSync(path.join(root, ".cc-switch"), { recursive: true });
    for (const directory of [".codex", ".claude", "project"])
      fs.mkdirSync(path.join(root, directory), { recursive: true });
    fs.writeFileSync(
      path.join(root, ".cc-switch/settings.json"),
      JSON.stringify({
        sessionCloudSync: {
          enabled: true,
          autoUpload: false,
          backend: request.backend,
        },
        ...(request.backend === "webdav"
          ? { webdavSync: request.storage }
          : { s3Sync: request.storage }),
      }),
      { mode: 0o600 },
    );
    if (request.codexConfig)
      fs.writeFileSync(
        path.join(root, ".codex/config.toml"),
        request.codexConfig,
        { mode: 0o600 },
      );
    if (request.claudeEnv)
      fs.writeFileSync(
        path.join(root, "claude-env.json"),
        JSON.stringify(request.claudeEnv),
        { mode: 0o600 },
      );
    return {
      initialized: true,
      platform: process.platform,
      arch: process.arch,
    };
  }
  if (request.action === "native") {
    const started = Date.now();
    let thread;
    if (request.provider === "claude") {
      const env = {
        ...process.env,
        ...JSON.parse(
          fs.readFileSync(path.join(root, "claude-env.json"), "utf8"),
        ),
        CLAUDE_CONFIG_DIR: path.join(root, ".claude"),
        CLAUDECODE: "",
      };
      const output = JSON.parse(
        await execute(
          process.env.CLAUDE ?? "claude",
          [
            "--bare",
            "-p",
            request.prompt,
            "--model",
            request.model,
            "--output-format",
            "json",
            "--tools",
            "",
            ...(request.id ? ["--resume", request.id] : []),
          ],
          { cwd: path.join(root, "project"), env },
        ),
      );
      const directory = path.join(root, ".claude/projects");
      const source = fs
        .readdirSync(directory, { recursive: true })
        .find((name) => path.basename(name) === `${output.session_id}.jsonl`);
      assert(source, "native Claude transcript exists");
      thread = {
        id: output.session_id,
        path: path.join(directory, source),
        turns: [{ result: output.result }],
      };
    } else {
      thread = await nativeTurn(request);
    }
    const records = fs
      .readFileSync(thread.path, "utf8")
      .trim()
      .split("\n")
      .map(JSON.parse);
    const lastTurn = records.findLastIndex(
      (r) => r.type === "event_msg" && r.payload?.type === "task_started",
    );
    const checks = request.textOnly
      ? undefined
      : await execute("python3", ["checks.py"], {
          cwd: path.join(root, "project"),
        });
    return {
      id: thread.id,
      path: thread.path,
      elapsedMs: Date.now() - started,
      turns: thread.turns.length,
      toolCalls: records
        .slice(Math.max(0, lastTurn))
        .filter(
          (r) =>
            r.type === "response_item" &&
            ["function_call", "custom_tool_call"].includes(r.payload?.type),
        ).length,
      text: JSON.stringify(thread.turns.at(-1)),
      bytes: fs.statSync(thread.path).size,
      checksPassed: !request.textOnly,
      checks,
    };
  }
  if (request.action === "files") {
    if (request.files)
      for (const [name, content] of Object.entries(request.files)) {
        assert(
          !name.includes("/") && !name.includes("\\") && name !== "..",
          "fixture filename",
        );
        fs.writeFileSync(path.join(root, "project", name), content);
      }
    return Object.fromEntries(
      fs
        .readdirSync(path.join(root, "project"))
        .filter((name) =>
          fs.statSync(path.join(root, "project", name)).isFile(),
        )
        .map((name) => [
          name,
          fs.readFileSync(path.join(root, "project", name), "utf8"),
        ]),
    );
  }
  if (request.action === "identify") {
    const records = fs
      .readFileSync(request.path, "utf8")
      .trim()
      .split("\n")
      .map(JSON.parse);
    return {
      id: records[0].payload?.id ?? records.find((r) => r.sessionId)?.sessionId,
      bytes: fs.statSync(request.path).size,
    };
  }
  if (request.action === "fixture") {
    const provider = request.provider ?? "codex";
    const id = request.id ?? randomUUID();
    const directory = path.join(
      root,
      provider === "codex" ? ".codex/sessions" : ".claude/projects/fixture",
    );
    fs.mkdirSync(directory, { recursive: true });
    const source = request.path ?? path.join(directory, `${id}.jsonl`);
    const cwd = path.join(root, "project");
    const timestamp = new Date().toISOString();
    const records =
      provider === "codex"
        ? [
            {
              timestamp,
              type: "session_meta",
              payload: { id, cwd, model_provider: "sync_test" },
            },
            {
              timestamp,
              type: "response_item",
              payload: {
                type: "message",
                role: "user",
                content: [
                  { type: "input_text", text: "Session transport fixture" },
                ],
              },
            },
            {
              timestamp,
              type: "event_msg",
              payload: { type: "task_complete" },
            },
          ]
        : [
            {
              timestamp,
              type: "user",
              sessionId: id,
              cwd,
              message: { role: "user", content: "Session transport fixture" },
            },
            {
              timestamp,
              type: "assistant",
              sessionId: id,
              cwd,
              message: {
                role: "assistant",
                content: [{ type: "text", text: "Finished" }],
              },
            },
          ];
    if (request.append) {
      const record =
        provider === "codex"
          ? {
              timestamp,
              type: "response_item",
              payload: {
                type: "message",
                role: "assistant",
                content: [{ type: "output_text", text: request.append }],
              },
            }
          : {
              timestamp,
              type: "assistant",
              sessionId: id,
              cwd,
              message: {
                role: "assistant",
                content: [{ type: "text", text: request.append }],
              },
            };
      fs.appendFileSync(source, JSON.stringify(record) + "\n");
    } else {
      if (request.paddingBytes)
        records[1].padding = "x".repeat(request.paddingBytes);
      fs.writeFileSync(
        source,
        records.map((r) => JSON.stringify(r)).join("\n") + "\n",
      );
    }
    return { providerId: provider, sessionId: id, sourcePath: source };
  }
  const filename = path.join(root, "request.json");
  fs.writeFileSync(
    filename,
    JSON.stringify({ ...request, projectDir: path.join(root, "project") }),
    { mode: 0o600 },
  );
  const resourceFile = path.join(root, "resources.txt");
  const measure = fs.existsSync("/usr/bin/time");
  await execute(
    measure ? "/usr/bin/time" : request.driver,
    [
      ...(measure
        ? [
            ...(process.platform === "darwin" ? ["-l"] : ["-v"]),
            "-o",
            resourceFile,
            request.driver,
          ]
        : []),
      "--exact",
      "services::session_sync::tests::session_sync_service_driver",
      "--ignored",
      "--nocapture",
    ],
    {
      env: {
        ...process.env,
        CC_SWITCH_TEST_HOME: root,
        CC_SWITCH_SESSION_SYNC_REQUEST: filename,
        NO_PROXY: "127.0.0.1,localhost,::1",
      },
    },
  );
  const response = JSON.parse(
    fs.readFileSync(path.join(root, "request.response.json"), "utf8"),
  );
  const resources = measure ? fs.readFileSync(resourceFile, "utf8") : "";
  const rss =
    process.platform === "darwin"
      ? resources.match(/(\d+)\s+maximum resident set size/)
      : resources.match(/Maximum resident set size \(kbytes\):\s*(\d+)/);
  if (rss)
    response.maxRssBytes =
      Number(rss[1]) * (process.platform === "darwin" ? 1 : 1024);
  return response;
}

async function run(config) {
  const report = {
    startedAt: new Date().toISOString(),
    model: config.model,
    mode: config.textOnly ? "mock-model-text-only" : "real-model",
    provider: config.provider ?? "codex",
    backend: config.backend,
    rounds: [],
    devices: [],
  };
  const call = async (device, request) =>
    JSON.parse(
      await execute(device.command[0], device.command.slice(1), {
        input: JSON.stringify({
          root: device.root,
          driver: device.driver,
          backend: config.backend,
          ...request,
        }),
      }),
    );
  for (const device of config.devices)
    report.devices.push(
      await call(device, {
        action: "init",
        backend: config.backend,
        storage: device.storage,
        codexConfig: device.codexConfig,
        claudeEnv: device.claudeEnv,
      }),
    );
  let current, meta;
  const marker = "cedar-" + Math.random().toString(36).slice(2);
  for (let round = 0; round <= (config.handoffs ?? 6); round++) {
    const device = config.devices[round % 2];
    let restored;
    const data = { round, device: round % 2 };
    if (round > 0) {
      const listing = await call(device, { action: "list" });
      assert(listing.ok, listing.error);
      const heads = listing.value.filter((e) => e.sessionId === meta.sessionId);
      assert.equal(heads.length, 1, "one cloud head after a linear handoff");
      assert.equal(heads[0].revision, meta.revision);
      assert(!heads[0].conflict);
      data.listMs = listing.elapsedMs;
      restored = await call(device, { action: "restore", session: heads[0] });
      assert(restored.ok, restored.error);
      data.restoreMs = restored.elapsedMs;
      const again = await call(device, {
        action: "restore",
        session: heads[0],
      });
      assert(again.ok, again.error);
      assert.equal(
        again.value,
        restored.value,
        "restart retains restore deduplication",
      );
      current = await call(device, {
        action: "identify",
        path: restored.value,
      });
    }
    const prompt = config.textOnly
      ? round === 0
        ? `Remember this private conversation marker: ${marker}.`
        : `Continue on device ${round % 2}, turn ${round}. Reply with our initial private marker.`
      : round === 0
        ? `We will continue this task on other computers. Remember this private conversation marker: ${marker}. Create task.py with total(values) returning their sum. Create checks.py using unittest with two tests. Run python3 checks.py. Keep the marker only in this conversation, never in a file. Reply with the marker after the tests pass.`
        : `Continue the same task on this computer. Read task.py and checks.py. Add a new passing test covering ${["negative numbers", "an empty list", "decimal values", "a tuple", "a generator", "large integers"][(round - 1) % 6]}. Run python3 checks.py. Reply with the private marker from our first turn; do not write the marker in any file.`;
    current = await call(device, {
      action: "native",
      id: round ? current.id : undefined,
      prompt,
      model: config.model,
      provider: config.provider,
      textOnly: config.textOnly,
    });
    assert(
      current.text.includes(marker),
      "resumed model remembers the initial conversation marker",
    );
    if (!config.textOnly)
      assert(current.toolCalls > 0, "native CLI performed actual tool calls");
    data.nativeMs = current.elapsedMs;
    data.bytes = current.bytes;
    data.toolCalls = current.toolCalls;
    data.checksPassed = current.checksPassed;
    if (!config.textOnly) {
      const files = await call(device, { action: "files" });
      assert(
        Object.hasOwn(files, "task.py") && Object.hasOwn(files, "checks.py"),
      );
      assert(
        !JSON.stringify(files).includes(marker),
        "marker must come from history, not project files",
      );
      const other = config.devices[(round + 1) % 2];
      // Project transfer is deliberately separate; session sync does not copy files.
      await call(other, { action: "files", files });
    }
    const uploaded = await call(device, {
      action: "upload",
      session: {
        providerId: config.provider ?? "codex",
        sessionId: current.id,
        sourcePath: current.path,
      },
    });
    assert(uploaded.ok, uploaded.error);
    if (meta) {
      assert.equal(
        uploaded.value.sessionId,
        meta.sessionId,
        "logical identity survives a fresh native UUID",
      );
      assert.equal(
        uploaded.value.parent,
        meta.revision,
        "linear revision parent survives process restart",
      );
    }
    meta = uploaded.value;
    data.uploadMs = uploaded.elapsedMs;
    const unchanged = await call(device, {
      action: "upload",
      session: {
        providerId: config.provider ?? "codex",
        sessionId: current.id,
        sourcePath: current.path,
      },
    });
    assert(unchanged.ok, unchanged.error);
    assert.equal(
      unchanged.value.revision,
      meta.revision,
      "unchanged upload is idempotent",
    );
    report.rounds.push(data);
    fs.writeFileSync(config.report, JSON.stringify(report, null, 2));
    console.log(JSON.stringify(data));
  }
  report.completedAt = new Date().toISOString();
  report.passedHandoffs = report.rounds.length - 1;
  fs.writeFileSync(config.report, JSON.stringify(report, null, 2));
}

if (
  process.argv[1] === fileURLToPath(import.meta.url) &&
  process.argv[2] === "--worker"
) {
  let input = "";
  for await (const chunk of process.stdin) input += chunk;
  console.log(JSON.stringify(await worker(JSON.parse(input))));
} else if (process.argv[1] === fileURLToPath(import.meta.url)) {
  await run(JSON.parse(fs.readFileSync(process.argv[2], "utf8")));
}
