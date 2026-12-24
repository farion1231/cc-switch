import { useManagedAuth } from "./useManagedAuth";

/** 小浣熊官方账号 OAuth（授权页 + loopback 回调 / 粘贴回调链接）认证 Hook。 */
export function useRaccoonOauth() {
  return useManagedAuth("raccoon_oauth");
}
