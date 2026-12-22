import { useContext, useState } from "react";
import { ArrowUpRight, ChevronRight, RefreshCw } from "lucide-react";
import { GlassButton, GlassModal } from "@/components/glass";
import { useApp } from "@/contexts/AppContext";
import { AdminVersionContext } from "@/hooks/useAdminVersion";
import { useVisibleRefresh } from "@/hooks/useVisibleRefresh";
import { checkAge, versionLabel, type ServerVersion } from "@/lib/serverVersion";
import { formatFullDateTime, formatShortDateTime } from "@/lib/format";

const repo = "https://github.com/hicocos/Audnext";

function CheckedAt({ at }: { at: string }) {
  const [now, setNow] = useState(Date.now);
  useVisibleRefresh(true, () => setNow(Date.now()), 60_000, { onFocus: true });
  return (
    <time dateTime={at} title={formatFullDateTime(at)}>
      {checkAge(at, now) ?? formatShortDateTime(at)}
    </time>
  );
}

// Render GitHub text as React nodes. Do not load remote HTML, images or scripts.
function ReleaseNotes({ notes }: { notes: string }) {
  const lines = notes.trim().split(/\r?\n/);
  if (!notes.trim()) return <p>此版本未提供更新日志。</p>;
  return (
    <div className="release-notes">
      {lines.map((line, index) => {
        const text = line.trim().replace(/\[([^\]]{1,150})\]\(https:\/\/[^)\s]+\)/g, "$1")
          .replace(/\*\*([^*]+)\*\*/g, "$1").replace(/`([^`]+)`/g, "$1");
        if (!text) return null;
        if (/^#{1,6} /.test(text)) return <h4 key={index}>{text.replace(/^#+ /, "")}</h4>;
        if (/^[-*] /.test(text)) return <p key={index} className="release-bullet">{text.slice(2)}</p>;
        return <p key={index}>{text}</p>;
      })}
    </div>
  );
}

export function VersionBadge() {
  const version = useContext(AdminVersionContext);
  const { profile, accountRequest } = useApp();
  const [open, setOpen] = useState(false);
  const [checking, setChecking] = useState(false);
  if (!version || !profile?.administrator) return null;

  const { data, error, loading, update, reload } = version;
  if (!data) {
    return error ? (
      <button type="button" className="version-trigger text-link" onClick={reload}>重试读取版本</button>
    ) : null;
  }
  const { current_version, checked_at } = data;
  const latest = error ? null : data.latest;
  const status = checking ? "checking" : error ? "unavailable" : data.status;
  const label = versionLabel(status, latest?.version);
  const release = latest ? repo + "/releases/tag/v" + latest.version : repo + "/releases/latest";

  async function check() {
    setChecking(true);
    try {
      const next = await accountRequest<ServerVersion>("/admin/version/check", "POST");
      update(() => next);
      if (error) reload();
    } catch {
      update((prior) => ({ ...prior, status: "unavailable", latest: null }));
    } finally {
      setChecking(false);
    }
  }

  return (
    <>
      <button
        type="button"
        className="version-trigger"
        aria-haspopup="dialog"
        aria-label={`Audnext v${current_version}，${label}，查看版本信息`}
        onClick={() => setOpen(true)}
      >
        <span className="version-chip" data-status={status}>
          <strong>v{current_version}</strong>
          <i aria-hidden="true" />
          {label}
          <ChevronRight size={14} aria-hidden="true" />
        </span>
      </button>
      <GlassModal
        open={open}
        onClose={() => setOpen(false)}
        title="Audnext 版本信息"
        className="version-dialog"
        footer={
          <>
            <a href={release} target="_blank" rel="noopener noreferrer" className="desk-link">
              查看 GitHub <ArrowUpRight size={15} />
            </a>
            <a href={repo + "/blob/main/deploy/docker/README.md#日常维护"} target="_blank"
              rel="noopener noreferrer" className="desk-link">
              升级指南 <ArrowUpRight size={15} />
            </a>
            <GlassButton variant="tinted" size="sm" onClick={check}
              loading={checking} disabled={loading || status === "checking"} pendingLabel="检查中">
              <RefreshCw size={15} /> 检查更新
            </GlassButton>
          </>
        }
      >
        <div className="version-summary" data-status={status}>
          <div role="status"><i aria-hidden="true" />{label}</div>
          <dl>
            <dt>当前版本</dt><dd>v{current_version}</dd>
            <dt>最新正式版</dt><dd>{latest ? "v" + latest.version : "—"}</dd>
            <dt>发布时间</dt><dd>{latest ? formatShortDateTime(latest.published_at) : "—"}</dd>
            <dt>上次检查</dt><dd>{checked_at ? <CheckedAt key={checked_at} at={checked_at} /> : "—"}</dd>
          </dl>
        </div>
        {latest && (
          <section className="mt-5">
            <h3 className="mb-3 font-semibold">v{latest.version} 更新日志</h3>
            <ReleaseNotes notes={latest.notes} />
          </section>
        )}
      </GlassModal>
    </>
  );
}
