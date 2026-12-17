import { useEffect, useState } from "react";
import { Headphones, RefreshCw, Server, ShieldCheck } from "lucide-react";
import { CopyButton, GlassButton, GlassModal, InfoCallout } from "@/components/glass";
import { useApp } from "@/contexts/AppContext";
import { useToast } from "@/contexts/ToastContext";
import { ApiError, describeError } from "@/lib/api";
import { packagePath } from "@/lib/pluginLoader";
import type { InstalledPlugin, MediaChannel, PluginMedia, PluginReadiness } from "@/lib/types";

const names: Record<MediaChannel, string> = {
  web: "网页",
  public_api: "公开入口的原生令牌",
  app: "持证 App",
  bound_app: "设备证书与令牌匹配的 App",
  audiobookshelf: "Audiobookshelf",
};

export function channels(list: MediaChannel[]) {
  return list.map((item) => names[item]).join("、") || "全部关闭";
}

interface PolicyProps {
  media: PluginMedia;
  listener: boolean;
  downloadsDisabled?: boolean;
}

export function MediaPolicy({ media, listener, downloadsDisabled }: PolicyProps) {
  const bound = media.playback.includes("bound_app") || media.download.includes("bound_app");
  const needsCertificate = media.playback.every((channel) => channel === "app" || channel === "bound_app");
  return (
    <div className="space-y-3 text-sm">
      <div className="rounded-2xl glass-surface-subtle p-4 space-y-3">
        <h3 className="flex items-center gap-2 text-[var(--ink-primary)] font-semibold">
          <ShieldCheck size={17} className="text-[var(--accent)]" aria-hidden="true" />
          全站媒体权限
        </h3>
        <dl className="grid grid-cols-[auto_minmax(0,1fr)] gap-x-4 gap-y-2 text-[var(--ink-secondary)]">
          <dt>播放</dt>
          <dd>{channels(media.playback)}</dd>
          <dt>下载</dt>
          <dd>{downloadsDisabled ? "本站已暂停下载" : channels(media.download)}</dd>
          <dt>原始音轨</dt>
          <dd>{media.active_session ? "需要本设备的有效播放会话" : "按书库播放权限读取"}</dd>
        </dl>
        <p className="text-xs leading-relaxed text-[var(--ink-secondary)]">
          书库权限仍然有效。启用后会结束不符合规则或来源未知的播放会话，保留收听进度。
          {bound && (
            <>
              {" "}
              证书主题须为 <code>CN=设备 UUID</code>，与登录令牌对应的设备一致。
            </>
          )}
        </p>
      </div>
      {(media.playback.includes("audiobookshelf") || media.download.includes("audiobookshelf")) && (
        <InfoCallout title="Audiobookshelf 客户端">
          请在插件中心启用 Audiobookshelf 兼容层，使用站点地址加 /abs 连接，无需设备证书。播放和下载分别按书库授权。
        </InfoCallout>
      )}
      {!listener && needsCertificate && media.playback.length > 0 && (
        <InfoCallout tone="warning" title="未配置 App 入口">
          本节点还没有 App 入口。启用前请先配置双向 TLS，并用实际设备试播。
        </InfoCallout>
      )}
    </div>
  );
}

export function RiskConsent({
  checked,
  onChange,
  disabled,
}: {
  checked: boolean;
  onChange: (checked: boolean) => void;
  disabled?: boolean;
}) {
  return (
    <label className="plugin-risk">
      <input
        type="checkbox"
        checked={checked}
        disabled={disabled}
        onChange={(e) => onChange(e.currentTarget.checked)}
      />
      <span>我已知晓，所有账号都可能无法播放</span>
    </label>
  );
}

interface CheckProps {
  plugin: InstalledPlugin;
  close: () => void;
  onRefresh: () => void;
  onEnabled: () => void;
}

const composeExample = [
  "COMPOSE_FILE=compose.yaml:deploy/docker/compose.app.yaml",
  "AB_APP_TRUST_DIR=/srv/audnext/app-trust",
  "AB_APP_PORT=8444",
].join("\n");

