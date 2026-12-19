import { createHash } from "node:crypto";
import { readFileSync, readdirSync } from "node:fs";
import path from "node:path";
import ts from "typescript";
import { describe, expect, it } from "vitest";

const root = path.resolve(__dirname, "../..");
const srcDir = path.join(root, "src");
const html = readFileSync(path.join(srcDir, "index.html"), "utf8");
const tauriConfig = JSON.parse(
  readFileSync(path.join(root, "src-tauri/tauri.conf.json"), "utf8"),
) as { app?: { security?: { csp?: string } } };

const inlineScripts = Array.from(
  html.matchAll(/<script\b([^>]*)>([\s\S]*?)<\/script>/gi),
)
  .filter((match) => match[2].trim().length > 0)
  .map((match) => ({ attributes: match[1], body: match[2] }));
const csp = tauriConfig.app?.security?.csp ?? "";
const scriptSrc =
  csp
    .split(";")
    .map((directive) => directive.trim())
    .find((directive) => directive.startsWith("script-src ")) ?? "";
const scriptTokens = scriptSrc.split(/\s+/).slice(1);
const configuredHashes = scriptTokens
  .filter((token) => /^'sha256-[A-Za-z0-9+/=]+'$/.test(token))
  .map((token) => token.slice(8, -1));
const sha256 = (text: string) =>
  createHash("sha256").update(text, "utf8").digest("base64");

const sourceFiles = readdirSync(srcDir, { recursive: true, encoding: "utf8" })
  .filter((file) => /\.tsx?$/.test(file))
  .map((file) => path.join(srcDir, file));

interface SinkFinding {
  file: string;
  line: number;
}

const htmlSinks: SinkFinding[] = [];
const forbiddenAst: string[] = [];

function dynamicCalleeName(node: ts.Expression): string | undefined {
  if (ts.isIdentifier(node)) return node.text;
  if (ts.isPropertyAccessExpression(node)) return node.name.text;
  if (
    ts.isElementAccessExpression(node) &&
    ts.isStringLiteralLike(node.argumentExpression)
  ) {
    return node.argumentExpression.text;
  }
  return undefined;
}

for (const file of sourceFiles) {
  const source = ts.createSourceFile(
    file,
    readFileSync(file, "utf8"),
    ts.ScriptTarget.Latest,
    true,
    file.endsWith(".tsx") ? ts.ScriptKind.TSX : ts.ScriptKind.TS,
  );
  const relative = path.relative(root, file);
  const lineOf = (node: ts.Node) =>
    source.getLineAndCharacterOfPosition(node.getStart(source)).line + 1;

  const visit = (node: ts.Node) => {
    if (
      ts.isJsxAttribute(node) &&
      node.name.getText(source) === "dangerouslySetInnerHTML"
    ) {
      htmlSinks.push({ file: relative, line: lineOf(node) });
    }

    if (ts.isJsxOpeningElement(node) || ts.isJsxSelfClosingElement(node)) {
      const tag = node.tagName.getText(source).toLowerCase();
      if (tag === "iframe" || tag === "webview") {
        forbiddenAst.push(`${relative}:${lineOf(node)} forbidden <${tag}>`);
      }
    }

    if (ts.isCallExpression(node)) {
      const name = dynamicCalleeName(node.expression);
      if (name === "eval" || name === "Function") {
        forbiddenAst.push(
          `${relative}:${lineOf(node)} forbidden ${name}() call`,
        );
      }
    }
    if (ts.isNewExpression(node)) {
      const name = dynamicCalleeName(node.expression);
      if (name === "Function") {
        forbiddenAst.push(
          `${relative}:${lineOf(node)} forbidden new Function()`,
        );
      }
    }

    ts.forEachChild(node, visit);
  };
  visit(source);
}

describe("renderer trust-boundary invariants", () => {
  it("pins exactly one inline theme script to the configured CSP hash", () => {
    expect(inlineScripts).toHaveLength(1);
    expect(inlineScripts[0].attributes).not.toMatch(/\bsrc\s*=/i);
    expect(configuredHashes).toEqual([sha256(inlineScripts[0].body)]);
  });

  it("keeps script-src restricted to bundled assets", () => {
    expect(scriptTokens).toContain("'self'");
    expect(scriptTokens).not.toContain("'unsafe-inline'");
    expect(scriptTokens).not.toContain("'unsafe-eval'");
    expect(scriptTokens.some((token) => /^(?:https?:)?\/\//i.test(token))).toBe(
      false,
    );
  });

  it("does not load remote scripts or stylesheets in index.html", () => {
    const remoteAssets = Array.from(
      html.matchAll(
        /<(?:script|link)\b[^>]*\b(?:src|href)\s*=\s*["']([^"']+)["']/gi,
      ),
    )
      .map((match) => match[1])
      .filter((url) => /^(?:https?:)?\/\//i.test(url));
    expect(remoteAssets).toEqual([]);
  });

  it("contains no eval, new Function, iframe or webview under src", () => {
    expect(forbiddenAst).toEqual([]);
  });

  it("keeps dangerouslySetInnerHTML confined to ProviderIcon", () => {
    expect(htmlSinks).toHaveLength(1);
    expect(htmlSinks[0].file).toBe(
      path.join("src", "components", "ProviderIcon.tsx"),
    );
  });
});
