// Optional native integration check. All model traffic uses a loopback mock.
// Run from the repository root with the corresponding CLI and cargo on PATH.
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import http from "node:http";
import { spawn } from "node:child_process";
import { once } from "node:events";
const root = fs.mkdtempSync(path.join(os.tmpdir(), "cc-switch-native-claude-"));
const [projectA, projectB, homeA, homeB] = [
  "project-a",
  "project-café🌊",
  "claude-a",
  "claude-b",
].map((n) => path.join(root, n));
for (const d of [projectA, projectB, homeA, homeB]) fs.mkdirSync(d);
const requests = [];
const server = http.createServer(async (req, res) => {
  const chunks = [];
  for await (const c of req) chunks.push(c);
  let body;
  try {
    body = JSON.parse(Buffer.concat(chunks));
  } catch {
    body = {};
  }
  requests.push({ url: req.url, body });
  if (req.url.includes("count_tokens")) {
    res.writeHead(200, { "content-type": "application/json" });
    res.end('{"input_tokens":1}');
    return;
  }
  const message = {
    id: "msg_test_" + requests.length,
    type: "message",
    role: "assistant",
    model: body.model,
    content: [{ type: "text", text: "CLAUDE_SYNC_OK" }],
    stop_reason: "end_turn",
    stop_sequence: null,
    usage: { input_tokens: 1, output_tokens: 1 },
  };
  if (!body.stream) {
    res.writeHead(200, { "content-type": "application/json" });
    res.end(JSON.stringify(message));
    return;
  }
  res.writeHead(200, { "content-type": "text/event-stream" });
  for (const event of [
    {
      type: "message_start",
      message: {
        ...message,
        content: [],
        stop_reason: null,
        usage: { input_tokens: 1, output_tokens: 0 },
      },
    },
    {
      type: "content_block_start",
      index: 0,
      content_block: { type: "text", text: "" },
    },
    {
      type: "content_block_delta",
      index: 0,
      delta: { type: "text_delta", text: "CLAUDE_SYNC_OK" },
    },
    { type: "content_block_stop", index: 0 },
    {
      type: "message_delta",
      delta: { stop_reason: "end_turn", stop_sequence: null },
      usage: { output_tokens: 1 },
    },
    { type: "message_stop" },
  ])
    res.write(
      "event: " + event.type + "\ndata: " + JSON.stringify(event) + "\n\n",
    );
  res.end();
});
server.listen(0, "127.0.0.1");
await once(server, "listening");
async function run(home, project, prompt, id) {
  const args = [
    "--bare",
    "-p",
    prompt,
    "--model",
    "claude-sonnet-4-6",
    "--output-format",
    "json",
    "--tools",
    "",
    ...(id ? ["--resume", id] : []),
  ];
  const env = {
    ...process.env,
    CLAUDE_CONFIG_DIR: home,
    ANTHROPIC_BASE_URL: `http://127.0.0.1:${server.address().port}`,
    ANTHROPIC_API_KEY: "test-only",
    CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC: "1",
    CLAUDECODE: "",
    NO_PROXY: "127.0.0.1,localhost,::1",
  };
  delete env.ANTHROPIC_AUTH_TOKEN;
  delete env.CLAUDE_CODE_OAUTH_TOKEN;
  const p = spawn("claude", args, {
    cwd: project,
    env,
    stdio: ["ignore", "pipe", "pipe"],
  });
  let out = "",
    err = "";
  p.stdout.on("data", (c) => (out += c));
  p.stderr.on("data", (c) => (err += c));
  const timer = setTimeout(() => p.kill("SIGKILL"), 35000);
  const [code] = await once(p, "close");
  clearTimeout(timer);
  fs.writeFileSync(path.join(home, "run.log"), out + "\n" + err);
  if (code !== 0)
    throw new Error("claude failed " + code + " " + out + " " + err);
  return JSON.parse(out);
}
try {
  let first = await run(homeA, projectA, "Initial Claude fixture");
  first = await run(
    homeA,
    projectA,
    "Remember the first Claude computer",
    first.session_id,
  );
  const files = fs
    .readdirSync(path.join(homeA, "projects"), { recursive: true })
    .filter((n) => n.endsWith(".jsonl"));
  const source = files.find(
    (n) => path.basename(n) === first.session_id + ".jsonl",
  );
  if (!source)
    throw new Error("no source transcript " + JSON.stringify({ first, files }));
  fs.writeFileSync(
    path.join(root, "fixture.json"),
    JSON.stringify({
      provider: "claude",
      projectA: fs.realpathSync(projectA),
      projectB: fs.realpathSync(projectB),
      homeA,
      homeB,
      first: {
        id: first.session_id,
        path: path.join(homeA, "projects", source),
      },
    }),
  );
  const p = spawn(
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
  const [code] = await once(p, "close");
  if (code !== 0) throw new Error("Rust restore failed");
  const restored = JSON.parse(
    fs.readFileSync(path.join(root, "restored.json")),
  );
  const last = await run(
    homeB,
    projectB,
    "Continue on the second Claude computer",
    restored.id,
  );
  const input = JSON.stringify(
    requests.filter((r) => r.url.includes("/messages")).at(-1).body.messages,
  );
  if (
    !input.includes("Remember the first Claude computer") ||
    !input.includes("CLAUDE_SYNC_OK") ||
    !input.includes("Continue on the second Claude computer")
  )
    throw new Error("history lost " + input);
  console.log(
    JSON.stringify(
      {
        pass: true,
        originalId: first.session_id,
        restoredId: restored.id,
        result: last.result,
        previousHistoryInNextRequest: true,
        requests: requests.length,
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