function TrialInstructions({ bound }: { bound: boolean }) {
  return (
    <details className="plugin-disclosure">
      <summary>如何完成 App 试播</summary>
      <div className="space-y-3 leading-relaxed text-[var(--ink-secondary)]">
        <ol className="list-decimal pl-5 space-y-2">
          <li>
            保持插件停用。在独立的 App 入口配置双向 TLS，加载设备 CA 证书和有效的吊销列表。请勿上传私钥。
          </li>
          <li>
            在支持客户端证书的 App 中登录。
            {bound ? "核对设备 UUID，并为设备签发 CN 与该 UUID 完全一致的证书。" : "为设备签发客户端证书。"}
            将证书装入对应设备，连接 App 入口。
          </li>
          <li>选择有收听权限的有声书，听一小段并同步进度。回到这里点击「重新检查」，无需先打开限制。</li>
        </ol>
        <details className="plugin-disclosure">
          <summary>Docker Compose 入口示例</summary>
          <div className="space-y-2 text-xs leading-relaxed">
            <p>
              把公开的 ca.pem 和 crl.pem 放在独立目录。按实际路径与端口修改项目的 .env，已有 COMPOSE_FILE
              时追加配置文件，保留原有条目。
            </p>
            <pre className="select-text whitespace-pre-wrap break-all rounded-xl glass-surface-subtle p-3">
              {composeExample}
            </pre>
            <CopyButton value={composeExample} size="sm" variant="subtle">
              复制配置示例
            </CopyButton>
            <p>
              在项目目录执行 <code>docker compose up -d</code>。App
              使用与网页相同的主机名和新端口。默认只绑定本机，远程访问请为该端口配置 TCP 透传。
            </p>
            <p>
              更新吊销列表后，运行 <code>docker compose restart edge</code> 重新载入。该操作会短暂中断连接。
            </p>
          </div>
        </details>
      </div>
    </details>
  );
}

