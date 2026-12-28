import { parse as parseToml } from "smol-toml";
import { describe, expect, it } from "vitest";
import { normalizeTomlText } from "@/utils/textNormalization";

describe("normalizeTomlText", () => {
  it("normalizes smart quotes used as string delimiters", () => {
    expect(normalizeTomlText("command = “npx”\nargs = [‘-y’]")).toBe(
      "command = \"npx\"\nargs = ['-y']",
    );
    expect(normalizeTomlText("[mcp_servers.＂demo＂]")).toBe(
      '[mcp_servers."demo"]',
    );
  });

  it("keeps smart quotes inside strings opened by ASCII quotes", () => {
    const input = [
      'a = "don’t"',
      'b = "say“hello”"',
      "c = 'don’t'",
      'd = """multi “line” ’text’"""',
      "e = '''it’s'''",
      'f = "escaped \\" then “x”"',
    ].join("\n");
    expect(normalizeTomlText(input)).toBe(input);
  });

  it("keeps quotes of the other family inside smart-quoted strings", () => {
    expect(normalizeTomlText("a = “don’t”")).toBe('a = "don’t"');
    expect(parseToml(normalizeTomlText("a = “don’t”")).a).toBe("don’t");
  });

  it("closes an ASCII-opened string with a smart quote when nothing else closes it", () => {
    // 编辑器逐字归一化后，输入法打出的左引号已是 ASCII，右引号仍是弯引号
    expect(normalizeTomlText('model = "gpt”\nx = 1')).toBe(
      'model = "gpt"\nx = 1',
    );
    expect(normalizeTomlText("name = 'abc’")).toBe("name = 'abc'");
  });

  it("repairs smart closers that are followed by more ASCII quotes on the line", () => {
    // 合法文档不会走到这里：只有严格结果解析失败时才把字符串里的弯引号当闭合符
    expect(normalizeTomlText('args = ["npx”, "-y"]')).toBe(
      'args = ["npx", "-y"]',
    );
    expect(normalizeTomlText('model = "gpt” # "example"')).toBe(
      'model = "gpt" # "example"',
    );
  });

  it("turns escaped smart double quotes into ASCII escapes", () => {
    const normalized = normalizeTomlText("args = [“say \\“hello\\””]");
    expect(normalized).toBe('args = ["say \\"hello\\""]');
    expect(parseToml(normalized).args).toEqual(['say "hello"']);
  });

  it("leaves comments untouched", () => {
    const input = "# “comment” it’s\nkey = “v” # don’t";
    expect(normalizeTomlText(input)).toBe(
      '# “comment” it’s\nkey = "v" # don’t',
    );
  });

  it("does not touch unterminated strings beyond their opening quote", () => {
    expect(normalizeTomlText("x = “abc")).toBe('x = "abc');
  });

  it("preserves valid TOML strings containing adjacent smart quotes", () => {
    const mcp = [
      "[mcp_servers.demo]",
      'command = "echo"',
      'args = ["“", "”"]',
    ].join("\n");
    expect(normalizeTomlText(mcp)).toBe(mcp);
    expect(
      (
        parseToml(normalizeTomlText(mcp)) as {
          mcp_servers: { demo: { args: string[] } };
        }
      ).mcp_servers.demo.args,
    ).toEqual(["“", "”"]);

    const single = [
      'sep = "“"',
      'pair = "“”"',
      'lead = "““hello””"',
      "quotes = ['‘', '’']",
    ].join("\n");
    expect(normalizeTomlText(single)).toBe(single);
    expect(parseToml(normalizeTomlText(single))).toEqual({
      sep: "“",
      pair: "“”",
      lead: "““hello””",
      quotes: ["‘", "’"],
    });
  });

  it("keeps adjacent smart quotes intact when normalizing smart delimiters elsewhere", () => {
    const doubleQuoteInput = [
      "command = “echo”",
      'args = ["“", "”"]',
      'pair = "“”"',
    ].join("\n");
    const doubleQuoteExpected = [
      'command = "echo"',
      'args = ["“", "”"]',
      'pair = "“”"',
    ].join("\n");

    const normalizedDouble = normalizeTomlText(doubleQuoteInput);
    expect(normalizedDouble).toBe(doubleQuoteExpected);
    expect(parseToml(normalizedDouble)).toEqual({
      command: "echo",
      args: ["“", "”"],
      pair: "“”",
    });

    const singleQuoteInput = "command = “echo”\nquotes = ['‘', '’']";
    const singleQuoteExpected = "command = \"echo\"\nquotes = ['‘', '’']";
    const normalizedSingle = normalizeTomlText(singleQuoteInput);
    expect(normalizedSingle).toBe(singleQuoteExpected);
    expect(parseToml(normalizedSingle)).toEqual({
      command: "echo",
      quotes: ["‘", "’"],
    });
  });

  it("still normalizes smart and mixed-IME triple-quoted multiline delimiters", () => {
    expect(normalizeTomlText("desc = “““multi\nline”””")).toBe(
      'desc = """multi\nline"""',
    );
    expect(normalizeTomlText('x = “""abc\nline”””')).toBe(
      'x = """abc\nline"""',
    );
    expect(normalizeTomlText('desc = ""“say “hi”\nsecond”””')).toBe(
      'desc = """say “hi”\nsecond"""',
    );
    expect(normalizeTomlText('x = "““say “hi”\ndef”””')).toBe(
      'x = """say “hi”\ndef"""',
    );
    const withCommentAndNextLine = 'x = "““abc\n#def”””\ny = "hello ” world"';
    const normalized = normalizeTomlText(withCommentAndNextLine);
    expect(normalized).toBe('x = """abc\n#def"""\ny = "hello ” world"');
    expect(parseToml(normalized)).toEqual({
      x: "abc\n#def",
      y: "hello ” world",
    });

    const withAsciiQuoteOnOpeningLine =
      'x = "““say "hi"\nsecond”””\na = "a” # hi"';
    const normalizedAscii = normalizeTomlText(withAsciiQuoteOnOpeningLine);
    expect(normalizedAscii).toBe('x = """say "hi"\nsecond"""\na = "a” # hi"');
    expect(parseToml(normalizedAscii)).toEqual({
      x: 'say "hi"\nsecond',
      a: "a” # hi",
    });

    const withAsciiAndSmartSibling =
      'x = "““say "hi"\nsecond”””\na = "say “hi”"';
    const normalizedSibling = normalizeTomlText(withAsciiAndSmartSibling);
    expect(normalizedSibling).toBe(
      'x = """say "hi"\nsecond"""\na = "say “hi”"',
    );
    expect(parseToml(normalizedSibling)).toEqual({
      x: 'say "hi"\nsecond',
      a: "say “hi”",
    });
  });
});
