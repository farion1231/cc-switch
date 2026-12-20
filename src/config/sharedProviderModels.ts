export interface SharedProviderModel {
  id: string;
  name: string;
}

/** Model list shared verbatim by the Hermes and OpenClaw TokenPlus presets. */
export function tokenPlusProviderModels(): SharedProviderModel[] {
  return [
    {
      id: "deepseek/deepseek-v4.1-flash-1017",
      name: "DeepSeek V4.1 Flash 1017",
    },
    { id: "z-ai/glm-5.3-flash", name: "GLM 5.3 Flash" },
    { id: "moonshot-ai/kimi-k3.1-pro", name: "Kimi K3.1 Pro" },
    { id: "minimax/m3.1-flash", name: "MiniMax M3.1 Flash" },
  ];
}