export function EnableCheck({ plugin, close, onRefresh, onEnabled }: CheckProps) {
  const { accountRequest, syncSite } = useApp();
  const { notify } = useToast();
  const [readiness, setReadiness] = useState<PluginReadiness>();
  const [attempt, setAttempt] = useState(0);
  const [error, setError] = useState("");
  const [busy, setBusy] = useState(false);
  const [accepted, setAccepted] = useState(false);
  const [stale, setStale] = useState(false);
  const path = packagePath + "/" + plugin.id;
  const needsApp = !plugin.media?.playback.includes("web");
  const allowsAbs = plugin.media?.playback.includes("audiobookshelf");
  const empty = !plugin.media?.playback.length;
  useEffect(() => {
    const controller = new AbortController();
    const { signal } = controller;
    setError("");
    setReadiness(undefined);
    setAccepted(false);
    void accountRequest<PluginReadiness>(path + "/readiness", "GET", undefined, undefined, signal)
      .then((data) => {
        if (signal.aborted) return;
        if (data.revision !== plugin.revision) {
          setStale(true);
          setError("插件已在其他页面变更，请刷新列表后重新检查。");
        } else setReadiness(data);
      })
      .catch((e) => {
        if (!signal.aborted) {
          setStale(e instanceof ApiError && e.status === 404);
          setError(describeError(e));
        }
      });
    return () => controller.abort();
  }, [accountRequest, path, plugin.revision, attempt]);

  const disabled = !readiness || !!readiness.conflict || (readiness.needs_confirmation && !accepted) || stale;
  async function enable() {
    if (busy || disabled) return;
    setError("");
    setBusy(true);
    try {
      await accountRequest(path, "PUT", {
        enabled: true,
        expected_revision: plugin.revision,
        ...(readiness?.needs_confirmation && accepted ? { confirm_access_risk: true } : {}),
      });
      syncSite({});
      notify(plugin.name + "已启用", "success");
      onEnabled();
    } catch (e) {
      if (e instanceof ApiError && e.code === "PLUGIN_PLAYBACK_UNVERIFIED") {
        setAttempt((n) => n + 1);
      } else if (!(e instanceof ApiError) || e.status >= 500) {
        // A dropped response does not imply a failed write. Reconcile with a
        // read, never repeat a state-changing request or reuse the consent.
        setAccepted(false);
        setStale(true);
        syncSite({});
        try {
          const list = await accountRequest<{ items: InstalledPlugin[] }>(packagePath);
          const latest = list.items.find((item) => item.id === plugin.id);
          if (latest?.enabled) {
            notify("已重新核对，服务器当前显示该插件已启用。", "info");
            onEnabled();
          } else {
            setError("未收到启用回执。服务器当前未启用此插件，请刷新列表后重新检查。");
          }
        } catch {
          setError("暂时无法确认启用结果。请恢复连接并刷新列表，核对当前状态。");
        }
      } else {
        setError(describeError(e));
        if (e instanceof ApiError && [404, 409].includes(e.status)) setStale(true);
      }
    } finally {
      setBusy(false);
    }
  }

  return (
    <GlassModal
      open
      onClose={() => !busy && close()}
      title="启用前检查"
      subtitle={plugin.name}
      footer={
        <>
          <GlassButton disabled={busy} onClick={close}>
            取消
          </GlassButton>
          {stale || readiness?.conflict ? (
            <GlassButton variant="tinted" onClick={onRefresh}>
              刷新列表
            </GlassButton>
          ) : (
            <GlassButton
              variant={readiness?.needs_confirmation ? "danger" : "tinted"}
              disabled={disabled}
              onClick={() => void enable()}
              loading={busy}
              pendingLabel="启用中"
            >
              确认启用
            </GlassButton>
          )}
        </>
      }
    >
      <div className="space-y-4 text-sm [overflow-wrap:anywhere]">
        {!readiness && !error && <p role="status">正在检查入口、收听记录与会话…</p>}
        {readiness && (
          <>
            <section className="space-y-3" aria-label="启用条件">
              <div className="flex items-center justify-between gap-2">
                <h3 className="font-semibold">客户端准备情况</h3>
                <GlassButton
                  size="sm"
                  variant="ghost"
                  disabled={busy}
                  onClick={() => setAttempt((n) => n + 1)}
                >
                  <RefreshCw size={14} aria-hidden="true" /> 重新检查
                </GlassButton>
              </div>
              <ul className="plugin-checks">
                <li>
                  <Server size={17} aria-hidden="true" />
                  <span>
                    {allowsAbs
                      ? "Audiobookshelf 使用站点地址加 /abs，无需设备证书"
                      : readiness.app_listener
                        ? "本节点已配置 App 入口"
                        : "本节点未配置 App 入口"}
                  </span>
                </li>
                <li>
                  <Headphones size={17} aria-hidden="true" />
                  <span>
                    {readiness.recent_playback
                      ? "近 24 小时有符合新规则的收听记录"
                      : "近 24 小时没有符合新规则的收听记录"}
                  </span>
                </li>
              </ul>
            </section>
            {readiness.conflict ? (
              <InfoCallout tone="warning" title="已有媒体策略正在运行">
                请先检查并停用 {readiness.conflict}。同一时间只能启用一项媒体策略。
              </InfoCallout>
            ) : readiness.needs_confirmation ? (
              <InfoCallout tone="warning" title={empty ? "此策略将关闭所有播放渠道" : "可能导致全站无法播放"}>
                {empty
                  ? "即使已配置 App 入口，所有设备也无法收听。"
                  : allowsAbs
                    ? "请确认已启用 Audiobookshelf 兼容层，并用普通读者账号试播和同步进度。"
                    : !readiness.app_listener && readiness.recent_playback
                      ? "收听记录可能来自其他节点或旧入口。请先确认当前 App 入口仍可使用。"
                      : "建议先用允许的客户端试播并同步进度，再重新检查。仅登录或打开书目不会产生收听记录。"}
              </InfoCallout>
            ) : (
              <InfoCallout tone="success" title="未发现播放渠道冲突">
                {needsApp
                  ? "已检测到收听记录，仍请确认用户能通过当前入口访问 App。"
                  : "本策略保留网页播放，仍需书库授权。"}
              </InfoCallout>
            )}
            <section className="rounded-2xl glass-surface-subtle p-4 space-y-2">
              <h3 className="font-semibold">对全站的影响</h3>
              <p>
                网页播放将{readiness.web_playback ? "保留" : "关闭"}，网页音频下载将
                {readiness.web_download ? "保留" : "关闭"}。
              </p>
              <p className="text-[var(--ink-secondary)]">
                预计结束 <strong>{readiness.sessions_to_close}</strong> 个活跃播放会话，释放{" "}
                <strong>{readiness.leases_to_release}</strong> 个下载名额。
              </p>
              <p className="text-xs leading-relaxed text-[var(--ink-secondary)]">
                包括管理员在内的所有账号都会受到影响。已保存的进度不变，已下载内容无法收回。
                {readiness.active_transfers > 0 &&
                  "已开始的 " + readiness.active_transfers + " 个下载传输可能继续完成。"}
              </p>
            </section>
            {needsApp && !empty && !allowsAbs && (
              <TrialInstructions bound={!!plugin.media?.playback.includes("bound_app")} />
            )}
            {readiness.needs_confirmation && !readiness.conflict && !stale && (
              <RiskConsent checked={accepted} onChange={setAccepted} disabled={busy} />
            )}
          </>
        )}
        {error && (
          <div className="space-y-2">
            <p role="alert" className="text-[var(--danger)]">
              {error}
            </p>
            {!stale && !readiness && (
              <GlassButton size="sm" onClick={() => setAttempt((n) => n + 1)}>
                重试检查
              </GlassButton>
            )}
          </div>
        )}
      </div>
    </GlassModal>
  );
}
