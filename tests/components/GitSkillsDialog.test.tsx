import { useState } from "react";
import type { AppId } from "@/lib/api/types";
import {
  fireEvent,
  render,
  screen,
  waitFor,
  within,
} from "@testing-library/react";
import i18n from "i18next";
import zh from "@/i18n/locales/zh.json";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { GitSkillsDialog } from "@/components/skills/GitSkillsDialog";
import type { InstalledSkill, SkillRepo } from "@/lib/api/skills";

const mocks = vi.hoisted(() => ({
  add: vi.fn(),
  saved: vi.fn(),
  batch: vi.fn(),
  toggle: vi.fn(),
  getRepos: vi.fn(),
  openExternal: vi.fn(),
  installed: [] as Partial<InstalledSkill>[],
  repos: [] as SkillRepo[],
}));
vi.mock("@/hooks/useSkills", () => ({
  useDiscoverAndAddSkillRepo: () => ({ mutateAsync: mocks.add }),
  useDiscoverSkillRepo: () => ({ mutateAsync: mocks.saved }),
  useSkillRepos: () => ({
    data: mocks.repos,
    refetch: async () => ({ data: await mocks.getRepos() }),
  }),
  useToggleSkillApp: () => ({ mutateAsync: mocks.toggle }),
  useInstallRepoSkills: () => ({ mutateAsync: mocks.batch }),
  useInstalledSkills: () => ({ data: mocks.installed }),
}));
vi.mock("@/lib/api/skills", () => ({
  skillsApi: { getRepos: mocks.getRepos },
}));

vi.mock("@/lib/api", () => ({
  settingsApi: { openExternal: mocks.openExternal },
}));

function fetchRepo(url: string) {
  render(
    <GitSkillsDialog
      appIds={["codex"]}
      targets={["codex"]}
      setTargets={vi.fn()}
      installTo={async (install) => ({
        installed: await install("codex"),
        failures: [],
      })}
      onClose={vi.fn()}
    />,
  );
  const input = screen.getByLabelText("skills.repo.url");
  fireEvent.change(input, { target: { value: url } });
  fireEvent.keyDown(input, { key: "Enter" });
}

