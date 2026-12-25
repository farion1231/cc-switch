/** Build one unified hunk, preserving matching lines for the shared diff viewer. */
export function buildTextDiff(before: string, after: string): string {
  const split = (text: string) =>
    text === "" ? [] : text.replace(/\r\n/g, "\n").split("\n");
  const oldLines = split(before);
  const newLines = split(after);
  const lines: string[] = [];
  let start = 0;
  while (
    start < oldLines.length &&
    start < newLines.length &&
    oldLines[start] === newLines[start]
  ) {
    lines.push(` ${oldLines[start++]}`);
  }
  let oldEnd = oldLines.length;
  let newEnd = newLines.length;
  while (
    oldEnd > start &&
    newEnd > start &&
    oldLines[oldEnd - 1] === newLines[newEnd - 1]
  ) {
    oldEnd--;
    newEnd--;
  }
  const oldCount = oldEnd - start;
  const newCount = newEnd - start;
  // shortcut: cap LCS work for large previews, use Myers if larger exact diffs are needed.
  if ((oldCount + 1) * (newCount + 1) > 250_000) {
    lines.push(...oldLines.slice(start, oldEnd).map((line) => `-${line}`));
    lines.push(...newLines.slice(start, newEnd).map((line) => `+${line}`));
  } else {
    const width = newCount + 1;
    const lengths = new Uint32Array((oldCount + 1) * width);
    for (let i = oldCount - 1; i >= 0; i--) {
      for (let j = newCount - 1; j >= 0; j--) {
        lengths[i * width + j] =
          oldLines[start + i] === newLines[start + j]
            ? 1 + lengths[(i + 1) * width + j + 1]
            : Math.max(
                lengths[(i + 1) * width + j],
                lengths[i * width + j + 1],
              );
      }
    }
    let i = 0;
    let j = 0;
    while (i < oldCount || j < newCount) {
      if (
        i < oldCount &&
        j < newCount &&
        oldLines[start + i] === newLines[start + j]
      ) {
        lines.push(` ${oldLines[start + i++]}`);
        j++;
      } else if (
        i < oldCount &&
        (j === newCount ||
          lengths[(i + 1) * width + j] >= lengths[i * width + j + 1])
      ) {
        lines.push(`-${oldLines[start + i++]}`);
      } else {
        lines.push(`+${newLines[start + j++]}`);
      }
    }
  }
  lines.push(...oldLines.slice(oldEnd).map((line) => ` ${line}`));
  return `@@ -1,${oldLines.length} +1,${newLines.length} @@\n${lines.join("\n")}`;
}
