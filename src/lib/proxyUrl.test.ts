import { describe, expect, it } from "vitest";
import {
  hasProxyCredentialsAndHost,
  isValidProxyUrl,
  joinProxyUrl,
  splitProxyUrl,
  withProviderProxy,
} from "./proxyUrl";

describe("isValidProxyUrl", () => {
  it("accepts supported schemes", () => {
    expect(isValidProxyUrl("http://127.0.0.1:7890")).toBe(true);
    expect(isValidProxyUrl("https://proxy.example.com")).toBe(true);
    expect(isValidProxyUrl("socks5://user:pass@127.0.0.1:1080")).toBe(true);
    expect(isValidProxyUrl(" socks5h://127.0.0.1:1080 ")).toBe(true);
  });

  it("rejects unsupported or malformed values", () => {
    expect(isValidProxyUrl("127.0.0.1:7890")).toBe(false);
    expect(isValidProxyUrl("ftp://127.0.0.1:21")).toBe(false);
    expect(isValidProxyUrl("socks4://127.0.0.1:1080")).toBe(false);
    expect(isValidProxyUrl("")).toBe(false);
  });
});

describe("splitProxyUrl / joinProxyUrl", () => {
  it("splits credentials without adding a root slash", () => {
    expect(splitProxyUrl("http://user:p%40ss@127.0.0.1:7890")).toEqual({
      baseUrl: "http://127.0.0.1:7890",
      username: "user",
      password: "p@ss",
    });
    expect(splitProxyUrl("")).toEqual({
      baseUrl: "",
      username: "",
      password: "",
    });
  });

  it("joins credentials back without adding a root slash", () => {
    expect(joinProxyUrl("socks5://127.0.0.1:1080", "user", "p@ss")).toBe(
      "socks5://user:p%40ss@127.0.0.1:1080",
    );
    expect(joinProxyUrl("http://127.0.0.1:7890", "", "")).toBe(
      "http://127.0.0.1:7890",
    );
    expect(joinProxyUrl("", "user", "pass")).toBe("");
  });

  it("treats percent escapes in the two credential fields as literal input", () => {
    const baseUrl = "socks5h://proxy.example.com:8080";
    const username = "user%40name";
    const password = "a@b:50%";
    expect(splitProxyUrl(joinProxyUrl(baseUrl, username, password))).toEqual({
      baseUrl,
      username,
      password,
    });
  });

  it.each([
    [
      "http://demo:p%40ss50%@proxy.example.com",
      {
        baseUrl: "http://proxy.example.com",
        username: "demo",
        password: "p@ss50%",
      },
    ],
    [
      "http://demo:%FF@proxy.example.com",
      {
        baseUrl: "http://proxy.example.com",
        username: "demo",
        password: "%FF",
      },
    ],
    [
      "demo:secret@proxy.example.com:7890",
      {
        baseUrl: "proxy.example.com:7890",
        username: "demo",
        password: "secret",
      },
    ],
    [
      "http://demo:secret@proxy.example.com:bad",
      {
        baseUrl: "http://proxy.example.com:bad",
        username: "demo",
        password: "secret",
      },
    ],
    [
      "http://demo:p:a@ss@proxy.example.com:bad",
      {
        baseUrl: "http://proxy.example.com:bad",
        username: "demo",
        password: "p:a@ss",
      },
    ],
  ])(
    "moves credentials out of the address even for malformed input %s",
    (url, expected) => {
      expect(splitProxyUrl(url)).toEqual(expected);
    },
  );

  it.each(["/path@tag", "?route=user@host", "#user@host"])(
    "ignores @ in %s when the proxy port is invalid",
    (suffix) => {
      const baseUrl = "http://proxy.example.com:bad" + suffix;
      expect(
        splitProxyUrl("http://demo:p%40ss@proxy.example.com:bad" + suffix),
      ).toEqual({
        baseUrl,
        username: "demo",
        password: "p@ss",
      });
      expect(splitProxyUrl(baseUrl)).toEqual({
        baseUrl,
        username: "",
        password: "",
      });
    },
  );

  it("keeps the scheme separator intact when fallback leaves no host", () => {
    expect(splitProxyUrl("http://demo:secret@").baseUrl).toBe("http://");
  });

  it("round-trips", () => {
    const url = "http://user:secret@proxy.example.com:8080";
    const { baseUrl, username, password } = splitProxyUrl(url);
    expect(joinProxyUrl(baseUrl, username, password)).toBe(url);
  });
});

describe("hasProxyCredentialsAndHost", () => {
  it.each([
    ["http://user:secret@proxy.example.com:8080", true],
    ["http://user:secret@[::1]:8080", true],
    ["demo:secret@proxy.example.com:7890", true],
    ["http://demo:secret@proxy.example.com:bad", true],
    ["http://user:secret@", false],
    ["http://user:secret@   ", false],
    ["http://user:secret@:8080", false],
    ["http://user:secret@/", false],
    ["http://user:secret@[", false],
    ["http://user:pa@ss@", false],
    ["http://proxy.example.com/foo@bar", false],
    ["http://127.0.0.1:7890", false],
  ])("%s -> %s", (url, expected) => {
    expect(hasProxyCredentialsAndHost(url)).toBe(expected);
  });
});

describe("withProviderProxy", () => {
  it("sets a trimmed proxy and keeps other meta fields", () => {
    expect(
      withProviderProxy({ isPartner: true }, " http://127.0.0.1:7890 "),
    ).toEqual({ isPartner: true, proxyUrl: "http://127.0.0.1:7890" });
  });

  it("removes a cleared proxy", () => {
    expect(
      withProviderProxy(
        { isPartner: true, proxyUrl: "http://127.0.0.1:7890" },
        "  ",
      ),
    ).toEqual({ isPartner: true });
  });

  it("leaves missing meta alone when there is no proxy", () => {
    expect(withProviderProxy(undefined, "")).toBeUndefined();
  });
});
