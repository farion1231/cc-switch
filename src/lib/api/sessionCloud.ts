import { invoke } from "@tauri-apps/api/core";

export type SessionCloudBackend = "webdav" | "s3";

export interface SessionCloudOptions {
  enabled: boolean;
  autoUpload: boolean;
  backend: SessionCloudBackend;
}

export interface LocalSession {
  providerId: "claude" | "codex";
  sessionId: string;
  sourcePath: string;
}

export interface CloudSession {
  revision: string;
  providerId: LocalSession["providerId"];
  sessionId: string;
  title: string | null;
  projectDir: string;
  createdAt: number;
  deviceId: string;
  modifiedAt: number;
  size: number;
  conflict: boolean;
  parent: string | null;
}

export interface CloudSessionList {
  sessions: CloudSession[];
  skippedDevices: number;
}

export interface CloudMessage {
  role: string;
  content: string;
}

export const sessionCloudApi = {
  options: () => invoke<SessionCloudOptions>("get_session_cloud_options"),
  save: (options: SessionCloudOptions) =>
    invoke<void>("set_session_cloud_options", { options }),
  list: (backend: SessionCloudBackend) =>
    invoke<CloudSessionList>("list_cloud_sessions", { backend }),
  upload: (backend: SessionCloudBackend, session: LocalSession) =>
    invoke<CloudSession>("upload_cloud_session", { backend, session }),
  restore: (
    backend: SessionCloudBackend,
    session: CloudSession,
    projectDir: string,
  ) =>
    invoke<string>("restore_cloud_session", { backend, session, projectDir }),
  preview: (backend: SessionCloudBackend, session: CloudSession) =>
    invoke<CloudMessage[]>("preview_cloud_session", { backend, session }),
};
