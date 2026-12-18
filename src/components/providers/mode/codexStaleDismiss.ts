/**
 * 关掉的是哪一代 Codex 旧模型列表提示（后端的 staleRevision）。
 *
 * 供应商页用应用 id 做 key，离开 Codex 会卸掉面板。记在这里，切到别的应用再回来
 * 还是关掉的。目录或登录换了代，revision 不同，提示重新出现。
 * 不写入 acknowledge：那条只给看不到进程时的提示用。
 */
let dismissedRevision: string | null = null;

export function readDismissedCodexStaleRevision(): string | null {
  return dismissedRevision;
}

export function dismissCodexStaleRevision(revision: string): void {
  dismissedRevision = revision;
}

export function resetDismissedCodexStaleRevision(): void {
  dismissedRevision = null;
}
