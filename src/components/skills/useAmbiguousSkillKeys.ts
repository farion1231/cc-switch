import { useMemo } from "react";
import type { DiscoverableSkill } from "@/lib/api/skills";
import { GITHUB_HOST } from "./repoUrl";

// 按搜索前的完整列表判断同一仓库内的同名 Skill，避免筛选后路径消失。
export function useAmbiguousSkillKeys(
  skills: DiscoverableSkill[] | null | undefined,
) {
  return useMemo(() => {
    const firstKeys = new Map<string, string>();
    const ambiguous = new Set<string>();
    for (const skill of skills ?? []) {
      const id =
        `${skill.repoHost || GITHUB_HOST}/${skill.repoOwner}/${skill.repoName}:${skill.name}`.toLowerCase();
      const first = firstKeys.get(id);
      if (first === undefined) {
        firstKeys.set(id, skill.key);
      } else {
        ambiguous.add(first);
        ambiguous.add(skill.key);
      }
    }
    return ambiguous;
  }, [skills]);
}
