/**
 * 全局出站代理设置组件
 *
 * 提供配置全局代理的输入界面，支持用户名密码认证。
 */

import { useState, useEffect, useMemo } from "react";
import { useTranslation } from "react-i18next";
import { Input } from "@/components/ui/input";
import { Button } from "@/components/ui/button";
import { HoverTip } from "@/components/ui/hover-tip";
import { Loader2, TestTube2, Search, Eye, EyeOff, X } from "lucide-react";
import {
  useGlobalProxyUrl,
  useSetGlobalProxyUrl,
  useTestProxy,
  useScanProxies,
  type DetectedProxy,
} from "@/hooks/useGlobalProxy";
import {
  extractProxyAuth,
  hasProxyCredentialsAndHost,
  mergeProxyAuth,
} from "@/lib/proxyUrl";

export function GlobalProxySettings() {
  const { t } = useTranslation();
  const { data: savedUrl, isLoading } = useGlobalProxyUrl();
  const setMutation = useSetGlobalProxyUrl();
  const testMutation = useTestProxy();
  const scanMutation = useScanProxies();

  const [url, setUrl] = useState("");
  const [username, setUsername] = useState("");
  const [password, setPassword] = useState("");
  const [showPassword, setShowPassword] = useState(false);
  const [dirty, setDirty] = useState(false);
  const [detected, setDetected] = useState<DetectedProxy[]>([]);

  // 计算完整 URL（含认证信息）
  const fullUrl = useMemo(
    () => mergeProxyAuth(url, username, password),
    [url, username, password],
  );

  // 同步远程配置
  useEffect(() => {
    if (savedUrl !== undefined) {
      const {
        baseUrl,
        username: u,
        password: p,
      } = extractProxyAuth(savedUrl || "");
      setUrl(baseUrl);
      setUsername(u);
      setPassword(p);
      setDirty(false);
    }
  }, [savedUrl]);

  const handleSave = async () => {
    // 回车保存不会先触发失焦，同一次事件内要使用刚拆出的凭据。
    const typed = splitAddressCredentials(url);
    await setMutation.mutateAsync(
      typed
        ? mergeProxyAuth(typed.baseUrl, typed.username, typed.password)
        : fullUrl,
    );
    setDirty(false);
  };

  const handleTest = async () => {
    if (fullUrl) {
      await testMutation.mutateAsync(fullUrl);
    }
  };

  const handleScan = async () => {
    const result = await scanMutation.mutateAsync();
    setDetected(result);
  };

  const handleSelect = (proxyUrl: string) => {
    const parts = extractProxyAuth(proxyUrl);
    setUrl(parts.baseUrl);
    setUsername(parts.username);
    setPassword(parts.password);
    setDirty(true);
    setDetected([]);
    return parts;
  };

  const splitAddressCredentials = (next: string) => {
    if (!hasProxyCredentialsAndHost(next)) return;
    setShowPassword(false);
    return handleSelect(next);
  };

  const handleClear = () => {
    setUrl("");
    setUsername("");
    setPassword("");
    setDirty(true);
  };

  const handleKeyDown = (e: React.KeyboardEvent) => {
    if (e.key === "Enter" && dirty && !setMutation.isPending) {
      handleSave();
    }
  };

  // 只在首次加载且无数据时显示加载状态
  if (isLoading && savedUrl === undefined) {
    return (
      <div className="flex items-center justify-center p-4">
        <Loader2 className="h-5 w-5 animate-spin text-fg-2" />
      </div>
    );
  }

  return (
    <div className="space-y-3">
      {/* 描述 */}
      <p className="text-sm text-fg-2">{t("settings.globalProxy.hint")}</p>

      {/* 代理地址输入框和按钮 */}
      <div className="flex gap-2">
        <Input
          placeholder="http://127.0.0.1:7890 / socks5://127.0.0.1:1080"
          value={url}
          onChange={(e) => {
            setUrl(e.target.value);
            setDirty(true);
          }}
          onPaste={(e) => {
            const pasted = e.clipboardData
              .getData("text")
              .replace(/[\r\n]+/g, "");
            const start =
              e.currentTarget.selectionStart ?? e.currentTarget.value.length;
            const end =
              e.currentTarget.selectionEnd ?? e.currentTarget.value.length;
            const next =
              e.currentTarget.value.slice(0, start) +
              pasted +
              e.currentTarget.value.slice(end);
            if (splitAddressCredentials(next)) {
              e.preventDefault();
            }
          }}
          onBlur={(e) => {
            splitAddressCredentials(e.target.value);
          }}
          onKeyDown={handleKeyDown}
          className="font-mono text-sm flex-1"
        />
        <HoverTip content={t("settings.globalProxy.scan")}>
          <Button
            variant="outline"
            size="icon"
            disabled={scanMutation.isPending}
            onClick={handleScan}
            aria-label={t("settings.globalProxy.scan")}
          >
            {scanMutation.isPending ? (
              <Loader2 className="h-4 w-4 animate-spin" />
            ) : (
              <Search className="h-4 w-4" />
            )}
          </Button>
        </HoverTip>
        <HoverTip content={t("settings.globalProxy.test")}>
          <Button
            variant="outline"
            size="icon"
            disabled={!fullUrl || testMutation.isPending}
            onClick={handleTest}
            aria-label={t("settings.globalProxy.test")}
          >
            {testMutation.isPending ? (
              <Loader2 className="h-4 w-4 animate-spin" />
            ) : (
              <TestTube2 className="h-4 w-4" />
            )}
          </Button>
        </HoverTip>
        <HoverTip content={t("settings.globalProxy.clear")}>
          <Button
            variant="outline"
            size="icon"
            disabled={!url && !username && !password}
            onClick={handleClear}
            aria-label={t("settings.globalProxy.clear")}
          >
            <X className="h-4 w-4" />
          </Button>
        </HoverTip>
        <Button
          onClick={handleSave}
          disabled={!dirty || setMutation.isPending}
          size="sm"
        >
          {setMutation.isPending && (
            <Loader2 className="h-4 w-4 animate-spin" />
          )}
          {t("common.save")}
        </Button>
      </div>

      {/* 认证信息：用户名 + 密码（可选） */}
      <div className="flex gap-2">
        <Input
          placeholder={t("settings.globalProxy.username")}
          value={username}
          onChange={(e) => {
            setUsername(e.target.value);
            setDirty(true);
          }}
          onKeyDown={handleKeyDown}
          className="font-mono text-sm flex-1"
        />
        <div className="relative flex-1">
          <Input
            type={showPassword ? "text" : "password"}
            placeholder={t("settings.globalProxy.password")}
            value={password}
            onChange={(e) => {
              setPassword(e.target.value);
              setDirty(true);
            }}
            onKeyDown={handleKeyDown}
            className="font-mono text-sm pr-10"
          />
          <Button
            type="button"
            variant="ghost"
            size="icon"
            className="absolute right-0 top-0 h-full px-3 hover:bg-transparent"
            onClick={() => setShowPassword(!showPassword)}
            tabIndex={-1}
          >
            {showPassword ? (
              <EyeOff className="h-4 w-4 text-fg-2" />
            ) : (
              <Eye className="h-4 w-4 text-fg-2" />
            )}
          </Button>
        </div>
      </div>

      {/* 扫描结果 */}
      {detected.length > 0 && (
        <div className="flex flex-wrap gap-2">
          {detected.map((p) => (
            <Button
              key={p.url}
              variant="secondary"
              size="sm"
              onClick={() => handleSelect(p.url)}
              className="font-mono text-xs"
            >
              {p.url}
            </Button>
          ))}
        </div>
      )}
    </div>
  );
}
