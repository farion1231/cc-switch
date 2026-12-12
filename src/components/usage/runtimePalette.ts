import { APP_DISPLAY_NAME } from "@/components/shell/AppGlyph";
import type { AppId } from "@/lib/api";

export function isKnownRuntime(app: string): app is AppId {
  return Object.prototype.hasOwnProperty.call(APP_DISPLAY_NAME, app);
}

export function runtimeName(app: string): string {
  return isKnownRuntime(app) ? APP_DISPLAY_NAME[app] : app;
}

export function runtimeColor(app: string): string {
  let hash = 2166136261;
  for (let i = 0; i < app.length; i++) {
    hash = Math.imul(hash ^ app.charCodeAt(i), 16777619);
  }
  // Finalize the FNV-1a hash so similar IDs spread across the hue range.
  hash = Math.imul(hash ^ (hash >>> 16), 0x85ebca6b);
  hash = Math.imul(hash ^ (hash >>> 13), 0xc2b2ae35);
  const fraction = ((hash ^ (hash >>> 16)) >>> 0) / 2 ** 32;
  // Run from 78° through 360° to 20°, leaving the action orange clear.
  const hue = (78 + fraction * 302) % 360;
  return `oklch(var(--usage-app-lightness) var(--usage-app-chroma) ${hue.toFixed(1)})`;
}
