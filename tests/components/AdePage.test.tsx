import React from "react";
import {
  act,
  fireEvent,
  render,
  screen,
  waitFor,
} from "@testing-library/react";
import { beforeEach, describe, expect, it, vi } from "vitest";
import { AdePage } from "@/components/ade/AdePage";
import type {
  AdeAvailableApp,
  AdeMessage,
  AdePersona,
  AdeStreamEvent,
  AdeTeamMember,
  AdeThread,
  AdeThreadSummary,
} from "@/types/ade";

import { toast } from "@/lib/toast";

const invokeMock = vi.fn();
const listenHandlers = new Map<
  string,
  Set<(event: { payload: AdeStreamEvent }) => void>
>();

const emitStream = (payload: AdeStreamEvent) => {
  for (const handler of listenHandlers.get("ade:stream") ?? []) {
    handler({ payload });
  }
};

vi.mock("@tauri-apps/api/core", () => ({
  invoke: (...args: unknown[]) => invokeMock(...args),
}));

vi.mock("@tauri-apps/api/event", () => ({
  listen: vi.fn(
    async (
      eventName: string,
      handler: (event: { payload: AdeStreamEvent }) => void,
    ) => {
      let set = listenHandlers.get(eventName);
      if (!set) {
        set = new Set();
        listenHandlers.set(eventName, set);
      }
      set.add(handler);
      return () => {
        set?.delete(handler);
      };
    },
  ),
}));

vi.mock("react-i18next", () => ({
  useTranslation: () => ({
    t: (key: string, params?: Record<string, unknown>) => {
      if (!params) return key;
      return `${key}:${JSON.stringify(params)}`;
    },
    i18n: { language: "zh" },
  }),
}));

vi.mock("@/lib/toast", () => ({
  toast: {
    success: vi.fn(),
    error: vi.fn(),
    info: vi.fn(),
    warning: vi.fn(),
  },
}));

const sampleApps: AdeAvailableApp[] = [
  {
    appId: "agy",
    displayName: "Antigravity",
    cliTool: "agy",
    installed: true,
    activeMode: "direct",
    activeProviderId: null,
    providers: [
      {
        id: "__active__",
        name: "",
        isCurrent: true,
        isolatedSupported: true,
      },
    ],
  },
  {
    appId: "codex",
    displayName: "Codex",
    cliTool: "codex",
    installed: true,
    activeMode: "direct",
    activeProviderId: "p1",
    providers: [
      {
        id: "__active__",
        name: "",
        isCurrent: true,
        isolatedSupported: true,
      },
      {
        id: "p1",
        name: "OpenAI Relay",
        isCurrent: true,
        isolatedSupported: true,
      },
      {
        id: "p2",
        name: "DeepSeek Relay",
        isCurrent: false,
        isolatedSupported: true,
      },
    ],
  },
  {
    appId: "grokbuild",
    displayName: "Grok Build",
    cliTool: "grok",
    installed: true,
    activeMode: "direct",
    activeProviderId: "g1",
    providers: [
      {
        id: "__active__",
        name: "",
        isCurrent: true,
        isolatedSupported: true,
      },
    ],
  },
];

