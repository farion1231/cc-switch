import { describe, expect, it, vi } from "vitest";
import { testProxyUrl } from "./globalProxy";

const invoke = vi.hoisted(() => vi.fn());
vi.mock("@tauri-apps/api/core", () => ({ invoke }));

describe("testProxyUrl", () => {
  const url = "socks5://127.0.0.1:7890";

  it("sends the proxy URL to Tauri and returns the measured latency", async () => {
    const result = { success: true, latencyMs: 42, error: null };
    invoke.mockResolvedValueOnce(result);

    await expect(testProxyUrl(url)).resolves.toEqual(result);
    expect(invoke).toHaveBeenCalledWith("test_proxy_url", { url });
  });

  it("returns a failed connection as a result rather than an exception", async () => {
    const result = {
      success: false,
      latencyMs: 12,
      error: "Connection refused",
    };
    invoke.mockResolvedValueOnce(result);

    await expect(testProxyUrl(url)).resolves.toEqual(result);
  });

  it("wraps a Tauri string rejection in an Error with the original message", async () => {
    const message = "Invalid proxy URL: relative URL without a base";
    invoke.mockRejectedValueOnce(message);

    const request = testProxyUrl("127.0.0.1:7890");
    await expect(request).rejects.toBeInstanceOf(Error);
    await expect(request).rejects.toMatchObject({ message });
  });

  it("preserves an existing Error without wrapping it again", async () => {
    const error = new Error("Proxy test failed");
    invoke.mockRejectedValueOnce(error);

    await expect(testProxyUrl(url)).rejects.toBe(error);
  });
});
