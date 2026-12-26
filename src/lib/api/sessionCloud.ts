import { invoke } from "@tauri-apps/api/core";
export type SessionCloudBackend = "webdav" | "s3";
export interface SessionCloudOptions {
  enabled: boolean;
  autoUpload: boolean;
  backend: SessionCloudBackend;
}
export interface CloudSession {
  revision: string;
  providerId: string;
  sessionId: string;
  title: string | null;
  projectDir: string;
  createdAt: number;
  deviceId: string;
  modifiedAt: number;
  size: number;
  conflict: boolean;
}
export const sessionCloudApi = {
  options: () => invoke<SessionCloudOptions>("get_session_cloud_options"),
  save: (options: SessionCloudOptions) =>
    invoke<void>("set_session_cloud_options", { options }),
  list: (backend: SessionCloudBackend) =>
    invoke<{ sessions: CloudSession[]; skippedDevices: number }>(
      "list_cloud_sessions",
      { backend },
    ),
  upload: (
    backend: SessionCloudBackend,
    session: { providerId: string; sessionId: string; sourcePath: string },
  ) => invoke<CloudSession>("upload_cloud_session", { backend, session }),
  restore: (
    backend: SessionCloudBackend,
    session: CloudSession,
    projectDir: string,
  ) =>
    invoke<string>("restore_cloud_session", { backend, session, projectDir }),
  preview: (backend: SessionCloudBackend, session: CloudSession) =>
    invoke<{ role: string; content: string }[]>("preview_cloud_session", {
      backend,
      session,
    }),
};
