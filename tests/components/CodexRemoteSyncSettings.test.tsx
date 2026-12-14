import {
  act,
  fireEvent,
  render,
  screen,
  waitFor,
} from "@testing-library/react";
import { beforeEach, describe, expect, it, vi } from "vitest";
import { CodexRemoteSyncSettings } from "@/components/settings/CodexRemoteSyncSettings";
import type { SettingsFormState } from "@/hooks/useSettings";

vi.mock("react-i18next", () => ({
  useTranslation: () => ({
    t: (key: string, options?: Record<string, unknown>) =>
      options?.host ? `${key}:${options.host}` : key,
  }),
}));

const listSshConfigHostsMock = vi.fn();
const probeHostMock = vi.fn();
const syncHostMock = vi.fn();
const restartHostMock = vi.fn();

vi.mock("@/lib/api/codexRemote", () => ({
  codexRemoteApi: {
    listSshConfigHosts: () => listSshConfigHostsMock(),
    probeHost: (host: unknown) => probeHostMock(host),
    syncHost: (host: unknown, policy: unknown) => syncHostMock(host, policy),
    restartHost: (host: unknown) => restartHostMock(host),
  },
}));

describe("CodexRemoteSyncSettings", () => {
  beforeEach(() => {
    listSshConfigHostsMock.mockReset();
    probeHostMock.mockReset();
    syncHostMock.mockReset();
    restartHostMock.mockReset();
  });

  it("stays collapsed by default and toggles mirror setting", async () => {
    const onChange = vi.fn();
    render(
      <CodexRemoteSyncSettings
        settings={{} as SettingsFormState}
        onChange={onChange}
      />,
    );

    expect(
      screen.queryByText("settings.codexRemoteSync.hostsLabel"),
    ).not.toBeInTheDocument();

    const toggle = screen.getByRole("switch", {
      name: "settings.codexRemoteSync.title",
    });
    await act(async () => {
      fireEvent.click(toggle);
    });

    expect(onChange).toHaveBeenCalledWith({
      codexRemoteSync: {
        enabled: true,
        restartPolicy: "ask",
        hosts: [],
        sshOnly: false,
        remoteProviderId: null,
      },
    });
  });

  it("toggles sshOnly mode inside the SSH sub-card", async () => {
    const onChange = vi.fn();
    render(
      <CodexRemoteSyncSettings
        settings={
          {
            codexRemoteSync: {
              enabled: true,
              restartPolicy: "auto",
              hosts: [],
              sshOnly: false,
              remoteProviderId: null,
            },
          } as unknown as SettingsFormState
        }
        onChange={onChange}
      />,
    );

    const toggle = screen.getByRole("switch", {
      name: "settings.codexRemoteSync.sshOnlyLabel",
    });
    await act(async () => {
      fireEvent.click(toggle);
    });

    expect(onChange).toHaveBeenCalledWith({
      codexRemoteSync: {
        enabled: true,
        restartPolicy: "auto",
        hosts: [],
        sshOnly: true,
        remoteProviderId: null,
      },
    });
  });

  it("loads ~/.ssh/config suggestions and adds a host in one click", async () => {
    listSshConfigHostsMock.mockResolvedValue([
      { alias: "workspace", hostName: "10.10.10.10", user: "kaori" },
    ]);
    const onChange = vi.fn();

    render(
      <CodexRemoteSyncSettings
        settings={
          {
            codexRemoteSync: {
              enabled: true,
              restartPolicy: "ask",
              hosts: [],
            },
          } as unknown as SettingsFormState
        }
        onChange={onChange}
      />,
    );

    await act(async () => {
      fireEvent.click(
        screen.getByRole("button", {
          name: "settings.codexRemoteSync.addHost",
        }),
      );
    });

    await waitFor(() => {
      expect(screen.getByText("workspace")).toBeInTheDocument();
    });

    await act(async () => {
      fireEvent.click(screen.getByRole("button", { name: /workspace/i }));
    });

    expect(onChange).toHaveBeenCalledWith({
      codexRemoteSync: {
        enabled: true,
        restartPolicy: "ask",
        hosts: [
          expect.objectContaining({
            label: "workspace",
            sshTarget: "workspace",
            codexHome: "~/.codex",
            enabled: true,
          }),
        ],
      },
    });
  });
});
