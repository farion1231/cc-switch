// Optional native integration check. All model traffic uses a loopback mock.
// Run from the repository root with the corresponding CLI and cargo on PATH.
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import http from "node:http";
import { once } from "node:events";
import { spawn } from "node:child_process";
import { createInterface } from "node:readline";
const root = fs.mkdtempSync(
  path.join(os.tmpdir(), "cc-switch-native-roundtrip-"),
);
const projectA = path.join(root, "project-a"),
  projectB = path.join(root, "project-b");
const homeA = path.join(root, "codex-a"),
  homeB = path.join(root, "codex-b");
for (const d of [projectA, projectB, homeA, homeB]) fs.mkdirSync(d);
const requests = [];
const server = http.createServer(async (req, res) => {
  if (req.method === "GET") {
    res.writeHead(200, { "content-type": "application/json" });
    res.end(JSON.stringify({ data: [{ id: "gpt-6.1-sol" }] }));
    return;
  }
  const chunks = [];
  for await (const c of req) chunks.push(c);
  const body = JSON.parse(Buffer.concat(chunks));
  requests.push({ url: req.url, body });
  res.writeHead(200, { "content-type": "text/event-stream" });
  const item = {
    type: "message",
    id: "msg_" + requests.length,
    role: "assistant",
    status: "completed",
    content: [{ type: "output_text", text: "SYNC_OK", annotations: [] }],
  };
  for (const event of [
    { type: "response.created", response: { id: "resp_sync", output: [] } },
    { type: "response.output_item.done", output_index: 0, item },
    {
      type: "response.completed",
      response: {
        id: "resp_sync",
        status: "completed",
        output: [item],
        usage: { input_tokens: 1, output_tokens: 1, total_tokens: 2 },
      },
    },
  ])
    res.write("data: " + JSON.stringify(event) + "\n\n");
  res.end();
});
server.listen(0, "127.0.0.1");
await once(server, "listening");
for (const [home, provider] of [
  [homeA, "source_only"],
  [homeB, "destination_only"],
])
  fs.writeFileSync(
    path.join(home, "config.toml"),
    `model="gpt-6.1-sol"\nmodel_provider="${provider}"\ncli_auth_credentials_store="file"\n[analytics]\nenabled=false\n[model_providers.${provider}]\nname="Local test"\nbase_url="http://127.0.0.1:${server.address().port}/v1"\nwire_api="responses"\n`,
  );
async function session(home, operation) {
  const child = spawn("codex", ["app-server", "--stdio"], {
    env: {
      ...process.env,
      CODEX_HOME: home,
      NO_PROXY: "127.0.0.1,localhost,::1",
    },
    stdio: ["pipe", "pipe", "pipe"],
  });
  const stderr = fs.createWriteStream(path.join(home, "stderr.log"));
  child.stderr.pipe(stderr);
  let next = 0;
  const pending = new Map();
  const lines = createInterface({ input: child.stdout });
  lines.on("line", (line) => {
    let message;
    try {
      message = JSON.parse(line);
    } catch {
      return;
    }
    const request = pending.get(message.id);
    if (request) {
      pending.delete(message.id);
      message.error
        ? request.reject(new Error(JSON.stringify(message.error)))
        : request.resolve(message.result);
    }
  });
  const rpc = (method, params) =>
    new Promise((resolve, reject) => {
      const id = ++next;
      pending.set(id, { resolve, reject });
      child.stdin.write(JSON.stringify({ id, method, params }) + "\n");
    });
  const timer = setTimeout(() => {
    for (const p of pending.values()) p.reject(new Error("timeout"));
    child.kill("SIGKILL");
  }, 45000);
  try {
    await rpc("initialize", {
      clientInfo: { name: "cc_switch_session_test", version: "1.0" },
      capabilities: { experimentalApi: true },
    });
    child.stdin.write('{"method":"initialized"}\n');
    return await operation(rpc);
  } finally {
    clearTimeout(timer);
    lines.close();
    child.stdin.end();
    child.kill();
    await once(child, "close");
    stderr.end();
  }
}
async function turn(rpc, id, text) {
  await rpc("turn/start", {
    threadId: id,
    input: [{ type: "text", text, text_elements: [] }],
  });
  for (let i = 0; i < 150; i++) {
    const r = await rpc("thread/read", { threadId: id, includeTurns: true });
    if (r.thread.turns.at(-1)?.status === "completed") return r.thread;
    await new Promise((r) => setTimeout(r, 30));
  }
  throw new Error("turn not completed");
}
try {
  const first = await session(homeA, async (rpc) => {
    const { thread } = await rpc("thread/start", {
      cwd: fs.realpathSync(projectA),
      runtimeWorkspaceRoots: [fs.realpathSync(root)],
      approvalPolicy: "never",
      sandbox: "read-only",
    });
    return turn(rpc, thread.id, "Remember the first computer");
  });
  fs.writeFileSync(
    path.join(root, "fixture.json"),
    JSON.stringify(
      {
        root,
        projectA: fs.realpathSync(projectA),
        projectB: fs.realpathSync(projectB),
        homeA,
        homeB,
        first,
      },
      null,
      2,
    ),
  );

  const test = spawn(
    process.env.CARGO ?? "cargo",
    [
      "test",
      "--manifest-path",
      "src-tauri/Cargo.toml",
      "--locked",
      "--lib",
      "native_rollout_fixture_round_trip",
      "--",
      "--ignored",
      "--nocapture",
    ],
    {
      cwd: process.cwd(),
      env: {
        ...process.env,
        CC_SWITCH_TEST_HOME: path.join(root, "test-home"),
        CC_SWITCH_SESSION_SYNC_FIXTURE_ROOT: root,
      },
      stdio: "inherit",
    },
  );
  const [code] = await once(test, "close");
  if (code !== 0) throw new Error("native restore failed: " + code);
  const restored = JSON.parse(
    fs.readFileSync(path.join(root, "restored.json"), "utf8"),
  );
  const last = await session(homeB, async (rpc) => {
    const resume = await rpc("thread/resume", {
      threadId: restored.id,
      excludeTurns: true,
    });
    if (resume.modelProvider !== "destination_only")
      throw new Error("wrong provider " + resume.modelProvider);
    const actual = fs.realpathSync.native(resume.thread.cwd);
    const expected = fs.realpathSync.native(projectB);
    if (path.relative(expected, actual) !== "")
      throw new Error(`Expected project ${expected}, resumed in ${actual}`);
    return turn(rpc, restored.id, "Continue on the second computer");
  });
  const input = JSON.stringify(requests.at(-1).body.input);
  if (
    !input.includes("Remember the first computer") ||
    !input.includes("Continue on the second computer") ||
    !input.includes("SYNC_OK")
  )
    throw new Error("history lost: " + input);
  console.log(
    JSON.stringify(
      {
        pass: true,
        originalId: first.id,
        restoredId: restored.id,
        restoredTurns: last.turns.length,
        originalCwd: first.cwd,
        restoredCwd: last.cwd,
        requests: requests.length,
        provider: "destination_only",
        previousHistoryInNextRequest: true,
        root,
      },
      null,
      2,
    ),
  );
} finally {
  server.closeAllConnections();
  server.close();
  fs.rmSync(root, { recursive: true, force: true });
}
