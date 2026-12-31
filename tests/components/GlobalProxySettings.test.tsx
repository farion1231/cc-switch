import { render, screen, fireEvent, waitFor } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { describe, it, expect, vi, beforeEach } from "vitest";
import { GlobalProxySettings } from "@/components/settings/GlobalProxySettings";

vi.mock("react-i18next", () => ({
  useTranslation: () => ({ t: (key: string) => key }),
}));

const mutateAsyncMock = vi.fn();
const testMutateAsyncMock = vi.fn();
const scanMutateAsyncMock = vi.fn();

vi.mock("@/hooks/useGlobalProxy", () => ({
  useGlobalProxyUrl: () => ({
    data: "http://127.0.0.1:7890",
    isLoading: false,
  }),
  useSetGlobalProxyUrl: () => ({
    mutateAsync: mutateAsyncMock,
    isPending: false,
  }),
  useTestProxy: () => ({
    mutateAsync: testMutateAsyncMock,
    isPending: false,
  }),
  useScanProxies: () => ({
    mutateAsync: scanMutateAsyncMock,
    isPending: false,
  }),
}));

describe("GlobalProxySettings", () => {
  beforeEach(() => {
    mutateAsyncMock.mockReset();
    testMutateAsyncMock.mockReset();
    scanMutateAsyncMock.mockReset();
  });

  it("renders proxy URL input with saved value", async () => {
    render(<GlobalProxySettings />);

    const urlInput = screen.getByPlaceholderText(
      "http://127.0.0.1:7890 / socks5://127.0.0.1:1080",
    );
    // URL 对象会在末尾添加斜杠
    await waitFor(() => expect(urlInput).toHaveValue("http://127.0.0.1:7890/"));
  });

  it("saves proxy URL when save button is clicked", async () => {
    render(<GlobalProxySettings />);

    const urlInput = screen.getByPlaceholderText(
      "http://127.0.0.1:7890 / socks5://127.0.0.1:1080",
    );

    fireEvent.change(urlInput, { target: { value: "http://localhost:8080" } });

    const saveButton = screen.getByRole("button", { name: "common.save" });
    fireEvent.click(saveButton);

    await waitFor(() => expect(mutateAsyncMock).toHaveBeenCalled());
    // 没有用户名时，URL 不经过 URL 对象解析，所以没有尾部斜杠
    expect(mutateAsyncMock).toHaveBeenCalledWith("http://localhost:8080");
  });

  it("moves pasted credentials into the separate masked input", async () => {
    const user = userEvent.setup();
    render(<GlobalProxySettings />);
    const input = screen.getByPlaceholderText(
      "http://127.0.0.1:7890 / socks5://127.0.0.1:1080",
    );
    await waitFor(() => expect(input).toHaveValue("http://127.0.0.1:7890/"));
    await user.clear(input);
    await user.paste("http://demo:50%@localhost:7890");
    expect(input).toHaveValue("http://localhost:7890/");
    const password = screen.getByPlaceholderText(
      "settings.globalProxy.password",
    );
    expect(password).toHaveValue("50%");
    expect(password).toHaveAttribute("type", "password");
    fireEvent.click(screen.getByRole("button", { name: "common.save" }));
    expect(mutateAsyncMock).toHaveBeenCalledWith(
      "http://demo:50%25@localhost:7890/",
    );
  });

  it("preserves credentials when typing a proxy URL character by character", async () => {
    const user = userEvent.setup();
    render(<GlobalProxySettings />);
    const input = screen.getByPlaceholderText(
      "http://127.0.0.1:7890 / socks5://127.0.0.1:1080",
    );
    await waitFor(() => expect(input).toHaveValue("http://127.0.0.1:7890/"));
    await user.clear(input);
    await user.type(input, "http://user:secret@proxy.example.com:8080");
    expect(input).toHaveValue("http://user:secret@proxy.example.com:8080");

    await user.click(screen.getByRole("button", { name: "common.save" }));
    await waitFor(() =>
      expect(mutateAsyncMock).toHaveBeenCalledWith(
        "http://user:secret@proxy.example.com:8080/",
      ),
    );
    expect(input).toHaveValue("http://proxy.example.com:8080/");
    expect(
      screen.getByPlaceholderText("settings.globalProxy.username"),
    ).toHaveValue("user");
    expect(
      screen.getByPlaceholderText("settings.globalProxy.password"),
    ).toHaveValue("secret");
  });

  it("uses the newly typed credentials when Enter saves before blur", async () => {
    const user = userEvent.setup();
    render(<GlobalProxySettings />);
    const input = screen.getByPlaceholderText(
      "http://127.0.0.1:7890 / socks5://127.0.0.1:1080",
    );
    await user.clear(input);
    await user.paste("http://old:previous@localhost:7890");
    await user.clear(input);
    await user.type(input, "http://demo:50%@proxy.example.com:8080{Enter}");
    expect(mutateAsyncMock).toHaveBeenCalledWith(
      "http://demo:50%25@proxy.example.com:8080/",
    );
    expect(input).toHaveValue("http://proxy.example.com:8080/");
    expect(
      screen.getByPlaceholderText("settings.globalProxy.username"),
    ).toHaveValue("demo");
    expect(
      screen.getByPlaceholderText("settings.globalProxy.password"),
    ).toHaveValue("50%");
  });

  it("keeps existing credentials when blurring an address without a host", async () => {
    const user = userEvent.setup();
    render(<GlobalProxySettings />);
    const input = screen.getByPlaceholderText(
      "http://127.0.0.1:7890 / socks5://127.0.0.1:1080",
    );
    const username = screen.getByPlaceholderText(
      "settings.globalProxy.username",
    );
    const password = screen.getByPlaceholderText(
      "settings.globalProxy.password",
    );
    await waitFor(() => expect(input).toHaveValue("http://127.0.0.1:7890/"));
    await user.type(username, "alice");
    await user.type(password, "pw");
    await user.clear(input);
    await user.type(input, "http://user:secret@");
    fireEvent.blur(input);
    expect(input).toHaveValue("http://user:secret@");
    expect(username).toHaveValue("alice");
    expect(password).toHaveValue("pw");
  });

  it("preserves credentials when fixing a pasted address missing its scheme", async () => {
    const user = userEvent.setup();
    render(<GlobalProxySettings />);
    const input = screen.getByPlaceholderText(
      "http://127.0.0.1:7890 / socks5://127.0.0.1:1080",
    );
    await waitFor(() => expect(input).toHaveValue("http://127.0.0.1:7890/"));
    await user.clear(input);
    await user.paste("demo:secret@proxy.example.com:7890");
    expect(input).toHaveValue("proxy.example.com:7890");
    expect(
      screen.getByPlaceholderText("settings.globalProxy.username"),
    ).toHaveValue("demo");
    expect(
      screen.getByPlaceholderText("settings.globalProxy.password"),
    ).toHaveValue("secret");

    fireEvent.change(input, {
      target: { value: "http://proxy.example.com:7890" },
    });
    await user.click(screen.getByRole("button", { name: "common.save" }));
    await waitFor(() =>
      expect(mutateAsyncMock).toHaveBeenCalledWith(
        "http://demo:secret@proxy.example.com:7890/",
      ),
    );
  });

  it("clears proxy URL when clear button is clicked", async () => {
    render(<GlobalProxySettings />);

    const urlInput = screen.getByPlaceholderText(
      "http://127.0.0.1:7890 / socks5://127.0.0.1:1080",
    );

    // Wait for initial value to load
    await waitFor(() => expect(urlInput).toHaveValue("http://127.0.0.1:7890/"));

    // Click clear button
    const clearButton = screen.getByRole("button", {
      name: "settings.globalProxy.clear",
    });
    fireEvent.click(clearButton);

    expect(urlInput).toHaveValue("");
  });
});
