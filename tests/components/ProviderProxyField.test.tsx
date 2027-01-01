import { fireEvent, render, screen } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { useState } from "react";
import { useForm } from "react-hook-form";
import { describe, expect, it, vi, beforeEach } from "vitest";
import { Form } from "@/components/ui/form";
import { ProviderProxyField } from "@/components/providers/forms/ProviderProxyField";

const globalProxy = vi.hoisted(() => ({ url: null as string | null }));

vi.mock("@/hooks/useGlobalProxy", () => ({
  useGlobalProxyUrl: () => ({ data: globalProxy.url }),
  useTestProxy: () => ({ mutate: vi.fn(), isPending: false }),
}));

function Harness({
  initial,
  onChange = vi.fn(),
}: {
  initial: string;
  onChange?: (value: string) => void;
}) {
  const form = useForm();
  const [value, setValue] = useState(initial);
  return (
    <Form {...form}>
      <ProviderProxyField
        id="proxy"
        value={value}
        onChange={(next) => {
          setValue(next);
          onChange(next);
        }}
      />
    </Form>
  );
}

const urlInput = () =>
  screen.getByPlaceholderText(
    "http://127.0.0.1:7890 / socks5://127.0.0.1:1080",
  );
const usernameInput = () =>
  screen.getByLabelText(/settings\.globalProxy\.username|用户名/);
const passwordInput = () =>
  screen.getByLabelText(/settings\.globalProxy\.password|密码/);
const globalNotice = /providerForm\.proxyUrlGlobalEnabled|已启用全局代理/;