describe("AdePage", () => {
  let thread: AdeThread;
  let personas: AdePersona[];

  beforeEach(() => {
    invokeMock.mockReset();
    listenHandlers.clear();
    personas = [];

    thread = {
      id: "t-1",
      title: "New Teamwork",
      workspaceDir: null,
      worktreeIsolation: false,
      skipPermissions: true,
      members: [],
      messages: [],
      createdAt: Date.now(),
      updatedAt: Date.now(),
    };

    invokeMock.mockImplementation(
      async (cmd: string, args?: Record<string, unknown>) => {
        switch (cmd) {
          case "ade_get_available_agents":
            return sampleApps;
          case "ade_list_threads":
            return [
              {
                id: thread.id,
                title: thread.title,
                workspaceDir: thread.workspaceDir,
                worktreeIsolation: thread.worktreeIsolation,
                members: thread.members,
                updatedAt: thread.updatedAt,
                messageCount: thread.messages.length,
              } satisfies AdeThreadSummary,
            ];
          case "ade_get_thread":
            return thread;
          case "ade_create_thread":
            thread = {
              ...thread,
              members: (args?.members as AdeTeamMember[]) ?? [],
              messages: [],
            };
            return thread;
          case "ade_update_thread": {
            const patch = (args?.patch as Record<string, unknown>) ?? {};
            const nextMessages = patch.clearMessages
              ? []
              : patch.appendSystemMessage
                ? [
                    ...thread.messages,
                    {
                      id: `sys-${thread.messages.length + 1}`,
                      roundId: "sys",
                      role: "system" as const,
                      content: String(patch.appendSystemMessage),
                      createdAt: Date.now(),
                      status: "completed" as const,
                      logs: [],
                    },
                  ]
                : thread.messages;
            const {
              clearMessages: _c,
              appendSystemMessage: _s,
              ...rest
            } = patch;
            thread = {
              ...thread,
              ...rest,
              members: patch.clearMessages
                ? []
                : ((rest.members as AdeTeamMember[] | undefined) ??
                  thread.members),
              messages: nextMessages,
            } as AdeThread;
            return thread;
          }
          case "ade_list_personas":
            return personas;
          case "ade_save_persona": {
            const saved: AdePersona = {
              id:
                (args?.id as string | null) ?? `persona-${personas.length + 1}`,
              name: String(args?.name ?? ""),
              content: String(args?.content ?? ""),
              updatedAt: Date.now(),
            };
            personas = [saved, ...personas.filter((p) => p.id !== saved.id)];
            return saved;
          }
          case "ade_delete_persona":
            personas = personas.filter((p) => p.id !== args?.id);
            return true;
          case "pick_directory":
            return "D:\\Projects\\repo-alpha";
          case "ade_inspect_workspace":
            return {
              isGitRepo: true,
              repoRoot: String(args?.path ?? ""),
              currentBranch: "main",
              hasCommits: true,
              error: null,
            };
          case "ade_list_branches":
            return [
              { name: "main", isCurrent: true },
              { name: "develop", isCurrent: false },
            ];
          case "ade_switch_branch":
            return {
              isGitRepo: true,
              repoRoot: String(args?.path ?? ""),
              currentBranch: String(args?.branch ?? "main"),
              hasCommits: true,
              error: null,
            };
          case "ade_send_message": {
            const msg: AdeMessage = {
              id: `u-${thread.messages.length + 1}`,
              roundId: "r-1",
              role: "user",
              content: String(args?.content ?? ""),
              createdAt: Date.now(),
              status: "completed",
              logs: [],
            };
            thread = { ...thread, messages: [...thread.messages, msg] };
            return msg;
          }
          case "ade_cancel_process":
            return true;
          case "ade_list_processes":
            return [];
          default:
            return null;
        }
      },
    );
  });

  it("starts with no default members, supports @ temp call & multi-provider quick-add, slash commands, and per-process stop", async () => {
    invokeMock.mockImplementationOnce(async () => sampleApps);
    invokeMock.mockImplementationOnce(async () => []);

    render(<AdePage onOpenApps={vi.fn()} onOpenApp={vi.fn()} />);

    // 1. No default members pre-assigned.
    await waitFor(() => {
      expect(invokeMock).toHaveBeenCalledWith(
        "ade_create_thread",
        expect.objectContaining({
          members: [],
        }),
      );
    });
    expect(screen.getByText("ade.emptyMinimalHint")).toBeInTheDocument();

    // 2. Typing '@' opens picker with multiple providers for the same client (codex).
    const textarea = screen.getByRole("textbox") as HTMLTextAreaElement;
    fireEvent.change(textarea, {
      target: { value: "@codex", selectionStart: 6 },
    });

    expect(
      await screen.findByRole("listbox", { name: "ade.atMenuLabel" }),
    ).toBeInTheDocument();

    // Temporarily invoke Codex (OpenAI Relay) without modifying permanent team.
    fireEvent.mouseDown(screen.getByText("OpenAI Relay"));
    expect(textarea.value).toContain("@Codex (OpenAI Relay) ");
    expect(screen.getByText("ade.tempBadge")).toBeInTheDocument();

    fireEvent.change(textarea, {
      target: {
        value: `${textarea.value}check auth`,
        selectionStart: textarea.value.length + 10,
      },
    });
    fireEvent.click(screen.getByRole("button", { name: "ade.send" }));

    await waitFor(() => {
      expect(invokeMock).toHaveBeenCalledWith(
        "ade_send_message",
        expect.objectContaining({
          threadId: "t-1",
          adHocMembers: [
            expect.objectContaining({
              appId: "codex",
              providerId: "p1",
              isTemp: true,
            }),
          ],
        }),
      );
    });

    // Quick-add two Codex instances with different providers to permanent team.
    fireEvent.change(textarea, {
      target: { value: "@DeepSeek", selectionStart: 9 },
    });
    const addButtons = await screen.findAllByRole("button", {
      name: "ade.addToTeamShort",
    });
    fireEvent.mouseDown(addButtons[0]);

    await waitFor(() => {
      expect(thread.members).toHaveLength(1);
      expect(thread.members[0]).toMatchObject({
        appId: "codex",
        providerId: "p2",
        isTemp: false,
      });
    });

    fireEvent.change(textarea, {
      target: { value: "@OpenAI", selectionStart: 7 },
    });
    const addButtons2 = await screen.findAllByRole("button", {
      name: "ade.addToTeamShort",
    });
    fireEvent.mouseDown(addButtons2[0]);

    await waitFor(() => {
      expect(thread.members).toHaveLength(2);
      expect(thread.members[0]).toMatchObject({
        appId: "codex",
        providerId: "p2",
        isLead: true,
      });
      expect(thread.members[1]).toMatchObject({
        appId: "codex",
        providerId: "p1",
        isLead: false,
      });
    });

    // Top-right Team button visibly displays the designated Lead model.
    const initialLeadBadge = document.querySelector("[data-team-lead]");
    expect(initialLeadBadge).toHaveTextContent(thread.members[0].name);

    // Switching Lead via /lead immediately updates the top-right Team button.
    fireEvent.change(textarea, {
      target: { value: `/lead ${thread.members[1].name}` },
    });
    fireEvent.click(screen.getByRole("button", { name: "ade.send" }));
    await waitFor(() => {
      expect(thread.members[1].isLead).toBe(true);
      expect(thread.members[0].isLead).toBe(false);
      expect(document.querySelector("[data-team-lead]")).toHaveTextContent(
        thread.members[1].name,
      );
    });

    // Permanent team members must NOT be rendered inside the composer or empty state.
    expect(
      screen.queryByRole("button", { name: "@Codex (DeepSeek Relay)" }),
    ).not.toBeInTheDocument();
    expect(
      screen.queryByRole("button", { name: "@Codex (OpenAI Relay)" }),
    ).not.toBeInTheDocument();

    // Mode switcher and static roles are removed; team collaborates via @ + default parallel + agent.md.
    expect(
      screen.queryByRole("group", { name: "ade.modeLabel" }),
    ).not.toBeInTheDocument();

    // 3. Slash commands: /help, /clear.
    fireEvent.change(textarea, { target: { value: "/help" } });
    fireEvent.click(screen.getByRole("button", { name: "ade.send" }));
    await waitFor(() => {
      expect(screen.getByText(/ade\.slash\.helpTitle/)).toBeInTheDocument();
    });

    fireEvent.change(textarea, { target: { value: "/clear" } });
    fireEvent.click(screen.getByRole("button", { name: "ade.send" }));
    await waitFor(() => {
      expect(thread.messages).toHaveLength(0);
      expect(thread.members).toHaveLength(0);
    });

    // 4. Two concurrent processes of the same client display distinct PIDs,
    //    app icon + bottom-right provider badge, and stop independently.
    expect(listenHandlers.get("ade:stream")?.size).toBe(1);

    await act(async () => {
      emitStream({
        threadId: "t-1",
        roundId: "r-2",
        kind: "message_created",
        message: {
          id: "a-1",
          roundId: "r-2",
          role: "agent",
          content: "Running OpenAI",
          createdAt: Date.now(),
          memberId: "m-openai",
          memberName: "Codex (OpenAI Relay)",
          appId: "codex",
          providerId: "p1",
          providerName: "OpenAI Relay",
          phase: "worker",
          assignedTask: "Implement auth middleware",
          status: "streaming",
          logs: [],
        },
      });
      emitStream({
        threadId: "t-1",
        roundId: "r-2",
        kind: "message_created",
        message: {
          id: "a-2",
          roundId: "r-2",
          role: "agent",
          content: "Running DeepSeek",
          createdAt: Date.now(),
          memberId: "m-deepseek",
          memberName: "Codex (DeepSeek Relay)",
          appId: "codex",
          providerId: "p2",
          providerName: "DeepSeek Relay",
          status: "streaming",
          logs: [],
        },
      });
      emitStream({
        threadId: "t-1",
        roundId: "r-2",
        kind: "message_created",
        message: {
          id: "a-3",
          roundId: "r-2",
          role: "agent",
          content: "Grok single provider",
          createdAt: Date.now(),
          memberId: "m-grok",
          memberName: "Grok Build",
          appId: "grokbuild",
          providerId: "__active__",
          providerName: "Active",
          status: "completed",
          logs: [],
        },
      });
      emitStream({
        threadId: "t-1",
        roundId: "r-2",
        kind: "process_started",
        messageId: "a-1",
        processId: "proc-101",
        pid: 4101,
      });
      emitStream({
        threadId: "t-1",
        roundId: "r-2",
        kind: "process_started",
        messageId: "a-2",
        processId: "proc-202",
        pid: 4202,
      });
    });

    // Same-app different-provider messages carry corner badges; single-provider app does not.
    const codexAvatars = document.querySelectorAll('[data-ade-avatar="codex"]');
    expect(codexAvatars).toHaveLength(2);
    expect(
      codexAvatars[0].querySelector('[data-provider-badge="p1"]'),
    ).toBeInTheDocument();
    expect(
      codexAvatars[1].querySelector('[data-provider-badge="p2"]'),
    ).toBeInTheDocument();
    const grokAvatar = document.querySelector('[data-ade-avatar="grokbuild"]');
    expect(grokAvatar).toBeInTheDocument();
    expect(
      grokAvatar?.querySelector("[data-provider-badge]"),
    ).not.toBeInTheDocument();

    expect(screen.getByText("PID 4101")).toBeInTheDocument();
    expect(screen.getByText("PID 4202")).toBeInTheDocument();
    expect(screen.getByText("Implement auth middleware")).toBeInTheDocument();
    expect(
      screen.getByText('ade.runningProcesses:{"count":2}'),
    ).toBeInTheDocument();

    const stopButtons = screen.getAllByRole("button", {
      name: "ade.stopProcess",
    });
    expect(stopButtons).toHaveLength(2);
    fireEvent.click(stopButtons[0]);

    await waitFor(() => {
      expect(invokeMock).toHaveBeenCalledWith("ade_cancel_process", {
        processId: "proc-101",
      });
    });
  });

  it("clears stale members on unworked threads and supports per-member agent.md personas", async () => {
    // Stale members on an empty thread with no work records must be cleared on load.
    thread = {
      ...thread,
      members: [
        {
          id: "stale-1",
          name: "Codex",
          appId: "codex",
          providerId: "p1",
          providerName: "OpenAI Relay",
        },
      ],
      messages: [],
    };

    const { unmount } = render(
      <AdePage onOpenApps={vi.fn()} onOpenApp={vi.fn()} />,
    );

    await waitFor(() => {
      expect(
        screen.getByText('ade.teamButton:{"count":0}'),
      ).toBeInTheDocument();
    });
    unmount();

    // Thread with actual work records retains members and allows configuring agent.md persona.
    thread = {
      ...thread,
      members: [
        {
          id: "m-1",
          name: "Codex (OpenAI Relay)",
          appId: "codex",
          providerId: "p1",
          providerName: "OpenAI Relay",
        },
      ],
      messages: [
        {
          id: "u-1",
          roundId: "r-1",
          role: "user",
          content: "Review auth module",
          createdAt: Date.now(),
          status: "completed",
          logs: [],
        },
      ],
    };

    render(<AdePage onOpenApps={vi.fn()} onOpenApp={vi.fn()} />);

    const teamButton = await screen.findByText('ade.teamButton:{"count":1}');
    fireEvent.click(teamButton);

    const personaBtn = await screen.findByRole("button", {
      name: "ade.persona.button",
    });
    fireEvent.click(personaBtn);

    const editor = await screen.findByRole("textbox", {
      name: 'ade.persona.title:{"name":"Codex (OpenAI Relay)"}',
    });
    fireEvent.change(editor, {
      target: { value: "# Security Reviewer\nAlways check token expiry." },
    });

    // Save as reusable preset inside CC Switch.
    fireEvent.click(
      screen.getByRole("button", { name: "ade.persona.saveAsPreset" }),
    );
    const presetInput = screen.getByPlaceholderText(
      "ade.persona.presetNamePlaceholder",
    );
    fireEvent.change(presetInput, { target: { value: "Security" } });
    fireEvent.click(
      screen.getByRole("button", { name: "ade.persona.savePreset" }),
    );

    await waitFor(() => {
      expect(invokeMock).toHaveBeenCalledWith("ade_save_persona", {
        id: null,
        name: "Security",
        content: "# Security Reviewer\nAlways check token expiry.",
      });
    });

    // Apply persona to the team member.
    fireEvent.click(screen.getByRole("button", { name: "ade.persona.apply" }));

    await waitFor(() => {
      expect(thread.members[0].agentMd).toBe(
        "# Security Reviewer\nAlways check token expiry.",
      );
      expect(thread.members[0].personaId).toBe("persona-1");
    });
  });

  it("supports per-thread project selection, one-click worktree activation, and per-member project override", async () => {
    const { unmount } = render(
      <AdePage onOpenApps={vi.fn()} onOpenApp={vi.fn()} />,
    );

    // 1. Clicking Worktree with no project picks a Git folder and enables Worktree in one click.
    const worktreeBtn = await screen.findByRole("button", {
      name: "ade.worktreeToggle",
    });
    expect(worktreeBtn).not.toBeDisabled();
    fireEvent.click(worktreeBtn);

    await waitFor(() => {
      expect(invokeMock).toHaveBeenCalledWith("pick_directory", {
        defaultPath: undefined,
      });
      expect(invokeMock).toHaveBeenCalledWith("ade_inspect_workspace", {
        path: "D:\\Projects\\repo-alpha",
      });
      expect(thread.workspaceDir).toBe("D:\\Projects\\repo-alpha");
      expect(thread.worktreeIsolation).toBe(true);
    });

    // 2. Creating a new collaboration thread starts fresh (workspaceDir: null).
    fireEvent.click(screen.getByRole("button", { name: "ade.newThread" }));
    await waitFor(() => {
      expect(
        invokeMock.mock.calls.filter((c) => c[0] === "ade_create_thread")
          .length,
      ).toBeGreaterThanOrEqual(1);
    });
    const createCalls = invokeMock.mock.calls.filter(
      (c) => c[0] === "ade_create_thread",
    );
    expect(createCalls[createCalls.length - 1][1]).toMatchObject({
      workspaceDir: null,
    });
    unmount();

    // 3. Picking an unborn Git repo (hasCommits: false) keeps Worktree disabled and warns user.
    thread = {
      ...thread,
      workspaceDir: null,
      worktreeIsolation: false,
      members: [
        {
          id: "m-1",
          name: "Codex",
          appId: "codex",
          providerId: "p1",
          providerName: "OpenAI Relay",
        },
      ],
      messages: [
        {
          id: "u-1",
          roundId: "r-1",
          role: "user",
          content: "Hi",
          createdAt: Date.now(),
          status: "completed",
          logs: [],
        },
      ],
    };
    render(<AdePage onOpenApps={vi.fn()} onOpenApp={vi.fn()} />);

    const wtBtn2 = await screen.findByRole("button", {
      name: "ade.worktreeToggle",
    });
    invokeMock.mockImplementationOnce(async () => "D:\\Projects\\repo-unborn");
    invokeMock.mockImplementationOnce(async () => ({
      isGitRepo: true,
      repoRoot: "D:\\Projects\\repo-unborn",
      currentBranch: "main",
      hasCommits: false,
      error: "No commits yet",
    }));
    fireEvent.click(wtBtn2);

    await waitFor(() => {
      expect(toast.warning).toHaveBeenCalledWith("No commits yet");
    });
    expect(thread.worktreeIsolation).toBe(false);

    // 4. Per-member project override inside AdeTeamPopover.
    const teamBtn = await screen.findByText('ade.teamButton:{"count":1}');
    fireEvent.click(teamBtn);
    const memberProjectBtn = await screen.findByRole("button", {
      name: "ade.followThreadProject",
    });
    invokeMock.mockImplementationOnce(async () => "D:\\Projects\\repo-beta");
    fireEvent.click(memberProjectBtn);

    await waitFor(() => {
      expect(thread.members[0].workspaceDir).toBe("D:\\Projects\\repo-beta");
    });
  });

  it("supports Git branch switching/creation, hides dead PIDs on completed messages, and keeps auto-approve in the overflow menu", async () => {
    thread = {
      ...thread,
      workspaceDir: "D:\\Projects\\repo-alpha",
      gitBranch: "main",
      worktreeIsolation: false,
      messages: [
        {
          id: "done-1",
          roundId: "r-1",
          role: "agent",
          content: "Finished review",
          createdAt: Date.now(),
          memberId: "m-1",
          memberName: "Codex (OpenAI Relay)",
          appId: "codex",
          providerId: "p1",
          providerName: "OpenAI Relay",
          status: "completed",
          pid: 9999,
          logs: [],
        },
      ],
    };

    render(<AdePage onOpenApps={vi.fn()} onOpenApp={vi.fn()} />);

    // Completed message hides dead PID and does not repeat providerName already in memberName.
    expect(await screen.findByText("Finished review")).toBeInTheDocument();
    expect(screen.queryByText("PID 9999")).not.toBeInTheDocument();
    expect(screen.queryByText("OpenAI Relay")).not.toBeInTheDocument();

    // Branch selector lists branches, switches branch, and creates a new branch.
    const branchBtn = await screen.findByRole("button", {
      name: "ade.branch.select",
    });
    expect(branchBtn).toHaveTextContent("main");
    fireEvent.click(branchBtn);

    const developOption = await screen.findByRole("button", {
      name: "develop",
    });
    fireEvent.click(developOption);

    await waitFor(() => {
      expect(invokeMock).toHaveBeenCalledWith("ade_switch_branch", {
        path: "D:\\Projects\\repo-alpha",
        branch: "develop",
        create: false,
        switchWorkingTree: true,
      });
      expect(thread.gitBranch).toBe("develop");
      expect(
        screen.queryByPlaceholderText("ade.branch.newPlaceholder"),
      ).not.toBeInTheDocument();
    });

    // Wait past the shared Popover 200ms animation guard before reopening.
    await new Promise((resolve) => setTimeout(resolve, 230));
    fireEvent.click(branchBtn);
    const input = await screen.findByPlaceholderText(
      "ade.branch.newPlaceholder",
    );
    fireEvent.change(input, { target: { value: "feat/ade-branch" } });
    fireEvent.click(screen.getByRole("button", { name: "ade.branch.create" }));

    await waitFor(() => {
      expect(invokeMock).toHaveBeenCalledWith("ade_switch_branch", {
        path: "D:\\Projects\\repo-alpha",
        branch: "feat/ade-branch",
        create: true,
        switchWorkingTree: true,
      });
      expect(thread.gitBranch).toBe("feat/ade-branch");
    });

    // Standalone cryptic auto-approve button is removed from the header; lives in More Actions menu.
    expect(
      screen.queryByRole("button", { name: "ade.autoApproveLabel" }),
    ).not.toBeInTheDocument();
    expect(
      screen.getByRole("button", { name: "ade.moreActions" }),
    ).toBeInTheDocument();
  });

  it("omits empty /ps system notes, strips legacy ones on load, and awaits pending Lead updates before sending", async () => {
    thread = {
      ...thread,
      members: [
        {
          id: "m-codex",
          name: "Codex",
          appId: "codex",
          providerId: "p1",
          providerName: "OpenAI Relay",
          isLead: true,
        },
        {
          id: "m-grok",
          name: "Grok Build",
          appId: "grokbuild",
          providerId: "__active__",
          providerName: "Active",
          isLead: false,
        },
      ],
      messages: [
        {
          id: "sys-legacy-en",
          roundId: "r-0",
          role: "system",
          content: "No running CLI processes.",
          createdAt: Date.now(),
          status: "completed",
          logs: [],
        },
        {
          id: "u-1",
          roundId: "r-1",
          role: "user",
          content: "Initial prompt",
          createdAt: Date.now(),
          status: "completed",
          logs: [],
        },
      ],
    };

    render(<AdePage onOpenApps={vi.fn()} onOpenApp={vi.fn()} />);

    // Legacy empty-process system message is stripped on load.
    expect(await screen.findByText("Initial prompt")).toBeInTheDocument();
    expect(
      screen.queryByText("No running CLI processes."),
    ).not.toBeInTheDocument();

    // Executing /ps when no processes are running appends NO system message card.
    const textarea = screen.getByRole("textbox") as HTMLTextAreaElement;
    const updateCallsBefore = invokeMock.mock.calls.filter(
      (c) => c[0] === "ade_update_thread",
    ).length;
    fireEvent.change(textarea, { target: { value: "/ps" } });
    fireEvent.click(screen.getByRole("button", { name: "ade.send" }));

    await waitFor(() => {
      expect(invokeMock).toHaveBeenCalledWith("ade_list_processes", {
        threadId: "t-1",
      });
    });
    const updateCallsAfter = invokeMock.mock.calls.filter(
      (c) => c[0] === "ade_update_thread",
    ).length;
    expect(updateCallsAfter).toBe(updateCallsBefore);
    expect(screen.queryByText("ade.slash.psEmpty")).not.toBeInTheDocument();

    // Switching Lead and immediately sending waits for ade_update_thread to resolve first.
    const callOrder: string[] = [];
    let releaseUpdate!: () => void;
    const origImpl = invokeMock.getMockImplementation()!;
    invokeMock.mockImplementation(
      async (cmd: string, args?: Record<string, unknown>) => {
        if (cmd === "ade_update_thread") {
          callOrder.push("update_start");
          await new Promise<void>((resolve) => {
            releaseUpdate = resolve;
          });
          const res = await origImpl(cmd, args);
          callOrder.push("update_end");
          return res;
        }
        if (cmd === "ade_send_message") {
          callOrder.push("send");
          return origImpl(cmd, args);
        }
        return origImpl(cmd, args);
      },
    );

    const teamButton = screen.getByText('ade.teamButton:{"count":2}');
    fireEvent.click(teamButton);
    const setLeadButtons = await screen.findAllByRole("button", {
      name: "ade.setAsLead",
    });
    fireEvent.click(setLeadButtons[0]);

    // Immediately send a message while ade_update_thread is still in flight.
    fireEvent.change(textarea, { target: { value: "Check docs @Codex" } });
    fireEvent.click(screen.getByRole("button", { name: "ade.send" }));

    await waitFor(() => {
      expect(callOrder).toEqual(["update_start"]);
    });

    releaseUpdate();

    await waitFor(() => {
      expect(callOrder).toEqual(["update_start", "update_end", "send"]);
    });
  });

  it("prevents duplicate stream deltas in StrictMode, renders expandable thinking, and auto-resolves pasted @ mentions", async () => {
    const { unmount } = render(
      <React.StrictMode>
        <AdePage onOpenApps={vi.fn()} onOpenApp={vi.fn()} />
      </React.StrictMode>,
    );

    const textarea = (await screen.findByRole(
      "textbox",
    )) as HTMLTextAreaElement;

    // 1. Pasting text with multiple @mentions auto-extracts temp chips without popping up menu.
    fireEvent.paste(textarea, {
      clipboardData: {
        getData: () => "@Antigravity check docs and @Codex reply pingping",
      },
    });
    fireEvent.change(textarea, {
      target: {
        value: "@Antigravity check docs and @Codex reply pingping",
        selectionStart: 50,
      },
    });

    expect(
      screen.queryByRole("listbox", { name: "ade.atMenuLabel" }),
    ).not.toBeInTheDocument();
    expect(screen.getAllByText("ade.tempBadge")).toHaveLength(2);

    // Pressing Enter sends directly with both extracted ad-hoc members.
    fireEvent.keyDown(textarea, { key: "Enter" });
    await waitFor(() => {
      expect(invokeMock).toHaveBeenCalledWith(
        "ade_send_message",
        expect.objectContaining({
          adHocMembers: [
            expect.objectContaining({ appId: "agy", isTemp: true }),
            expect.objectContaining({ appId: "codex", isTemp: true }),
          ],
        }),
      );
    });

    // 2. Emitting a delta chunk after StrictMode double-mount keeps only ONE active listener and renders ONCE.
    expect(listenHandlers.get("ade:stream")?.size).toBe(1);

    await act(async () => {
      emitStream({
        threadId: "t-1",
        roundId: "r-s",
        kind: "message_created",
        message: {
          id: "a-strict",
          roundId: "r-s",
          role: "agent",
          content: "",
          createdAt: Date.now(),
          memberId: "m-codex",
          memberName: "Codex",
          appId: "codex",
          providerId: "__active__",
          providerName: "Active",
          status: "streaming",
          logs: [],
        },
      });
      emitStream({
        threadId: "t-1",
        roundId: "r-s",
        kind: "thinking",
        messageId: "a-strict",
        delta: "Planning doc inspection steps.",
      });
      emitStream({
        threadId: "t-1",
        roundId: "r-s",
        kind: "delta",
        messageId: "a-strict",
        delta: "pingping",
      });
      emitStream({
        threadId: "t-1",
        roundId: "r-s",
        kind: "status",
        messageId: "a-strict",
        status: "completed",
        content: "pingping",
        thinking: "Planning doc inspection steps.",
      });
    });

    expect(screen.getByText("pingping")).toBeInTheDocument();
    expect(screen.queryByText("pingpingpingping")).not.toBeInTheDocument();

    // 3. Thinking section starts collapsed and expands on click to reveal full reasoning.
    const toggle = screen.getByRole("button", { name: /ade\.thinkingToggle/ });
    expect(toggle).toHaveAttribute("aria-expanded", "false");
    fireEvent.click(toggle);
    expect(toggle).toHaveAttribute("aria-expanded", "true");
    expect(
      screen.getByRole("region", { name: "ade.thinkingToggle" }),
    ).toHaveTextContent("Planning doc inspection steps.");
    unmount();
  });

  it("recovers orphaned streaming messages when clicking Stop after restart", async () => {
    thread = {
      ...thread,
      messages: [
        {
          id: "u-stuck",
          roundId: "r-stuck",
          role: "user",
          content: "Check docs",
          createdAt: Date.now(),
          status: "completed",
          logs: [],
        },
        {
          id: "a-stuck",
          roundId: "r-stuck",
          role: "agent",
          content: "",
          createdAt: Date.now(),
          memberId: "m-agy",
          memberName: "Antigravity",
          appId: "agy",
          providerId: "__active__",
          providerName: "Active",
          isLead: true,
          phase: "dispatch",
          status: "streaming",
          processId: "orphan-proc-1",
          pid: 14340,
          activity: "Starting Antigravity...",
          logs: [],
        },
      ],
    };

    const origImpl = invokeMock.getMockImplementation()!;
    invokeMock.mockImplementation(
      async (cmd: string, args?: Record<string, unknown>) => {
        if (cmd === "ade_cancel_run") {
          thread = {
            ...thread,
            messages: thread.messages.map((m) =>
              m.status === "streaming"
                ? { ...m, status: "cancelled", activity: null }
                : m,
            ),
          };
          return true;
        }
        return origImpl(cmd, args);
      },
    );

    render(<AdePage onOpenApps={vi.fn()} onOpenApp={vi.fn()} />);

    expect(
      await screen.findByText('ade.runningProcesses:{"count":1}'),
    ).toBeInTheDocument();

    fireEvent.click(screen.getByRole("button", { name: "ade.stop" }));

    await waitFor(() => {
      expect(invokeMock).toHaveBeenCalledWith("ade_cancel_run", {
        threadId: "t-1",
      });
      expect(
        screen.queryByText('ade.runningProcesses:{"count":1}'),
      ).not.toBeInTheDocument();
      expect(screen.getByText("ade.statusCancelled")).toBeInTheDocument();
      expect(
        screen.getByRole("button", { name: "ade.send" }),
      ).toBeInTheDocument();
    });
  });
});
