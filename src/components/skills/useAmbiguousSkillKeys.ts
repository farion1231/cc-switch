import { useMemo } from "react";
import type { DiscoverableSkill, InstalledSkill } from "@/lib/api/skills";
import { GITHUB_HOST } from "./repoUrl";

// 按搜索前的完整列表判断同一仓库内的同名 Skill，避免筛选后路径消失。
export function useAmbiguousSkillKeys(
  skills: (DiscoverableSkill | InstalledSkill)[] | null | undefined,
) {
  return useMemo(() => {
    const firstKeys = new Map<string, string>();
    const ambiguous = new Set<string>();
    for (const skill of skills ?? []) {
      if (!skill.repoOwner || !skill.repoName) continue;
      const key = "key" in skill ? skill.key : skill.id;
      const id =
        `${skill.repoHost || GITHUB_HOST}/${skill.repoOwner}/${skill.repoName}:${skill.name}`.toLowerCase();
      const first = firstKeys.get(id);
      if (first === undefined) {
        firstKeys.set(id, key);
      } else {
        ambiguous.add(first);
        ambiguous.add(key);
      }
    }
    return ambiguous;
  }, [skills]);
}
