import { CheckCircle2, FileArchive, FileJson, ShieldCheck } from "lucide-react";
import { CopyButton, InfoCallout } from "@/components/glass";
import type { InstalledPlugin, PluginInspection } from "@/lib/types";
import { CatalogEndpoints } from "./CatalogEndpoints";
import { MediaPolicy, RiskConsent, channels } from "./MediaPolicy";

export interface Review extends PluginInspection {
  raw: string;
  source: string;
}

interface Props {
  preview: Review;
  listener: boolean;
  accepted: boolean;
  setAccepted: (value: boolean) => void;
  allowExpansion: boolean;
  setAllowExpansion: (value: boolean) => void;
  saving: boolean;
}

function Digest({ label, digest }: { label: string; digest: string }) {
  return (
    <div className="space-y-1 text-xs text-[var(--ink-secondary)]">
      <div className="flex items-center gap-2 justify-between flex-wrap">
        <p className="font-medium">{label}</p>
        <CopyButton variant="ghost" size="sm" value={digest} aria-label={"复制摘要 · " + label}>
          复制摘要
        </CopyButton>
      </div>
      <code className="block break-all select-text">{digest}</code>
    </div>
  );
}

export function PluginReview({
  preview,
  listener,
  accepted,
  setAccepted,
  saving,
  allowExpansion,
  setAllowExpansion,
}: Props) {
  const { package: pkg, installed, action } = preview;
  const old = installed?.media;
  const media = pkg.media;
  const running = !!installed?.enabled && !!old;
  const change = preview.expansion;
  const Icon = preview.manifest_path ? FileArchive : FileJson;
  return (
    <div className="space-y-4">
      <div className="flex items-center gap-3">
        <div className="plugin-mark">
          <Icon size={23} aria-hidden="true" />
        </div>
        <div className="min-w-0">
          <h3 className="text-base font-bold text-[var(--ink-primary)]">
            <bdi>{pkg.name}</bdi>
          </h3>
          <p className="text-xs text-[var(--ink-muted)]">
            <bdi>{pkg.author}</bdi> ·{" "}
            {installed && installed.version !== pkg.version && "v" + installed.version + " → "}v{pkg.version}
          </p>
        </div>
      </div>
      <dl className="plugin-metadata">
        <dt>插件 ID</dt>
        <dd>
          <code>{pkg.id}</code>
        </dd>
        <dt>来源</dt>
        <dd>
          <bdi>{preview.source}</bdi>
          {preview.file_bytes !== undefined && (
            <span className="text-[var(--ink-muted)]"> · {preview.file_bytes.toLocaleString()} 字节</span>
          )}
        </dd>
        {preview.manifest_path && (
          <>
            <dt>ZIP 清单</dt>
            <dd>
              <bdi>{preview.manifest_path}</bdi>
            </dd>
          </>
        )}
      </dl>
      <p className="text-[var(--ink-secondary)]">
        <bdi>{pkg.description}</bdi>
      </p>
      {action === "unchanged" && (
        <InfoCallout tone="success" title="无需再次安装">
          <p role="status">已安装相同的插件包，无需重复安装。</p>
        </InfoCallout>
      )}
      {action === "version_conflict" && (
        <p role="alert" className="text-[var(--danger)]">
          当前已经是 v{installed?.version}，更新包版本号必须高于当前版本。
        </p>
      )}
      {action === "permission_conflict" && (
        <p role="alert" className="text-[var(--danger)]">
          更新不能改变插件权限类型。
        </p>
      )}
      {media ? (
        <>
          <MediaPolicy
            media={media}
            listener={listener}
            downloadsDisabled={installed?.settings?.downloads_disabled}
          />
          {old && action === "update" && (
            <InfoCallout
              tone={running ? "warning" : "info"}
              title={running ? "更新后立即生效" : "更新后保持停用"}
            >
              <div className="space-y-1">
                {channels(old.playback) !== channels(media.playback) && (
                  <p>原播放渠道 · {channels(old.playback)}</p>
                )}
                {channels(old.download) !== channels(media.download) && (
                  <p>原下载渠道 · {channels(old.download)}</p>
                )}
                {old.active_session !== media.active_session && <p>原始音轨的播放会话要求已变化。</p>}
                <p>新规则将替换当前规则。网页引导和本站的下载限制会保留。</p>
              </div>
            </InfoCallout>
          )}
          {change && (
            <div className="space-y-2">
              <InfoCallout tone="danger" title="此更新会扩大音频权限">
                {!!change.playback.length && <p>新增播放渠道 · {channels(change.playback)}</p>}
                {!!change.download.length && <p>新增下载渠道 · {channels(change.download)}</p>}
                {change.removes_session_check && <p>读取原始音轨将不再检查播放会话。</p>}
                {installed?.settings?.downloads_disabled && (
                  <p>本站暂停下载的设置保留，恢复下载时使用新规则。</p>
                )}
              </InfoCallout>
              <label className="plugin-risk">
                <input
                  type="checkbox"
                  checked={allowExpansion}
                  disabled={saving}
                  onChange={(e) => setAllowExpansion(e.currentTarget.checked)}
                />
                <span>我已核对并同意扩大音频访问权限</span>
              </label>
            </div>
          )}
          {preview.needs_confirmation && (
            <div className="space-y-2">
              <p className="text-xs text-[var(--danger)]">
                请确认允许的播放入口已启用，并在近 24 小时内用相应的客户端试播和同步进度。
              </p>
              <RiskConsent checked={accepted} onChange={setAccepted} disabled={saving} />
            </div>
          )}
          {action === "install" && (
            <p className="text-xs text-[var(--ink-secondary)]">安装后默认停用。手动启用后才会影响读者。</p>
          )}
        </>
      ) : (
        <>
          <InfoCallout title="只读权限">仅可读取调用者获准访问的书目，安装或更新后需手动启用。</InfoCallout>
          <CatalogEndpoints plugin={pkg} />
        </>
      )}
      <div className="border-t border-[var(--glass-border-subtle)] pt-2 space-y-2">
        {preview.verified_digest && (
          <p className="flex items-center gap-1.5 text-xs text-[var(--accent-strong)] font-medium">
            <ShieldCheck size={15} aria-hidden="true" /> 已匹配提供的 SHA-256
          </p>
        )}
        <Digest label="文件 SHA-256" digest={preview.file_digest || pkg.digest} />
        {preview.manifest_path && (
          <details className="plugin-disclosure">
            <summary>查看安装后保存的清单摘要</summary>
            <Digest label="清单 SHA-256" digest={pkg.digest} />
          </details>
        )}
        <p className="text-xs leading-relaxed text-[var(--ink-muted)]">
          发布者信息来自清单。{!preview.verified_digest && "请与可信来源核对文件摘要。"}
          只安装本次核对的清单内容，不会执行附带脚本。
        </p>
      </div>
    </div>
  );
}

export function InstallFinished({ plugin, update }: { plugin: InstalledPlugin; update: boolean }) {
  return (
    <div className="py-3 text-center space-y-4">
      <div className="plugin-mark mx-auto">
        <CheckCircle2 aria-hidden="true" size={26} />
      </div>
      <h3 className="font-semibold text-lg">
        <bdi>{plugin.name}</bdi> v{plugin.version}
      </h3>
      <p className="text-sm text-[var(--ink-secondary)]" role="status">
        {plugin.enabled
          ? "已更新，媒体策略持续生效。"
          : update
            ? "已完成更新，插件当前已停用。"
            : "安装完成，插件默认停用。"}
      </p>
      <p className="mx-auto max-w-sm text-sm leading-relaxed text-[var(--ink-secondary)]">
        {plugin.media
          ? plugin.enabled
            ? "可在配置与详情中核对更新后的规则。"
            : "建议先配置网页引导，再用获准的客户端试播。通过启用前检查后，即可开启插件。"
          : "请在配置与详情中核对书目接口。需要使用时，再从插件中心启用。"}
      </p>
    </div>
  );
}
