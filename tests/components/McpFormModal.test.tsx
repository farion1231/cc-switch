import { render, screen, fireEvent, waitFor } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { beforeEach, describe, expect, it, vi } from "vitest";
import type { McpServer } from "@/types";
import McpFormModal from "@/components/mcp/McpFormModal";
import { APP_IDS_WITH } from "@/config/appSpecs";

const mocks = vi.hoisted(() => ({
  upsert: vi.fn(),
  updatePersonalMetadata: vi.fn(),
  toastError: vi.fn(),
  toastSuccess: vi.fn(),
}));

vi.mock("sonner", () => ({
  toast: { error: mocks.toastError, success: mocks.toastSuccess },
}));

vi.mock("@/config/mcpPresets", () => ({
  mcpPresets: [
    {
      id: "preset-stdio",
      name: "Preset Server",
      server: { type: "stdio", command: "preset-cmd", args: ["--x"] },
      homepage: "https://preset.dev",
    },
  ],
  getMcpPresetWithDescription: (preset: any) => ({
    ...preset,
    description: "Preset description",
    tags: ["preset"],
  }),
}));

vi.mock("@/hooks/useMcp", () => ({
  useUpsertMcpServer: () => ({ mutateAsync: mocks.upsert }),
  useUpdateMcpPersonalMetadata: () => ({
    mutateAsync: mocks.updatePersonalMetadata,
  }),
}));

const ALL_ON = Object.fromEntries(APP_IDS_WITH.mcp.map((app) => [app, true]));

function renderForm(
  props: Partial<React.ComponentProps<typeof McpFormModal>> = {},
) {
  const onSave = vi.fn();
  const onClose = vi.fn();
  render(
    <McpFormModal
      onSave={onSave}
      onClose={onClose}
      existingServers={{}}
      {...props}
    />,
  );
  return { onSave, onClose };
}

const el = (id: string) => document.getElementById(id) as HTMLInputElement;

const addButton = () => screen.getByRole("button", { name: "common.add" });

