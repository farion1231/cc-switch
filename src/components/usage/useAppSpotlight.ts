import { useState } from "react";

export function useAppSpotlight() {
  const [hovered, setHovered] = useState<string>();
  const [focused, setFocused] = useState<string>();
  const [pinned, setPinned] = useState<string>();

  return {
    active: hovered ?? focused ?? pinned,
    pinned,
    setHovered,
    setFocused,
    toggle(app: string) {
      setHovered(undefined);
      setFocused(undefined);
      setPinned((current) => (current === app ? undefined : app));
    },
  };
}

export type AppSpotlight = ReturnType<typeof useAppSpotlight>;
