import { invoke } from "@tauri-apps/api/core";
import type { AppId } from "./types";

export interface Prompt {
  id: string;
  name: string;
  content: string;
  description?: string;
  enabled: boolean;
  createdAt?: number;
  updatedAt?: number;
}

export type SharedPromptPosition = "start" | "end";

export interface SharedPrompt {
  id: string;
  name: string;
  content: string;
  position: SharedPromptPosition;
  apps: AppId[];
}

export type SharedPromptIssue =
  | { kind: "edited"; app: AppId; id: string; name: string }
  | { kind: "damaged"; app: AppId };

/** 提示词目标文件：path 是完整路径（复制用），displayPath 把主目录写成 ~（显示用）。 */
export interface PromptFileLocation {
  path: string;
  displayPath: string;
  size?: number | null;
}

export type PiPromptFileKind = "system_override" | "system_append";

export interface PiPromptFileSnapshot {
  exists: boolean;
  revision: string;
  content: string;
}

export interface PiPromptTemplate {
  slug: string;
  content: string;
  revision: string;
}

export const promptsApi = {
  async getFileProtection(app: AppId): Promise<boolean> {
    return invoke("get_prompt_file_protection", { app });
  },

  async setFileProtection(app: AppId, protectedFile: boolean): Promise<void> {
    return invoke("set_prompt_file_protection", {
      app,
      protected: protectedFile,
    });
  },

  async getPrompts(app: AppId): Promise<Record<string, Prompt>> {
    return await invoke("get_prompts", { app });
  },

  async upsertPrompt(app: AppId, id: string, prompt: Prompt): Promise<void> {
    return await invoke("upsert_prompt", { app, id, prompt });
  },

  async deletePrompt(app: AppId, id: string): Promise<void> {
    return await invoke("delete_prompt", { app, id });
  },

  async enablePrompt(app: AppId, id: string): Promise<void> {
    return await invoke("enable_prompt", { app, id });
  },

  async importFromFile(app: AppId): Promise<string> {
    return await invoke("import_prompt_from_file", { app });
  },

  async getCurrentFileContent(app: AppId): Promise<string | null> {
    return await invoke("get_current_prompt_file_content", { app });
  },

  async getSharedPrompts(): Promise<SharedPrompt[]> {
    return await invoke("get_shared_prompts");
  },

  async upsertSharedPrompt(prompt: SharedPrompt): Promise<void> {
    await invoke("upsert_shared_prompt", { prompt });
  },

  async deleteSharedPrompt(id: string): Promise<void> {
    await invoke("delete_shared_prompt", { id });
  },

  async getSharedPromptIssues(): Promise<SharedPromptIssue[]> {
    return await invoke("get_shared_prompt_issues");
  },

  async keepSharedPromptEdit(app: AppId, id: string): Promise<void> {
    await invoke("keep_shared_prompt_edit", { app, id });
  },

  async discardSharedPromptEdit(app: AppId, id: string): Promise<void> {
    await invoke("discard_shared_prompt_edit", { app, id });
  },

  async getFileLocation(app: AppId): Promise<PromptFileLocation> {
    return await invoke("get_prompt_file_location", { app });
  },

  async openFolder(app: AppId): Promise<void> {
    await invoke("open_prompt_folder", { app });
  },

  async getPiPromptFile(kind: PiPromptFileKind): Promise<PiPromptFileSnapshot> {
    return await invoke("get_pi_prompt_file", { kind });
  },

  async replacePiPromptFile(
    kind: PiPromptFileKind,
    expectedRevision: string,
    content: string,
  ): Promise<PiPromptFileSnapshot> {
    return await invoke("replace_pi_prompt_file", {
      kind,
      expectedRevision,
      content,
    });
  },

  async deletePiPromptFile(
    kind: PiPromptFileKind,
    expectedRevision: string,
  ): Promise<boolean> {
    return await invoke("delete_pi_prompt_file", { kind, expectedRevision });
  },

  async listPiPromptTemplates(): Promise<PiPromptTemplate[]> {
    return await invoke("list_pi_prompt_templates");
  },

  async upsertPiPromptTemplate(
    slug: string,
    expectedRevision: string,
    content: string,
    originalSlug?: string,
  ): Promise<PiPromptTemplate> {
    return await invoke("upsert_pi_prompt_template", {
      slug,
      originalSlug: originalSlug ?? null,
      expectedRevision,
      content,
    });
  },

  async deletePiPromptTemplate(
    slug: string,
    expectedRevision: string,
  ): Promise<boolean> {
    return await invoke("delete_pi_prompt_template", {
      slug,
      expectedRevision,
    });
  },
};
