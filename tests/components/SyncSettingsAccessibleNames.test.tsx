import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { render, screen } from "@testing-library/react";
import { expect, it, vi } from "vitest";

import { WebdavSyncSection } from "@/components/settings/WebdavSyncSection";
import type { S3SyncSettings } from "@/types";

vi.mock("react-i18next", () => ({
  useTranslation: () => ({ t: (key: string) => key }),
}));

const s3Config: S3SyncSettings = {
  enabled: true,
  region: "us-east-1",
  bucket: "",
  accessKeyId: "",
  secretAccessKey: "",
  endpoint: "",
  remoteRoot: "cc-switch-sync",
  profile: "default",
  autoSync: false,
  status: {},
};

it.each([
  {
    backend: "WebDAV",
    config: undefined,
    typeValue: "settings.syncType.webdav",
    presetLabel: "settings.webdavSync.presets.label",
    presetValue: "settings.webdavSync.presets.custom",
  },
  {
    backend: "S3",
    config: s3Config,
    typeValue: "settings.syncType.s3",
    presetLabel: "settings.s3Sync.presets.label",
    presetValue: "settings.s3Sync.presets.awsS3",
  },
])(
  "names the sync type and preset in $backend settings",
  ({ config, typeValue, presetLabel, presetValue }) => {
    render(
      <QueryClientProvider client={new QueryClient()}>
        <WebdavSyncSection s3Config={config} />
      </QueryClientProvider>,
    );

    expect(
      screen.getByRole("combobox", { name: "settings.syncType.label" }),
    ).toHaveTextContent(typeValue);
    expect(
      screen.getByRole("combobox", { name: presetLabel }),
    ).toHaveTextContent(presetValue);
  },
);