describe("McpFormModal (drawer)", () => {
  beforeEach(() => {
    mocks.updatePersonalMetadata.mockReset().mockResolvedValue(undefined);
    mocks.upsert.mockReset();
    mocks.upsert.mockResolvedValue(undefined);
  });

  it("fills the form from a template", async () => {
    renderForm();
    await userEvent.click(screen.getByRole("button", { name: "preset-stdio" }));
    expect(el("mcp-name")).toHaveValue("preset-stdio");
    expect(el("mcp-cmd")).toHaveValue("preset-cmd");
    expect(screen.getByLabelText("mcpPage.drawer.argAria")).toHaveValue("--x");
  });

  it("adds a stdio server with every visible app ticked by default", async () => {
    const { onSave } = renderForm();
    fireEvent.change(el("mcp-name"), {
      target: { value: "my-server" },
    });
    fireEvent.change(el("mcp-cmd"), {
      target: { value: "uvx" },
    });
    await userEvent.click(
      screen.getByRole("button", { name: "mcpPage.drawer.addArg" }),
    );
    fireEvent.change(screen.getByLabelText("mcpPage.drawer.argAria"), {
      target: { value: "mcp-server-fetch" },
    });
    await userEvent.click(addButton());

    await waitFor(() => expect(mocks.upsert).toHaveBeenCalledTimes(1));
    const entry = mocks.upsert.mock.calls[0][0] as McpServer;
    expect(entry).toMatchObject({
      id: "my-server",
      name: "my-server",
      server: { type: "stdio", command: "uvx", args: ["mcp-server-fetch"] },
    });
    expect(entry.apps).toMatchObject({ ...ALL_ON, openclaw: false });
    expect(onSave).toHaveBeenCalled();
  });

  it("shows field errors instead of saving when required fields are empty", async () => {
    renderForm();
    await userEvent.click(addButton());
    expect(
      screen.getByText("mcpPage.drawer.errors.nameRequired"),
    ).toBeInTheDocument();
    expect(
      screen.getByText("mcpPage.drawer.errors.commandRequired"),
    ).toBeInTheDocument();
    expect(mocks.upsert).not.toHaveBeenCalled();
    await waitFor(() => expect(document.activeElement).toBe(el("mcp-name")));
  });

  it("flags a duplicate name as soon as it is typed", () => {
    renderForm({
      existingServers: {
        fetch: {
          id: "fetch",
          name: "fetch",
          server: { command: "uvx" },
          apps: {} as McpServer["apps"],
        },
      },
    });
    fireEvent.change(el("mcp-name"), {
      target: { value: "fetch" },
    });
    expect(
      screen.getByText("mcpPage.drawer.errors.nameExists"),
    ).toBeInTheDocument();
  });

  it("recognizes a pasted mcpServers block and clears the paste box", () => {
    renderForm();
    const paste = screen.getByLabelText("mcpPage.drawer.paste");
    fireEvent.change(paste, {
      target: {
        value: JSON.stringify({
          mcpServers: {
            linear: {
              type: "http",
              url: "https://mcp.linear.app/mcp",
              headers: { Authorization: "Bearer secret" },
            },
          },
        }),
      },
    });
    expect(paste).toHaveValue("");
    expect(el("mcp-name")).toHaveValue("linear");
    expect(el("mcp-url")).toHaveValue("https://mcp.linear.app/mcp");
    // 请求头的值是密码框
    expect(screen.getByLabelText("mcpPage.drawer.kvValueAria")).toHaveAttribute(
      "type",
      "password",
    );
  });

  it("fills an HTTP draft from a single pasted address without saving", async () => {
    renderForm();
    const paste = screen.getByLabelText("mcpPage.drawer.paste");
    await userEvent.click(paste);
    await userEvent.paste("https://mcp.example.com/mcp");
    expect(paste).toHaveValue("");
    expect(el("mcp-url")).toHaveValue("https://mcp.example.com/mcp");
    expect(el("mcp-name")).toHaveValue("");
    expect(
      screen.getByText("mcpPage.drawer.pasteOneNoName"),
    ).toBeInTheDocument();
    expect(mocks.upsert).not.toHaveBeenCalled();

    await userEvent.type(el("mcp-name"), "example");
    await userEvent.click(addButton());
    await waitFor(() => expect(mocks.upsert).toHaveBeenCalledTimes(1));
    expect(mocks.upsert.mock.calls[0][0]).toMatchObject({
      id: "example",
      server: { type: "http", url: "https://mcp.example.com/mcp" },
    });
  });

  it("does not take over an address that is still being typed", async () => {
    renderForm();
    const paste = screen.getByLabelText("mcpPage.drawer.paste");
    await userEvent.type(paste, "https://mcp.example.com/mcp");
    expect(paste).toHaveValue("https://mcp.example.com/mcp");
    expect(el("mcp-url")).toBeNull();
  });

  it("adds only new servers from a batch paste and skips existing names", async () => {
    renderForm({
      existingServers: {
        figma: {
          id: "figma",
          name: "figma",
          server: { type: "http", url: "http://127.0.0.1:3845/mcp" },
          apps: { claude: true } as McpServer["apps"],
        },
      },
    });
    fireEvent.change(screen.getByLabelText("mcpPage.drawer.paste"), {
      target: {
        value: JSON.stringify({
          mcpServers: {
            linear: { type: "http", url: "https://mcp.linear.app/mcp" },
            figma: { type: "http", url: "http://127.0.0.1:3845/mcp" },
          },
        }),
      },
    });
    expect(screen.getByText("mcpPage.drawer.batchTitle")).toBeInTheDocument();
    await userEvent.click(
      screen.getByRole("button", { name: "mcpPage.drawer.addMany" }),
    );
    await waitFor(() => expect(mocks.upsert).toHaveBeenCalledTimes(1));
    expect(mocks.upsert.mock.calls[0][0]).toMatchObject({ id: "linear" });
  });

  it("retries only failed MCP imports after changing the target apps", async () => {
    const saved = new Map<string, McpServer>();
    mocks.upsert.mockImplementation(async (entry: McpServer) => {
      if (entry.apps.pi && entry.server.type === "sse") {
        throw new Error("Pi does not support SSE");
      }
      saved.set(entry.id, entry);
    });
    const { onSave } = renderForm({ visibleAppIds: ["claude", "pi"] });
    fireEvent.change(screen.getByLabelText("mcpPage.drawer.paste"), {
      target: {
        value: JSON.stringify({
          mcpServers: {
            docs: { command: "docs-server" },
            events: { type: "sse", url: "https://example.invalid/events" },
            later: { command: "later-server" },
          },
        }),
      },
    });

    const submit = () =>
      screen.getByRole("button", { name: "mcpPage.drawer.addMany" });
    await userEvent.click(screen.getByRole("checkbox", { name: "later" }));
    await userEvent.click(submit());
    expect(onSave).not.toHaveBeenCalled();
    expect(saved.get("docs")?.apps.pi).toBe(true);
    expect(
      screen.queryByRole("checkbox", { name: "docs" }),
    ).not.toBeInTheDocument();
    expect(screen.getByRole("checkbox", { name: "events" })).toBeChecked();
    expect(screen.getByRole("checkbox", { name: "later" })).not.toBeChecked();
    await userEvent.click(screen.getByRole("checkbox", { name: "Pi" }));
    await userEvent.click(submit());
    await waitFor(() => expect(onSave).toHaveBeenCalledTimes(1));
    expect({
      submitted: mocks.upsert.mock.calls.map(([entry]) => entry.id),
      docsEnabledForPi: saved.get("docs")?.apps.pi,
    }).toEqual({
      submitted: ["docs", "events", "events"],
      docsEnabledForPi: true,
    });
    expect(saved.get("events")?.apps).toMatchObject({
      claude: true,
      pi: false,
    });
  });

  it("keeps hidden apps' flags when overwriting an existing server from a batch", async () => {
    // Hermes 从侧栏隐藏了：覆盖 figma 时它在 Hermes 的开关要原样带回，不能被当成关掉
    renderForm({
      visibleAppIds: ["claude", "codex"],
      existingServers: {
        figma: {
          id: "figma",
          name: "figma",
          server: { type: "http", url: "http://127.0.0.1:3845/mcp" },
          apps: { claude: false, hermes: true } as McpServer["apps"],
        },
      },
    });
    fireEvent.change(screen.getByLabelText("mcpPage.drawer.paste"), {
      target: {
        value: JSON.stringify({
          mcpServers: {
            linear: { type: "http", url: "https://mcp.linear.app/mcp" },
            figma: { type: "http", url: "http://127.0.0.1:3845/v2" },
          },
        }),
      },
    });
    await userEvent.click(
      screen.getByRole("button", { name: "mcpPage.drawer.batchOverwrite" }),
    );
    await userEvent.click(
      screen.getByRole("button", { name: "mcpPage.drawer.addManyReplace" }),
    );
    await waitFor(() => expect(mocks.upsert).toHaveBeenCalledTimes(2));
    const figma = mocks.upsert.mock.calls
      .map((call) => call[0])
      .find((entry) => entry.id === "figma");
    expect(figma.apps).toMatchObject({
      claude: true,
      codex: true,
      hermes: true,
    });
  });

  it.each(["form", "JSON"])(
    "keeps empty arguments when saving from the %s tab",
    async (tab) => {
      const server: McpServer = {
        id: "example",
        name: "example",
        server: {
          type: "stdio",
          command: "node",
          args: ["server.js", "--label", "", "--mode", "read-only"],
        },
        apps: {} as McpServer["apps"],
      };
      renderForm({ editingId: "example", initialData: server });
      await userEvent.click(screen.getByRole("checkbox", { name: /Codex/ }));

      if (tab === "JSON") {
        await userEvent.click(screen.getByRole("button", { name: "JSON" }));
        fireEvent.change(screen.getByLabelText("mcpPage.drawer.jsonLabel"), {
          target: { value: JSON.stringify(server.server) },
        });
      }
      await userEvent.click(
        screen.getByRole("button", { name: "common.save" }),
      );

      await waitFor(() => expect(mocks.upsert).toHaveBeenCalledTimes(1));
      expect(mocks.upsert.mock.calls[0][0].server).toEqual(server.server);
    },
  );

  it("removes only the selected argument row, preserving other empty arguments", async () => {
    renderForm({
      editingId: "example",
      initialData: {
        id: "example",
        name: "example",
        server: { type: "stdio", command: "node", args: ["", "keep", ""] },
        apps: {} as McpServer["apps"],
      },
    });

    await userEvent.click(
      screen.getAllByRole("button", { name: "mcpPage.drawer.removeArg" })[0],
    );
    await userEvent.click(screen.getByRole("button", { name: "common.save" }));

    await waitFor(() => expect(mocks.upsert).toHaveBeenCalledTimes(1));
    expect(mocks.upsert.mock.calls[0][0].server.args).toEqual(["keep", ""]);
  });

  it("masks secrets in the JSON tab and keeps them on save", async () => {
    const server: McpServer = {
      id: "serena",
      name: "serena",
      server: {
        type: "stdio",
        command: "uvx",
        env: { TOKEN: "keep-me" },
        startup_timeout_ms: 30000,
      },
      apps: { claude: true, codex: false, hermes: true } as McpServer["apps"],
    };
    renderForm({ editingId: "serena", initialData: server });

    expect(el("mcp-name")).toHaveAttribute("readonly");
    await userEvent.click(screen.getByRole("button", { name: "JSON" }));
    const json = screen.getByLabelText("mcpPage.drawer.jsonLabel");
    expect((json as HTMLTextAreaElement).value).toContain("••••••••");
    expect((json as HTMLTextAreaElement).value).not.toContain("keep-me");

    fireEvent.change(json, {
      target: {
        value: (json as HTMLTextAreaElement).value.replace('"uvx"', '"npx"'),
      },
    });
    await userEvent.click(screen.getByRole("button", { name: "common.save" }));
    await waitFor(() => expect(mocks.upsert).toHaveBeenCalledTimes(1));
    expect(mocks.upsert.mock.calls[0][0]).toMatchObject({
      id: "serena",
      server: {
        type: "stdio",
        command: "npx",
        env: { TOKEN: "keep-me" },
        startup_timeout_ms: 30000,
      },
      apps: { claude: true, codex: false, hermes: true },
    });
  });

  it("keeps the form tab disabled while the JSON has a syntax error", async () => {
    renderForm({
      editingId: "x",
      initialData: {
        id: "x",
        name: "x",
        server: { type: "stdio", command: "uvx" },
        apps: {} as McpServer["apps"],
      },
    });
    await userEvent.click(screen.getByRole("button", { name: "JSON" }));
    fireEvent.change(screen.getByLabelText("mcpPage.drawer.jsonLabel"), {
      target: { value: "{ broken" },
    });
    expect(
      screen.getByRole("button", { name: "mcpPage.drawer.tabForm" }),
    ).toBeDisabled();
  });

  it.each([false, true])(
    "edits top-level notes and tags independently of the connection (clear=%s)",
    async (clear) => {
      renderForm({
        editingId: "x",
        initialData: {
          id: "x",
          name: "x",
          notes: "Old",
          tags: ["Docs", "old"],
          description: "Original",
          server: { type: "stdio", command: "uvx" },
          apps: {} as McpServer["apps"],
        },
      });
      await userEvent.click(screen.getByText("mcpPage.drawer.meta"));
      const notes = screen.getByLabelText("personalMetadata.notes");
      expect(notes).toHaveValue("Old");
      expect(el("mcp-meta-tags")).toHaveValue("Docs, old");
      fireEvent.change(notes, {
        target: { value: clear ? "  " : "  Local note  " },
      });
      fireEvent.change(el("mcp-meta-tags"), {
        target: { value: clear ? "，," : " Docs，docs , Docs, " },
      });
      await userEvent.click(
        screen.getByRole("button", { name: "common.save" }),
      );
      expect(mocks.updatePersonalMetadata).toHaveBeenCalledWith({
        id: "x",
        notes: clear ? null : "Local note",
        tags: clear ? [] : ["Docs", "docs"],
      });
      expect(mocks.upsert).not.toHaveBeenCalled();
    },
  );

  it("preserves legacy tags containing commas when only the note changes", async () => {
    const tags = ["Research, Development", "Docs"];
    const { onSave } = renderForm({
      editingId: "x",
      initialData: {
        id: "x",
        name: "Example",
        tags,
        server: { command: "uvx", env: { TOKEN: "keep" } },
        apps: { hermes: true } as McpServer["apps"],
      },
    });
    await userEvent.click(screen.getByText("mcpPage.drawer.meta"));
    fireEvent.change(el("mcp-meta-notes"), { target: { value: "Updated" } });
    await userEvent.click(screen.getByRole("button", { name: "JSON" }));
    await userEvent.click(screen.getByRole("button", { name: "common.save" }));
    expect(mocks.updatePersonalMetadata).toHaveBeenCalledWith({
      id: "x",
      notes: "Updated",
      tags,
    });
    expect(mocks.upsert).not.toHaveBeenCalled();
    expect(onSave).toHaveBeenCalledTimes(1);
  });

  it.each([
    ["mcp-cmd", "node", { server: { command: "node" } }],
    ["mcp-meta-desc", "New description", { description: "New description" }],
    ["mcp-meta-name", "New name", { name: "New name" }],
    ["mcp-meta-home", "https://home.dev", { homepage: "https://home.dev" }],
    ["mcp-meta-docs", "https://docs.dev", { docs: "https://docs.dev" }],
  ] as const)(
    "uses a full upsert when changing %s",
    async (field, value, expected) => {
      const tags = ["Research, Development", "Docs"];
      renderForm({
        editingId: "x",
        initialData: {
          id: "x",
          name: "x",
          tags,
          server: { type: "stdio", command: "uvx" },
          apps: {} as McpServer["apps"],
        },
      });
      await userEvent.click(screen.getByText("mcpPage.drawer.meta"));
      fireEvent.change(el(field), { target: { value } });
      fireEvent.change(el("mcp-meta-notes"), { target: { value: "Updated" } });
      await userEvent.click(
        screen.getByRole("button", { name: "common.save" }),
      );
      expect(mocks.upsert).toHaveBeenCalledTimes(1);
      const entry = mocks.upsert.mock.calls[0][0];
      expect(entry).toMatchObject({ ...expected, notes: "Updated", tags });
      expect(entry.server).not.toHaveProperty("notes");
      expect(entry.server).not.toHaveProperty("tags");
      expect(mocks.updatePersonalMetadata).not.toHaveBeenCalled();
    },
  );

  it("only lists visible apps but preserves hidden ones when editing", async () => {
    renderForm({
      editingId: "x",
      visibleAppIds: ["claude", "codex"],
      initialData: {
        id: "x",
        name: "x",
        server: { type: "stdio", command: "uvx" },
        apps: { claude: false, hermes: true } as McpServer["apps"],
      },
    });
    expect(screen.queryByText("Hermes")).not.toBeInTheDocument();
    await userEvent.click(
      screen.getByRole("checkbox", { name: /Claude Code/ }),
    );
    await userEvent.click(screen.getByRole("button", { name: "common.save" }));
    await waitFor(() => expect(mocks.upsert).toHaveBeenCalled());
    expect(mocks.updatePersonalMetadata).not.toHaveBeenCalled();
    expect(mocks.upsert.mock.calls[0][0].apps).toMatchObject({
      claude: true,
      hermes: true,
    });
  });

  it("warns when an SSE server is written to apps without SSE support", async () => {
    renderForm({
      editingId: "remote",
      visibleAppIds: ["claude", "codex", "pi"],
      initialData: {
        id: "remote",
        name: "remote",
        server: { type: "sse", url: "http://127.0.0.1:60002/sse" },
        apps: { claude: true, codex: true, pi: true } as McpServer["apps"],
      },
    });
    expect(
      screen.getByText("mcpPage.drawer.sseAsHttpTitle"),
    ).toBeInTheDocument();
    expect(
      screen.getByText("mcpPage.drawer.sseRejectedTitle"),
    ).toBeInTheDocument();

    await userEvent.click(screen.getByRole("checkbox", { name: /Codex/ }));
    expect(
      screen.queryByText("mcpPage.drawer.sseAsHttpTitle"),
    ).not.toBeInTheDocument();

    await userEvent.click(screen.getByRole("button", { name: "HTTP" }));
    expect(
      screen.queryByText("mcpPage.drawer.sseRejectedTitle"),
    ).not.toBeInTheDocument();
  });

  it("follows the JSON tab when checking for SSE", async () => {
    renderForm({ visibleAppIds: ["claude", "codex"] });
    expect(
      screen.queryByText("mcpPage.drawer.sseAsHttpTitle"),
    ).not.toBeInTheDocument();
    await userEvent.click(screen.getByRole("button", { name: "JSON" }));
    fireEvent.change(screen.getByLabelText("mcpPage.drawer.jsonLabel"), {
      target: { value: '{"type":"sse","url":"http://127.0.0.1:60002/sse"}' },
    });
    expect(
      screen.getByText("mcpPage.drawer.sseAsHttpTitle"),
    ).toBeInTheDocument();
  });

  it("warns when an HTTP server with dynamic auth fields is written to Antigravity", async () => {
    renderForm({
      editingId: "codex-remote",
      visibleAppIds: ["codex", "agy"],
      initialData: {
        id: "codex-remote",
        name: "codex-remote",
        server: {
          type: "http",
          url: "https://example.test/mcp",
          http_headers_helper: "/usr/local/bin/python3 /path/to/helper.py",
        },
        apps: { codex: true, agy: true } as McpServer["apps"],
      },
    });
    expect(
      screen.getByText("mcpPage.drawer.authIgnoredTitle"),
    ).toBeInTheDocument();

    await userEvent.click(
      screen.getByRole("checkbox", { name: /Antigravity/ }),
    );
    expect(
      screen.queryByText("mcpPage.drawer.authIgnoredTitle"),
    ).not.toBeInTheDocument();
  });

  it("follows the JSON tab when checking for auth fields Antigravity ignores", async () => {
    renderForm({ visibleAppIds: ["codex", "agy"] });
    expect(
      screen.queryByText("mcpPage.drawer.authIgnoredTitle"),
    ).not.toBeInTheDocument();
    await userEvent.click(screen.getByRole("button", { name: "JSON" }));
    fireEvent.change(screen.getByLabelText("mcpPage.drawer.jsonLabel"), {
      target: {
        value:
          '{"url":"https://example.test/mcp","bearer_token_env_var":"API_TOKEN"}',
      },
    });
    expect(
      screen.getByText("mcpPage.drawer.authIgnoredTitle"),
    ).toBeInTheDocument();

    fireEvent.change(screen.getByLabelText("mcpPage.drawer.jsonLabel"), {
      target: {
        value:
          '{"serverUrl":"https://example.test/mcp","headersHelper":"/usr/local/bin/helper"}',
      },
    });
    expect(
      screen.getByText("mcpPage.drawer.authIgnoredTitle"),
    ).toBeInTheDocument();

    fireEvent.change(screen.getByLabelText("mcpPage.drawer.jsonLabel"), {
      target: {
        value:
          '{"serverUrl":"https://developerknowledge.googleapis.com/mcp","authProviderType":"google_credentials"}',
      },
    });
    expect(
      screen.queryByText("mcpPage.drawer.authIgnoredTitle"),
    ).not.toBeInTheDocument();

    fireEvent.change(screen.getByLabelText("mcpPage.drawer.jsonLabel"), {
      target: {
        value:
          '{"serverUrl":"https://developerknowledge.googleapis.com/mcp","auth_provider_type":"google_credentials"}',
      },
    });
    expect(
      screen.getByText("mcpPage.drawer.authIgnoredTitle"),
    ).toBeInTheDocument();
  });

  it("reports a save failure and keeps the drawer open", async () => {
    mocks.upsert.mockRejectedValueOnce(new Error("disk full"));
    const { onSave } = renderForm();
    fireEvent.change(el("mcp-name"), {
      target: { value: "a" },
    });
    fireEvent.change(el("mcp-cmd"), {
      target: { value: "uvx" },
    });
    await userEvent.click(addButton());
    await waitFor(() => expect(mocks.toastError).toHaveBeenCalled());
    expect(onSave).not.toHaveBeenCalled();
    expect(addButton()).toBeEnabled();
  });
});