describe("ProviderProxyField", () => {
  beforeEach(() => {
    globalProxy.url = null;
  });

  it("splits a stored URL into address, username and password", () => {
    render(<Harness initial="http://user:secret@127.0.0.1:7890" />);
    expect(urlInput()).toBeEnabled();
    expect(urlInput()).toHaveValue("http://127.0.0.1:7890");
    expect(usernameInput()).toHaveValue("user");
    expect(passwordInput()).toHaveValue("secret");
    expect(screen.queryByText(globalNotice)).toBeNull();
  });

  it("merges username and password into the saved URL", () => {
    const onChange = vi.fn();
    render(<Harness initial="" onChange={onChange} />);
    fireEvent.change(urlInput(), {
      target: { value: "socks5://127.0.0.1:1080" },
    });
    fireEvent.change(usernameInput(), { target: { value: "user" } });
    fireEvent.change(passwordInput(), { target: { value: "p@ss" } });
    expect(onChange).toHaveBeenLastCalledWith(
      "socks5://user:p%40ss@127.0.0.1:1080",
    );
  });

  it("is disabled and shows the global proxy while it is on", () => {
    globalProxy.url = "http://gu:gp@127.0.0.1:7890";
    render(<Harness initial="socks5://10.0.0.2:1080" />);
    expect(urlInput()).toBeDisabled();
    expect(urlInput()).toHaveValue("http://127.0.0.1:7890");
    expect(usernameInput()).toBeDisabled();
    expect(usernameInput()).toHaveValue("gu");
    expect(passwordInput()).toBeDisabled();
    expect(passwordInput()).toHaveAttribute("type", "password");
    expect(screen.getByText(globalNotice)).toBeInTheDocument();
  });

  it("flags an unsupported scheme", () => {
    render(<Harness initial="ftp://127.0.0.1:21" />);
    expect(urlInput()).toHaveAttribute("aria-invalid", "true");
  });

  it.each([
    ["50%", "50%25"],
    ["p%40ss", "p%2540ss"],
  ])(
    "round-trips the literal password %s without exposing it in the address",
    (password, encoded) => {
      const onChange = vi.fn();
      const { unmount } = render(
        <Harness initial="http://127.0.0.1:7890" onChange={onChange} />,
      );
      fireEvent.change(usernameInput(), { target: { value: "demo" } });
      fireEvent.change(passwordInput(), { target: { value: password } });
      const saved = onChange.mock.calls.at(-1)![0];
      expect(saved).toBe(`http://demo:${encoded}@127.0.0.1:7890`);
      unmount();
      render(<Harness initial={saved} />);
      expect(urlInput()).toHaveValue("http://127.0.0.1:7890");
      expect(passwordInput()).toHaveValue(password);
      expect(passwordInput()).toHaveAttribute("type", "password");
    },
  );

  it("splits pasted credentials and keeps them when editing the address", async () => {
    const user = userEvent.setup();
    const onChange = vi.fn();
    render(<Harness initial="" onChange={onChange} />);
    await user.click(urlInput());
    await user.paste("http://demo:p%40ss@127.0.0.1:7890");
    expect(urlInput()).toHaveValue("http://127.0.0.1:7890");
    expect(usernameInput()).toHaveValue("demo");
    expect(passwordInput()).toHaveValue("p@ss");
    fireEvent.change(urlInput(), {
      target: { value: "http://127.0.0.1:7891" },
    });
    expect(onChange).toHaveBeenLastCalledWith(
      "http://demo:p%40ss@127.0.0.1:7891",
    );
  });

  it("preserves credentials when typing a proxy URL character by character", async () => {
    const user = userEvent.setup();
    const onChange = vi.fn();
    render(<Harness initial="" onChange={onChange} />);
    await user.type(urlInput(), "http://user:secret@proxy.example.com:8080");
    expect(urlInput()).toHaveValue("http://user:secret@proxy.example.com:8080");
    expect(onChange).toHaveBeenLastCalledWith(
      "http://user:secret@proxy.example.com:8080",
    );

    fireEvent.blur(urlInput());
    expect(urlInput()).toHaveValue("http://proxy.example.com:8080");
    expect(usernameInput()).toHaveValue("user");
    expect(passwordInput()).toHaveValue("secret");
    expect(onChange).toHaveBeenLastCalledWith(
      "http://user:secret@proxy.example.com:8080",
    );
  });

  it("emits newly typed credentials even before the address loses focus", async () => {
    const user = userEvent.setup();
    const onChange = vi.fn();
    render(
      <Harness
        initial="http://old:previous@localhost:7890"
        onChange={onChange}
      />,
    );
    await user.clear(urlInput());
    const next = "http://demo:secret@proxy.example.com:8080";
    await user.type(urlInput(), next);
    expect(onChange).toHaveBeenLastCalledWith(next);
    await user.tab();
    expect(onChange).toHaveBeenLastCalledWith(next);
    expect(usernameInput()).toHaveValue("demo");
    expect(passwordInput()).toHaveValue("secret");
  });

  it("keeps existing credentials when blurring an address without a host", async () => {
    const user = userEvent.setup();
    const onChange = vi.fn();
    render(
      <Harness initial="http://alice:pw@127.0.0.1:7890" onChange={onChange} />,
    );
    await user.clear(urlInput());
    await user.type(urlInput(), "http://user:secret@");
    fireEvent.blur(urlInput());
    expect(urlInput()).toHaveValue("http://user:secret@");
    expect(onChange).toHaveBeenLastCalledWith("http://user:secret@");
    expect(usernameInput()).toHaveValue("alice");
    expect(passwordInput()).toHaveValue("pw");
  });

  it("preserves credentials when fixing a pasted address missing its scheme", async () => {
    const user = userEvent.setup();
    const onChange = vi.fn();
    render(<Harness initial="" onChange={onChange} />);
    await user.click(urlInput());
    await user.paste("demo:secret@proxy.example.com:7890");
    expect(urlInput()).toHaveValue("proxy.example.com:7890");
    expect(usernameInput()).toHaveValue("demo");
    expect(passwordInput()).toHaveValue("secret");
    expect(passwordInput()).toHaveAttribute("type", "password");

    fireEvent.change(urlInput(), {
      target: { value: "http://proxy.example.com:7890" },
    });
    expect(onChange).toHaveBeenLastCalledWith(
      "http://demo:secret@proxy.example.com:7890",
    );
  });

  it("preserves credentials when fixing an invalid port after blur", async () => {
    const user = userEvent.setup();
    const onChange = vi.fn();
    render(<Harness initial="" onChange={onChange} />);
    await user.type(urlInput(), "http://demo:secret@proxy.example.com:bad");
    fireEvent.blur(urlInput());
    expect(urlInput()).toHaveValue("http://proxy.example.com:bad");
    expect(usernameInput()).toHaveValue("demo");
    expect(passwordInput()).toHaveValue("secret");
    expect(passwordInput()).toHaveAttribute("type", "password");

    fireEvent.change(urlInput(), {
      target: { value: "http://proxy.example.com:8080" },
    });
    expect(onChange).toHaveBeenLastCalledWith(
      "http://demo:secret@proxy.example.com:8080",
    );
  });

  it("masks a legacy global password containing a bare percent", () => {
    globalProxy.url = "http://demo:50%@127.0.0.1:7890";
    render(<Harness initial="" />);
    expect(urlInput()).toBeDisabled();
    expect(urlInput()).toHaveValue("http://127.0.0.1:7890");
    expect(passwordInput()).toHaveValue("50%");
    expect(passwordInput()).toHaveAttribute("type", "password");
  });
});
