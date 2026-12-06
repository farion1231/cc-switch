// Uses the same production service driver and independent device processes.
import fs from "node:fs";
import assert from "node:assert/strict";
import { execute } from "./test-session-sync.mjs";
const config = JSON.parse(fs.readFileSync(process.argv[2], "utf8"));
config.runId ??= Date.now();
const report = {
  startedAt: new Date().toISOString(),
  backend: config.backend,
  cases: [],
};
const control = async (fault) => {
  const response = await fetch(
    config.control,
    fault === undefined ? {} : { method: "POST", body: JSON.stringify(fault) },
  );
  assert(response.ok);
  return response.json();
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
const ok = async (device, request) => {
  const response = await call(device, request);
  assert(response.ok, response.error);
  return response;
};
const initialize = async (name, provider = "codex") => {
  const devices = config.devices.map((device, i) => ({
    ...device,
    root: `${device.root}-${name}-${i}`,
    storage: {
      ...device.storage,
      profile: `${config.runId ?? Date.now()}-${name}`,
    },
  }));
  for (const device of devices)
    await call(device, {
      action: "init",
      storage: device.storage,
      codexConfig: device.codexConfig,
    });
  const session = await call(devices[0], { action: "fixture", provider });
  return { devices, session };
};
async function check(name, test) {
  await control(null);
  const started = Date.now();
  const data = await test();
  report.cases.push({
    name,
    passed: true,
    elapsedMs: Date.now() - started,
    ...data,
  });
  fs.writeFileSync(config.report, JSON.stringify(report, null, 2));
  console.log(JSON.stringify(report.cases.at(-1)));
}
try {
  for (const stage of ["objects", "indexes"])
    for (const mode of ["reject", "lost-response"])
      await check(`${stage}-${mode}`, async () => {
        const {
          devices: [a, b],
          session,
        } = await initialize(`${stage}-${mode}`);
        await control({ method: "PUT", path: `/${stage}/`, mode });
        const failed = await call(a, { action: "upload", session });
        assert(!failed.ok, "injected upload must report failure");
        await control(null);
        const retry = await ok(a, { action: "upload", session });
        const listing = await ok(b, { action: "list" });
        assert.equal(listing.value.length, 1);
        assert.equal(listing.value[0].revision, retry.value.revision);
        assert(!listing.value[0].conflict);
        await ok(b, { action: "restore", session: retry.value });
        return {
          retryUploadMs: retry.elapsedMs,
          errorReported: true,
          headsAfterRetry: 1,
        };
      });
  await check("offline-restart-retry", async () => {
    const {
      devices: [a, b],
      session,
    } = await initialize("offline");
    const first = await ok(a, { action: "upload", session });
    await control({ mode: "offline" });
    assert(!(await call(b, { action: "list" })).ok);
    assert(!(await call(b, { action: "restore", session: first.value })).ok);
    await control(null);
    const restored = await ok(b, { action: "restore", session: first.value });
    assert.equal(
      (await ok(b, { action: "restore", session: first.value })).value,
      restored.value,
    );
    return { restoreAfterReconnectMs: restored.elapsedMs };
  });
  await check("wrong-key-cannot-publish", async () => {
    const {
      devices: [a, b],
      session,
    } = await initialize("wrong-key");
    await ok(a, { action: "upload", session });
    await call(b, {
      action: "init",
      storage: { ...b.storage, encryptionKey: "wrong key" },
      codexConfig: b.codexConfig,
    });
    const other = await call(b, { action: "fixture" });
    assert(!(await call(b, { action: "upload", session: other })).ok);
    assert.equal((await ok(a, { action: "list" })).value.length, 1);
    return { peerIndexPreserved: true };
  });
  await check("tampered-object-rejected-then-retried", async () => {
    const {
      devices: [a, b],
      session,
    } = await initialize("tampered");
    const uploaded = await ok(a, { action: "upload", session });
    await control({ method: "GET", path: "/objects/", mode: "tamper" });
    assert(!(await call(b, { action: "restore", session: uploaded.value })).ok);
    await control(null);
    await ok(b, { action: "restore", session: uploaded.value });
    return { corruptArchiveRejected: true };
  });
  for (const provider of ["codex", "claude"])
    await check(`${provider}-concurrent-branches`, async () => {
      const {
        devices: [a, b],
        session,
      } = await initialize(`${provider}-conflict`, provider);
      const base = await ok(a, { action: "upload", session });
      const restored = await ok(b, { action: "restore", session: base.value });
      const identity = await call(b, {
        action: "identify",
        path: restored.value,
      });
      const sessionB = {
        providerId: provider,
        sessionId: identity.id,
        sourcePath: restored.value,
      };
      await call(a, {
        action: "fixture",
        provider,
        id: session.sessionId,
        path: session.sourcePath,
        append: "branch A",
      });
      await call(b, {
        action: "fixture",
        provider,
        id: identity.id,
        path: restored.value,
        append: "branch B",
      });
      const branches = await Promise.all([
        ok(a, { action: "upload", session }),
        ok(b, { action: "upload", session: sessionB }),
      ]);
      assert(branches.every((r) => r.value.parent === base.value.revision));
      const listing = await ok(a, { action: "list" });
      assert.equal(listing.value.length, 2);
      assert(listing.value.every((e) => e.conflict));
      for (const entry of listing.value)
        await ok(a, { action: "preview", session: entry });
      return { preservedHeads: 2 };
    });
  for (const mib of [1, 8, 32])
    await check(`${mib}-MiB`, async () => {
      const {
        devices: [a, b],
      } = await initialize(`large-${mib}`);
      const session = await call(a, {
        action: "fixture",
        paddingBytes: mib * 1024 * 1024,
      });
      const uploaded = await ok(a, { action: "upload", session });
      await control(null);
      const listing = await ok(b, { action: "list" });
      const calls = await control();
      assert(
        calls.every((r) => !r.path.includes("/objects/")),
        "listing fetched a payload",
      );
      const restored = await ok(b, {
        action: "restore",
        session: uploaded.value,
      });
      const identity = await call(b, {
        action: "identify",
        path: restored.value,
      });
      assert(identity.bytes >= mib * 1024 * 1024);
      return {
        bytes: uploaded.value.size,
        uploadMs: uploaded.elapsedMs,
        listMs: listing.elapsedMs,
        restoreMs: restored.elapsedMs,
        uploadMaxRssBytes: uploaded.maxRssBytes,
        restoreMaxRssBytes: restored.maxRssBytes,
        listPayloadRequests: 0,
      };
    });
  report.completedAt = new Date().toISOString();
  fs.writeFileSync(config.report, JSON.stringify(report, null, 2));
} finally {
  await control(null);
}
