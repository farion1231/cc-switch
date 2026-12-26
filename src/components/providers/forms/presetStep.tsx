import { createContext, useContext } from "react";
import type { AppId, AuthCenterTarget } from "@/lib/api";

/**
 * 添加供应商分两步（v7）：先选预设，再填写。表单一直挂着（预设列表和填写状态都在表单里），
 * 选预设那一步由预设选择器画进 `host`，表单本身先藏起来。
 */
export interface PresetStepState {
  appId: AppId;
  step: "pick" | "form";
  setStep: (step: "pick" | "form") => void;
  /** 第 1 步的画布（添加页的内容区） */
  host: HTMLElement | null;
  /** 预设选择器挂上时登记；表单里没有选择器时外壳直接进第 2 步 */
  registerSelector: () => () => void;
  /** 点击官方登录预设时直接跳转到授权中心对应分区 */
  openAuthCenter?: (target: AuthCenterTarget) => void;
  /** 新手教程演示模式（纯内存展示，不读写本地配置也不持久化） */
  demoMode?: "pick" | "form";
}

export const PresetStepContext = createContext<PresetStepState | null>(null);

export const usePresetStep = () => useContext(PresetStepContext);
