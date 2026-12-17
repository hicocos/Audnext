import { useEffect, useRef, useState } from "react";
import { RefreshCw, Trash2 } from "lucide-react";
import { CopyButton, GlassButton, GlassModal, GlassSwitch, GlassTabs } from "@/components/glass";
import { useApp } from "@/contexts/AppContext";
import { useToast } from "@/contexts/ToastContext";
import { useActionResult } from "@/hooks/useActionResult";
import { ApiError, describeError } from "@/lib/api";
import { formatFullDateTime } from "@/lib/format";
import { guideDraft, guideIssues, sameGuide } from "@/lib/mediaNotice";
import type { InstalledPlugin } from "@/lib/types";
import { MediaPolicy } from "./MediaPolicy";
import { GuidePreview, MediaSettings } from "./MediaSettings";

import { CatalogEndpoints } from "./CatalogEndpoints";

interface Props {
  plugin: InstalledPlugin;
  listener: boolean;
  guideFirst: boolean;
  close: () => void;
  onSaved: (saved: InstalledPlugin) => void;
  onUpdate: () => void;
  onUninstall: () => void;
  onCheck: () => void;
}

type View = "package" | "settings";

export function PluginDetails({
  plugin,
  listener,
  guideFirst,
  close,
  onSaved,
  onUpdate,
  onUninstall,
  onCheck,
}: Props) {
  const { accountRequest, syncSite } = useApp();
  const { notify } = useToast();
  const withSettings = !!plugin.media && !plugin.media.playback.includes("web");
  const [view, setView] = useState<View>(guideFirst && withSettings ? "settings" : "package");
  const [draft, setDraft] = useState(() => guideDraft(plugin.settings));
  const [busy, setBusy] = useState(false);
  const [reading, setReading] = useState(false);
  const [downloadChange, setDownloadChange] = useState(false);
  const [discard, setDiscard] = useState<() => void>();
  const [showPreview, setShowPreview] = useState(false);
  const [error, setError] = useState("");
  const alert = useRef<HTMLParagraphElement>(null);
  const [result, report] = useActionResult();
  const [stale, setStale] = useState(false);
  const paused = !!plugin.settings?.downloads_disabled;
  const dirty = !sameGuide(draft, guideDraft(plugin.settings));
  const protectedPolicy = !!plugin.media && plugin.enabled;
  const invalid = Object.values(guideIssues(draft))[0];
  const editing = view === "settings";
  const blocked = busy || reading;
  useEffect(() => {
    if (error && !blocked && !downloadChange) alert.current?.scrollIntoView({ block: "nearest" });
  }, [error, blocked, downloadChange]);
  useEffect(() => {
    if (!dirty) return;
    const caution = (e: BeforeUnloadEvent) => {
      e.preventDefault();
      e.returnValue = true;
    };
    window.addEventListener("beforeunload", caution);
    return () => window.removeEventListener("beforeunload", caution);
  }, [dirty]);

  function guard(next: () => void) {
    if (blocked) return;
    if (dirty) setDiscard(() => next);
    else next();
  }

  async function reload() {
    setBusy(true);
    try {
      const data = await accountRequest<{ items: InstalledPlugin[] }>("/admin/plugin-packages");
      const latest = data.items.find((item) => item.id === plugin.id);
      if (!latest) {
        notify("此插件已卸载，请刷新插件列表。", "info");
        close();
        return;
      }
      setDraft(guideDraft(latest.settings));
      setStale(false);
      setError("");
      onSaved(latest);
    } catch (e) {
      setError(describeError(e));
    } finally {
      setBusy(false);
    }
  }

  async function save(kind: "guide" | "downloads") {
    if (blocked || stale || (kind === "guide" && (invalid || !dirty))) return;
    setBusy(true);
    setError("");
    try {
      const settings = kind === "guide" ? guideDraft(draft) : { downloads_disabled: !paused };
      const saved = await accountRequest<InstalledPlugin>(
        "/admin/plugin-packages/" + plugin.id + "/settings",
        "PUT",
        { expected_revision: plugin.revision, settings },
      );
      if (saved.enabled) syncSite({});
      setDraft(guideDraft(saved.settings));
      onSaved(saved);
      if (kind === "guide") report("success");
      else notify(paused ? "已恢复插件原有的下载规则" : "已保存暂停下载设置", "success");
    } catch (e) {
      setError(describeError(e));
      if (e instanceof ApiError && [404, 409].includes(e.status)) setStale(true);
    } finally {
      setDownloadChange(false);
      setBusy(false);
    }
  }

  return (
    <>
      <GlassModal
        open
        onClose={() => guard(close)}
        title={plugin.name}
        subtitle={plugin.author + " · v" + plugin.version + " · " + (plugin.enabled ? "运行中" : "已停用")}
        size={editing ? "lg" : "md"}
        className={editing ? "plugin-guide-panel" : "plugin-detail-panel"}
        footer={
          editing && (
            <>
              <span className="mr-auto hidden sm:inline text-xs text-[var(--ink-muted)]">
                {invalid
                  ? "请检查标记的字段"
                  : dirty
                    ? "有未保存的修改"
                    : plugin.enabled
                      ? "配置已生效"
                      : "插件停用中，保存不会启用"}
              </span>
              <GlassButton
                className="guide-preview-trigger"
                disabled={blocked || !!invalid}
                onClick={() => setShowPreview(true)}
              >
                预览
              </GlassButton>
              <GlassButton
                disabled={blocked || !dirty}
                variant="ghost"
                onClick={() => {
                  setDraft(guideDraft(plugin.settings));
                  if (!stale) setError("");
                }}
              >
                撤销修改
              </GlassButton>
              <GlassButton
                variant="tinted"
                disabled={!dirty || !!invalid || reading || stale}
                loading={busy}
                pendingLabel="保存中"
                result={result}
                successLabel="已保存"
                onClick={() => void save("guide")}
              >
                保存提示
              </GlassButton>
            </>
          )
        }
      >
        <div className="space-y-4 text-sm [overflow-wrap:anywhere]">
          {withSettings && (
            <GlassTabs
              value={view}
              onChange={(next) => {
                if (!blocked) setView(next);
              }}
              className="w-full"
              ariaLabel="插件详情"
              items={[
                { value: "package", label: "权限与版本" },
                { value: "settings", label: "网页引导", badge: dirty ? "未保存" : undefined },
              ]}
            />
          )}
          {error && (
            <div className="space-y-2">
              <p ref={alert} role="alert" className="text-sm text-[var(--danger)]">
                {error}
              </p>
              {stale && (
                <GlassButton size="sm" disabled={busy} onClick={() => guard(() => void reload())}>
                  重新读取
                </GlassButton>
              )}
            </div>
          )}
          {view === "package" && (
            <div className="space-y-4">
              <p className="text-[var(--ink-secondary)]">{plugin.description}</p>
              {plugin.media ? (
                <>
                  <MediaPolicy media={plugin.media} listener={listener} downloadsDisabled={paused} />
                  {!!plugin.media.download.length && (
                    <div className="space-y-1.5 rounded-2xl glass-surface-subtle p-4">
                      <GlassSwitch
                        checked={paused}
                        label="暂停音频下载"
                        description={
                          paused
                            ? "暂停所有渠道的音频下载，在线收听不受影响。"
                            : "可进一步关闭所有渠道的下载，不改变播放权限。"
                        }
                        disabled={blocked || dirty || stale}
                        onChange={() => setDownloadChange(true)}
                      />
                      {dirty && (
                        <p className="text-xs text-[var(--ink-muted)]">
                          先保存或撤销网页引导修改，再调整下载限制。
                        </p>
                      )}
                      {!plugin.enabled && (
                        <p className="text-xs text-[var(--ink-muted)]">设置将在插件启用后生效。</p>
                      )}
                    </div>
                  )}
                </>
              ) : (
                <>
                  <div>
                    <h3 className="text-xs font-semibold mb-1">权限边界</h3>
                    <p className="text-xs text-[var(--ink-muted)]">
                      只读扩展仅可查询调用者有权限访问的已发布书目。调用接口时需要 Audnext 原生 Bearer
                      访问令牌，网页登录状态和 Audiobookshelf 凭据均不适用。
                    </p>
                  </div>
                  <div>
                    <h3 className="text-xs font-semibold mb-2">已注册扩展端点</h3>
                    <CatalogEndpoints plugin={plugin} />
                  </div>
                </>
              )}
              <div className="space-y-1 text-xs text-[var(--ink-muted)]">
                <p>
                  插件 ID · <code className="select-text">{plugin.id}</code>
                </p>
                {plugin.updated_at && <p>最近变更 · {formatFullDateTime(plugin.updated_at)}</p>}
                <div className="flex flex-wrap gap-2 items-center justify-between">
                  <p>清单 SHA-256</p>
                  <CopyButton value={plugin.digest} variant="ghost" size="sm">
                    复制摘要
                  </CopyButton>
                </div>
                <code className="block select-text break-all">{plugin.digest}</code>
              </div>
              <div className="flex flex-wrap gap-2 pt-3 border-t border-[var(--glass-border-subtle)]">
                {plugin.media && !plugin.enabled && (
                  <GlassButton
                    size="sm"
                    variant="tinted"
                    disabled={blocked || stale}
                    onClick={() => guard(onCheck)}
                  >
                    启用前检查
                  </GlassButton>
                )}
                <GlassButton
                  variant="glass"
                  size="sm"
                  disabled={blocked || stale}
                  onClick={() => guard(onUpdate)}
                >
                  <RefreshCw size={14} aria-hidden="true" /> 更新插件
                </GlassButton>
                <GlassButton
                  variant="danger"
                  size="sm"
                  disabled={blocked || protectedPolicy || stale}
                  onClick={() => guard(onUninstall)}
                >
                  <Trash2 size={14} aria-hidden="true" /> 卸载插件
                </GlassButton>
              </div>
              {protectedPolicy && <p className="text-xs text-[var(--ink-muted)]">卸载前请先停用媒体策略。</p>}
            </div>
          )}
          {editing && (
            <MediaSettings
              key={plugin.revision}
              pluginId={plugin.id}
              draft={draft}
              message={plugin.media?.message ?? ""}
              onChange={(d) => {
                report();
                setDraft(d);
                if (!stale) setError("");
              }}
              busy={busy}
              onReading={setReading}
            />
          )}
        </div>
      </GlassModal>
      {showPreview && (
        <GlassModal open onClose={() => setShowPreview(false)} title="网页引导预览" size="sm">
          <GuidePreview draft={draft} message={plugin.media?.message ?? ""} />
        </GlassModal>
      )}
      {downloadChange && (
        <GlassModal
          open
          title={paused ? "恢复原有下载规则" : "暂停音频下载"}
          onClose={() => !busy && setDownloadChange(false)}
          size="sm"
          footer={
            <>
              <GlassButton disabled={busy} onClick={() => setDownloadChange(false)}>
                取消
              </GlassButton>
              <GlassButton variant="tinted" loading={busy} onClick={() => void save("downloads")}>
                确认保存
              </GlassButton>
            </>
          }
        >
          <p className="text-sm leading-relaxed">
            {plugin.enabled ? "保存后立即生效。" : "保存不会启用插件。启用时，"}
            {paused
              ? "符合插件规则且有书库下载权限的用户将可下载音频。"
              : "所有客户端都将停止接收新的下载请求。已保存文件和已开始的传输不受影响。"}
          </p>
        </GlassModal>
      )}
      {discard && (
        <GlassModal
          open
          onClose={() => setDiscard(undefined)}
          title="放弃未保存的修改？"
          size="sm"
          footer={
            <>
              <GlassButton
                onClick={() => {
                  setDiscard(undefined);
                  setView("settings");
                }}
              >
                继续编辑
              </GlassButton>
              <GlassButton
                variant="danger"
                onClick={() => {
                  setDiscard(undefined);
                  setDraft(guideDraft(plugin.settings));
                  discard();
                }}
              >
                放弃修改
              </GlassButton>
            </>
          }
        >
          <p className="text-sm">当前网页引导还没有保存。放弃后将保留上次保存的内容。</p>
        </GlassModal>
      )}
    </>
  );
}
