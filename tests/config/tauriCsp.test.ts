import { readdirSync, readFileSync } from "node:fs";
import path from "node:path";
import { describe, expect, it } from "vitest";

const tauriDir = path.resolve(__dirname, "../../src-tauri");

// 平台配置（tauri.windows.conf.json 等）会覆盖主配置，写了自己的 csp 也要一起检查
const policies = readdirSync(tauriDir)
  .filter((file) => /^tauri(\..+)?\.conf\.json$/.test(file))
  .flatMap((file) => {
    const config = JSON.parse(
      readFileSync(path.join(tauriDir, file), "utf8"),
    ) as { app?: { security?: { csp?: string } } };
    const csp = config.app?.security?.csp;
    return csp ? [{ file, csp }] : [];
  });

const sourcesOf = (csp: string, directive: string) =>
  csp
    .split(";")
    .map((part) => part.trim().split(/\s+/))
    .find(([name]) => name === directive)
    ?.slice(1);

describe("Tauri CSP", () => {
  it("is defined in the main config", () => {
    expect(policies.map(({ file }) => file)).toContain("tauri.conf.json");
  });

  // 会话图片用 URL.createObjectURL 生成的 blob: 地址显示（src/lib/query/sessions.ts）。
  // CSP 只在打包后的应用里生效，漏掉 blob: 时 pnpm dev 看不出来
  it.each(policies)("allows blob: images in $file", ({ csp }) => {
    expect(sourcesOf(csp, "img-src")).toContain("blob:");
  });
});
