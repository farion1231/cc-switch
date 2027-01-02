import {
  createContext,
  useContext,
  useRef,
  useState,
  type PropsWithChildren,
} from "react";
import type { DiscoverableSkill } from "@/lib/api/skills";
import type { AppId } from "@/lib/api/types";

export type SkillInstallTask = {
  skill: DiscoverableSkill;
  targets: AppId[];
  phase:
    | "waiting"
    | "installing"
    | "enabling"
    | "success"
    | "partial"
    | "failed";
  installedId?: string;
  failedApps?: AppId[];
  error?: string;
};

export interface WriteFailure {
  desired: boolean;
  error: string;
}

// 侧栏切页会卸载 Skills。队列、串行执行链和失败记录跟随窗口，不写入磁盘。
function useSessionState() {
  const [tasks, setTasks] = useState(() => new Map<string, SkillInstallTask>());
  const [fails, setFails] = useState<Record<string, WriteFailure>>({});
  const active = useRef(new Set<string>());
  const tail = useRef(Promise.resolve());
  return { tasks, setTasks, active, tail, fails, setFails };
}

const Session = createContext<ReturnType<typeof useSessionState> | null>(null);

export function SkillInstallSessionProvider({ children }: PropsWithChildren) {
  const session = useSessionState();
  return <Session.Provider value={session}>{children}</Session.Provider>;
}

export function useSkillInstallSession() {
  const session = useContext(Session);
  if (!session) throw new Error("Missing SkillInstallSessionProvider");
  return session;
}