describe("Git repository picker", () => {
  beforeEach(() => {
    vi.resetAllMocks();
    mocks.getRepos.mockResolvedValue([]);
    mocks.installed = [];
    mocks.repos = [];
  });
  describe("selection summary", () => {
    const skills = ["alpha", "beta", "gamma", "delta"].map((directory) => ({
      directory,
      key: "team/skills:" + directory,
      name: directory,
      repoOwner: "team",
      repoName: "skills",
      repoBranch: "main",
      description: "",
    }));
    beforeEach(() => {
      const { count, allInstalled, installedCount, occupiedCount } =
        zh.skills.github;
      i18n.addResourceBundle("zh", "translation", {
        skills: {
          github: { count, allInstalled, installedCount, occupiedCount },
        },
      });
      mocks.add.mockResolvedValue(["main", { skills, failures: [] }]);
    });
    afterEach(() => i18n.removeResourceBundle("zh", "translation"));
    it("disables selection when all are installed and keeps docs available", async () => {
      mocks.installed = skills.map((skill) => ({ ...skill, id: skill.key }));
      fetchRepo("https://github.com/team/skills");
      expect(await screen.findByText("全部已安装（4）")).toBeVisible();
      for (const action of ["selectAll", "selectNone", "install"])
        expect(screen.getByText("skills.github." + action)).toBeDisabled();
      expect(
        screen.getAllByRole("button", { name: "skills.github.open" })[0],
      ).toBeEnabled();
    });
    it("counts eligible items across filters and preserves hidden selections", async () => {
      mocks.installed = [
        { ...skills[0], id: skills[0].key },
        { id: "another", directory: "beta" },
      ];
      fetchRepo("https://github.com/team/skills");
      const all = await screen.findByText("skills.github.selectAll");
      const none = screen.getByText("skills.github.selectNone");
      const search = screen.getByLabelText("skills.github.search");
      expect(none).toBeDisabled();
      expect(
        screen.getByText("已选 0 / 2 · 已安装 1 · 目录占用 1"),
      ).toBeVisible();
      fireEvent.change(search, { target: { value: "gamma" } });
      fireEvent.click(all);
      expect(all).toBeDisabled();
      fireEvent.change(search, { target: { value: "no-match" } });
      expect(screen.getByText("skills.github.empty")).toBeVisible();
      expect(all).toBeDisabled();
      expect(
        screen.getByText("已选 1 / 2 · 已安装 1 · 目录占用 1"),
      ).toBeVisible();
      fireEvent.click(none);
      expect(screen.getByText("skills.github.install")).toBeDisabled();
      expect(none).toBeDisabled();
    });
  });
  it.each(["", "/"])(
    "keeps uncached saved nested repository coordinates with suffix %s",
    async (suffix) => {
      const repo = {
        owner: "team/src/branch",
        name: "skills",
        host: "gitlab.com",
        branch: "main",
        enabled: true,
      };
      mocks.repos = [];
      mocks.getRepos.mockResolvedValue([repo]);
      mocks.saved.mockResolvedValue({
        discovery: { skills: [], failures: [] },
      });
      fetchRepo("https://gitlab.com/team/src/branch/skills" + suffix);
      await waitFor(() => expect(mocks.saved).toHaveBeenCalled());
      expect(mocks.saved.mock.calls[0][0]).toMatchObject({
        repo,
        branch: "main",
      });
      expect(mocks.add).not.toHaveBeenCalled();
    },
  );
  it.each([
    "demo%25copy",
    "中文目录",
    "demo%20copy",
    "demo copy",
    "demo%2Fcopy",
    "demo/copy",
    "nested/main",
  ])("opens the exact reviewed document for %s", async (directory) => {
    mocks.add.mockResolvedValue([
      "main",
      {
        skills: [
          {
            key: "team/skills:" + directory,
            name: directory,
            directory,
            repoOwner: "team",
            repoName: "skills",
            repoBranch: "main",
            repoCommit: "a".repeat(40),
            description: "",
            readmeUrl:
              "https://github.com/team/skills/blob/main/" +
              directory +
              "/SKILL.md",
          },
        ],
        failures: [],
      },
    ]);
    fetchRepo("https://github.com/team/skills");
    await screen.findByRole("listitem");
    fireEvent.click(screen.getByRole("button", { name: "skills.github.open" }));
    expect(mocks.openExternal).toHaveBeenCalledWith(
      "https://github.com/team/skills/blob/" +
        "a".repeat(40) +
        "/" +
        directory.split("/").map(encodeURIComponent).join("/") +
        "/SKILL.md",
    );
  });
  it.each(["main", "release/v1", undefined])(
    "shows only a differing installed branch (%s)",
    async (branch) => {
      const skill = {
        key: "team/skills:demo",
        directory: "demo",
        name: "demo",
        repoOwner: "team",
        repoName: "skills",
        repoBranch: "main",
        description: "",
      };
      mocks.installed = [{ ...skill, id: skill.key, repoBranch: branch }];
      mocks.add.mockResolvedValue(["main", { skills: [skill], failures: [] }]);
      fetchRepo("https://github.com/team/skills");
      const row = await screen.findByRole("listitem");
      expect(within(row).getByRole("checkbox")).toBeDisabled();
      expect(row).toHaveTextContent("skillsPage.discover.installed");
      if (branch === "release/v1") expect(row).toHaveTextContent("release/v1");
      else expect(row).not.toHaveTextContent(/main|undefined/);
    },
  );

  it("keeps same-named Skills distinguishable through filtering, preview and install", async () => {
    const url = "https://github.com/cloudflare/security-audit-skill";
    const commit = "a".repeat(40);
    const paths = [
      "skills/security-audit",
      "bench/audit-variants/lean",
      "skills/other",
    ];
    const skills = paths.map((directory) => ({
      key: "cloudflare/security-audit-skill:" + directory,
      name: directory === "skills/other" ? "other" : "security-audit",
      description: "Test skill",
      directory,
      repoOwner: "cloudflare",
      repoName: "security-audit-skill",
      repoBranch: "main",
      repoCommit: commit,
      readmeUrl: `${url}/blob/main/${directory}/SKILL.md`,
    }));
    mocks.add.mockResolvedValue(["main", { skills, failures: [] }]);
    mocks.batch.mockResolvedValue([{ Ok: { id: skills[1].key } }]);
    fetchRepo(url);

    expect(await screen.findByText(paths[0])).toBeVisible();
    expect(screen.getByText(paths[1])).toBeVisible();
    expect(screen.queryByText(paths[2])).not.toBeInTheDocument();
    const search = screen.getByLabelText("skills.github.search");
    fireEvent.change(search, { target: { value: "lean" } });
    const row = within(screen.getByRole("listitem"));
    expect(row.getByText(paths[1])).toBeVisible();
    fireEvent.click(row.getByRole("button"));
    expect(mocks.openExternal).toHaveBeenCalledWith(
      `${url}/blob/${commit}/${paths[1]}/SKILL.md`,
    );
    fireEvent.click(
      row.getByRole("checkbox", { name: /bench\/audit-variants\/lean/ }),
    );
    fireEvent.change(search, { target: { value: "" } });
    fireEvent.click(screen.getByText("skills.github.install"));
    expect(
      await screen.findByText("skillsPage.discover.installed"),
    ).toBeVisible();
    expect(mocks.batch).toHaveBeenCalledWith({
      skills: [skills[1]],
      currentApp: "codex",
    });
    expect(
      screen.getByRole("checkbox", { name: /skills\/security-audit/ }),
    ).toBeEnabled();
  });

  it("keeps the selected Skill when changing install targets and locks targets during install", async () => {
    const skill = {
      key: "team/skills:demo",
      repoOwner: "team",
      repoName: "skills",
      repoBranch: "main",
      repoCommit: "a".repeat(40),
      readmeUrl: "https://github.com/team/skills/blob/main/demo/SKILL.md",
      directory: "demo",
      name: "demo",
      description: "",
    };
    mocks.add.mockResolvedValue(["main", { skills: [skill], failures: [] }]);
    const installTo = vi.fn().mockImplementation(() => new Promise(() => {}));
    function Picker() {
      const [targets, setTargets] = useState<AppId[]>(["codex"]);
      return (
        <GitSkillsDialog
          appIds={["claude", "codex"]}
          targets={targets}
          setTargets={setTargets}
          installTo={installTo}
          onClose={vi.fn()}
        />
      );
    }
    render(<Picker />);
    fireEvent.change(screen.getByLabelText("skills.repo.url"), {
      target: { value: "https://github.com/team/skills" },
    });
    fireEvent.click(screen.getByText("skills.github.fetch"));
    const row = await screen.findByRole("listitem");
    fireEvent.click(within(row).getByRole("checkbox"));
    const trigger = screen.getByTitle("skillsPage.installTo.button");
    fireEvent.click(trigger);
    const codex = await screen.findByRole("checkbox", { name: /Codex/ });
    expect(codex).toBeDisabled();
    const claude = screen.getByRole("checkbox", { name: /Claude Code/ });
    fireEvent.click(claude);
    fireEvent.click(codex);
    expect(claude).toBeChecked();
    expect(claude).toBeDisabled();
    fireEvent.click(trigger);
    expect(within(row).getByRole("checkbox")).toBeChecked();
    fireEvent.click(screen.getByText("skills.github.install"));
    expect(installTo).toHaveBeenCalledWith(expect.any(Function), ["claude"]);
    expect(trigger).toBeDisabled();
  });

  it("retries just the failed enablement without reinstalling a successful Skill", async () => {
    const skill = {
      key: "team/skills:demo",
      directory: "demo",
      name: "demo",
      description: "",
      repoOwner: "team",
      repoName: "skills",
      repoBranch: "main",
      readmeUrl: "https://github.com/team/skills/blob/main/demo/SKILL.md",
    };
    mocks.add.mockResolvedValue(["main", { skills: [skill], failures: [] }]);
    mocks.batch.mockResolvedValue([{ Ok: { id: "installed-demo" } }]);
    mocks.toggle
      .mockRejectedValueOnce(new Error("still busy"))
      .mockResolvedValueOnce(undefined);
    render(
      <GitSkillsDialog
        appIds={["codex", "claude"]}
        targets={["codex", "claude"]}
        setTargets={vi.fn()}
        installTo={async (install) => ({
          installed: await install("codex"),
          failures: [
            { id: "installed-demo", app: "claude", error: new Error("busy") },
          ],
        })}
        onClose={vi.fn()}
      />,
    );
    fireEvent.change(screen.getByLabelText("skills.repo.url"), {
      target: { value: "https://github.com/team/skills" },
    });
    fireEvent.click(screen.getByText("skills.github.fetch"));
    fireEvent.click(await screen.findByRole("checkbox", { name: /demo/ }));
    fireEvent.click(screen.getByText("skills.github.install"));
    const retryName = /common.retry Claude Code demo/;
    await screen.findByRole("button", { name: retryName });
    // The installed query may still be stale when discovery is refreshed.
    fireEvent.click(screen.getByText("skills.github.fetch"));
    const retry = await screen.findByRole("button", { name: retryName });
    expect(screen.getByText("skills.github.install")).toBeDisabled();
    expect(screen.getByRole("checkbox", { name: /demo/ })).toBeDisabled();
    fireEvent.click(retry);
    await screen.findByText(/still busy/);
    mocks.installed = [{ ...skill, id: "installed-demo" }];
    fireEvent.click(screen.getByText("skills.github.fetch"));
    fireEvent.click(await screen.findByRole("button", { name: retryName }));
    await waitFor(() =>
      expect(screen.queryByRole("button", { name: retryName })).toBeNull(),
    );
    expect(mocks.toggle.mock.calls).toEqual(
      Array(2).fill([{ id: "installed-demo", app: "claude", enabled: true }]),
    );
    expect(mocks.batch).toHaveBeenCalledTimes(1);
    expect(screen.getByText("skillsPage.discover.installed")).toBeVisible();
    fireEvent.click(screen.getByText("skills.github.fetch"));
    await screen.findByRole("listitem");
    expect(screen.queryByRole("button", { name: retryName })).toBeNull();
  });

  it("rejects a saved owner/name on another host before fetching", async () => {
    mocks.getRepos.mockResolvedValue([
      { owner: "team", name: "skills", host: "gitlab.com" },
    ]);
    fetchRepo("https://github.com/team/skills");
    expect(await screen.findByRole("alert")).toHaveTextContent(
      "skills.github.hostConflict",
    );
    expect(mocks.add).not.toHaveBeenCalled();
    expect(mocks.saved).not.toHaveBeenCalled();
  });
  it("sends one batch, reserves colliding destinations and shows individual outcomes", async () => {
    const skills = ["one/demo", "two/demo", "broken"].map((directory) => ({
      directory,
      key: directory,
      name: directory,
      repoOwner: "team",
      repoName: "skills",
      repoBranch: "main",
      description: "",
    }));
    mocks.add.mockResolvedValue(["main", { skills, failures: [] }]);
    mocks.batch.mockResolvedValue([
      { Ok: { id: "one/demo" } },
      { Err: "download failed" },
    ]);
    fetchRepo("https://github.com/team/skills");
    fireEvent.click(await screen.findByText("skills.github.selectAll"));
    fireEvent.change(screen.getByLabelText("skills.github.search"), {
      target: { value: "one/demo" },
    });
    fireEvent.click(screen.getByText("skills.github.install"));
    expect(
      await screen.findByText("skillsPage.discover.installed"),
    ).toBeVisible();
    expect(screen.getByText("download failed")).toBeVisible();
    expect(screen.getByText("skills.github.occupied")).toBeVisible();
    expect(mocks.batch.mock.calls).toEqual([
      [{ skills: [skills[0], skills[2]], currentApp: "codex" }],
    ]);
  });
  it("re-fetches a saved fallback using its configured branch", async () => {
    const repo = {
      owner: "team",
      name: "skills",
      branch: "main",
      enabled: true,
    };
    mocks.getRepos.mockResolvedValue([repo]);
    mocks.saved.mockResolvedValue({
      discovery: {
        skills: [
          {
            key: "demo",
            name: "demo",
            directory: "demo",
            repoOwner: "team",
            repoName: "skills",
            repoBranch: "master",
            description: "",
          },
        ],
        failures: [],
      },
    });
    fetchRepo("https://github.com/team/skills");
    await screen.findByText("skills.github.branchFallback");
    fireEvent.click(screen.getByText("skills.github.fetch"));
    await waitFor(() => expect(mocks.saved).toHaveBeenCalledTimes(2));
    expect(mocks.saved.mock.calls.map(([value]) => value.branch)).toEqual([
      "main",
      "main",
    ]);
  });
  it.each([
    ["github.com", "blob", "one", "two"],
    ["github.com", "blob", "literal%2Fdir", "literal/dir"],
    ["github.com", "blob", "中文 目录", "中文%20目录"],
    ["gitlab.com", "-/blob", "literal%20dir", "literal dir"],
    ["codeberg.org", "src/branch", "literal%25dir", "literal%dir"],
    ["gitea.example.org", "src/branch", "literal%dir", "literal%25dir"],
  ])(
    "shows the resolved branch and distinguishes identical destination names on %s (%s, %s vs %s)",
    async (host, marker, installed, other) => {
      const url = "https://" + host + "/team/skills";
      const doc = (branch: string, folder: string) =>
        url + "/" + marker + "/" + branch + "/" + folder + "/demo/SKILL.md";
      mocks.installed = [
        {
          id: "team/skills:" + other + "/demo",
          directory: "demo",
          repoHost: host,
          repoOwner: "team",
          repoName: "skills",
          repoBranch: "old",
          readmeUrl: doc("old", installed),
        },
      ];
      const skills = [installed, other].map((folder) => ({
        key: "team/skills:" + folder + "/demo",
        name: folder,
        directory: folder + "/demo",
        description: "",
        repoHost: host,
        repoOwner: "team",
        repoName: "skills",
        repoBranch: "master",
        readmeUrl: doc("master", folder),
      }));
      mocks.add.mockResolvedValue(["master", { skills, failures: [] }]);
      fetchRepo(url);
      const rows = await screen.findAllByRole("listitem");
      expect(screen.getByLabelText("skills.repo.branch")).toHaveValue("master");
      expect(
        within(rows[0]).getByText("skillsPage.discover.installed"),
      ).toBeVisible();
      expect(within(rows[1]).getByText("skills.github.occupied")).toBeVisible();
      expect(mocks.add).toHaveBeenCalledTimes(1);
    },
  );
});
