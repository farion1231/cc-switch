import assert from "node:assert/strict";
import { createHash, createPublicKey, verify } from "node:crypto";
import { readFileSync, writeFileSync } from "node:fs";

const read = (name) => readFileSync(name, "utf8").trim();
const repo = "ljdong-fy/cc-switch";
const releases = "https://github.com/" + repo + "/releases";
const config = JSON.parse(read("src-tauri/tauri.conf.json"));
const { pubkey, endpoints } = config.plugins.updater;
const version = config.version;
const tag = "v" + version;
assert.match(version, /^\d+\.\d+\.\d+$/);
assert.equal(process.env.GITHUB_REPOSITORY, repo);
assert.equal(process.env.GITHUB_REF_NAME, tag);
assert.equal(JSON.parse(read("package.json")).version, version);
assert.equal(
  read("src-tauri/Cargo.toml").match(/^version = "([^"]+)"/m)?.[1],
  version,
);
assert.deepEqual(endpoints, [releases + "/latest/download/latest.json"]);
if (process.argv[2] === "--check") process.exit(0);

// Check the MSI and its signed version against the public key embedded in the app.
const name = "CC-Switch-" + tag + "-Windows.msi";
const file = "release-assets/" + name;
const signature = read(file + ".sig");
const decode = (value) => Buffer.from(value, "base64");
const lines = (value) => decode(value).toString().trim().split(/\r?\n/);
const key = decode(lines(pubkey)[1]);
const [, raw, trusted, globalSig] = lines(signature);
const packet = decode(raw);
assert.equal(packet.subarray(0, 2).toString(), "ED");
assert.deepEqual(packet.subarray(2, 10), key.subarray(2, 10));
const publicKey = createPublicKey({
  format: "der",
  type: "spki",
  key: Buffer.concat([
    Buffer.from("302a300506032b6570032100", "hex"),
    key.subarray(10),
  ]),
});
const digest = createHash("blake2b512").update(readFileSync(file)).digest();
const sig = packet.subarray(10);
assert(verify(null, digest, publicKey, sig), "MSI signature mismatch");
assert(trusted.startsWith("trusted comment: "));
const comment = trusted.slice("trusted comment: ".length);
assert(
  verify(
    null,
    Buffer.concat([sig, Buffer.from(comment)]),
    publicKey,
    decode(globalSig),
  ),
);
assert(comment.split("\t").includes("version:" + version));
const url = releases + "/download/" + tag + "/" + name;
const manifest = {
  version,
  notes: "CC Switch " + tag + " (ljdong-fy, Windows x64)",
  pub_date: new Date().toISOString(),
  platforms: { "windows-x86_64": { signature, url } },
};
writeFileSync(
  "release-assets/latest.json",
  JSON.stringify(manifest, null, 2) + "\n",
);
