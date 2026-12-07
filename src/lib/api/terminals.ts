import { invoke } from "@tauri-apps/api/core";

export interface TerminalAvailability {
  id: string;
  installed: boolean;
}

export function detectAvailableTerminals() {
  return invoke<TerminalAvailability[]>("detect_available_terminals");
}
