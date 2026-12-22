import { useState } from "react";
import { Link } from "react-router";
import {
  AudioLines,
  BookOpen,
  ChevronRight,
  FolderSync,
  MessagesSquare,
  Plus,
  UsersRound,
} from "lucide-react";
import { GlassButton, GlassModal, GlassSwitch, InfoCallout, RefreshButton } from "@/components/glass";
import { PageLoading } from "@/components/layout/PageOutlet";
import {
  Attention,
  AffectedItems,
  issueNames,
  type Detail,
  type Issue,
} from "@/components/admin/overview/Attention";
import {
  Diagnostics,
  DiagnosticDetail,
  diagnosticTitles,
  type Diagnostic,
  type ServiceState,
} from "@/components/admin/overview/Diagnostics";
import { Listening, type Period } from "@/components/admin/overview/Listening";
import { Queue, QueueDetail } from "@/components/admin/overview/Queue";
import { VersionBadge } from "@/components/admin/overview/VersionBadge";
import { useApp } from "@/contexts/AppContext";
import { useToast } from "@/contexts/ToastContext";
import { useAccountData } from "@/hooks/useAccountData";
import { useVisibleRefresh } from "@/hooks/useVisibleRefresh";
import { describeError } from "@/lib/api";
import {
  formatFullDateTime,
  formatMediaDuration,
  formatPoints,
  REGISTRATION_MODE_LABELS,
} from "@/lib/format";
import { inventory } from "@/lib/overview";
import type { AdminOverview, ListeningReport } from "@/lib/types";
import "@/styles/overview.css";

const detailNames = { ...issueNames, ...diagnosticTitles, queue: "管理任务队列", live: "实时活动" };
const time = new Intl.DateTimeFormat("zh-CN", { hour: "2-digit", minute: "2-digit", second: "2-digit" });

function Inventory({ data, show }: { data: AdminOverview; show: (key: Detail) => void }) {
  const { content } = data;
  const parts = inventory(content);
  return (
    <section className="desk-panel desk-inventory">
      <div className="desk-heading">
        <h2>书目分布</h2>
        <Link to="/admin/catalog" className="desk-link">
          管理书目 <ChevronRight size={14} />
        </Link>
      </div>
      {content.total ? (
        <div className="inventory-visual">
          <div className="inventory-ring">
            <svg viewBox="0 0 100 100" aria-hidden="true">
              {parts.map(({ key, count }, index) => {
                const offset = parts.slice(0, index).reduce((sum, item) => sum + item.count, 0);
                return (
                  count > 0 && (
                    <circle
                      key={key}
                      data-kind={key}
                      cx="50"
                      cy="50"
                      r="44"
                      pathLength="100"
                      strokeDasharray={(100 * count) / content.total + " 100"}
                      strokeDashoffset={(-100 * offset) / content.total}
                    />
                  )
                );
              })}
            </svg>
            <strong>
              {(content.playable / content.total).toLocaleString("zh-CN", {
                style: "percent",
                maximumFractionDigits: 1,
              })}
            </strong>
            <span>可听率</span>
          </div>
          <ul className="inventory-legend">
            {parts.map(({ key, count, label }) => (
              <li key={key}>
                <i data-kind={key} aria-hidden="true" />
                {key === "unrecorded" ? (
                  <button type="button" onClick={() => show("unrecorded")}>
                    {label} <strong>{formatPoints(count)}</strong> <ChevronRight size={13} />
                  </button>
                ) : (
                  <span>
                    {label} <strong>{formatPoints(count)}</strong>
                  </span>
                )}
              </li>
            ))}
          </ul>
        </div>
      ) : (
        <p className="inventory-empty">还没有书目，绑定音频目录后即可扫描入库。</p>
      )}
      <Link
        className="desk-link mt-auto"
        to={data.scan_roots.unbound ? "/admin/jobs?unbound=1" : "/admin/jobs"}
      >
        <FolderSync size={16} />
        {data.scan_roots.unbound ? "绑定入库目录" : "扫描入库"}
      </Link>
    </section>
  );
}

export function AdminOverviewPage() {
  const { accountRequest, site, refreshSite } = useApp();
  const { notify } = useToast();
  const [detail, open] = useState<Detail | null>(null);
  const [period, setPeriod] = useState<Period>("7");
  const [auto, setAuto] = useState(false);
  const [pause, setPause] = useState<boolean | null>(null);
  const [saving, setSaving] = useState(false);
  const operations = useAccountData<AdminOverview>("/admin/operations");
  const runtime = useAccountData<ServiceState>("/ops/maintenance");
  const [zone] = useState(() => Intl.DateTimeFormat().resolvedOptions().timeZone || "UTC");
  const report = useAccountData<ListeningReport>(
    "/admin/operations/listening?" + new URLSearchParams({ days: period, time_zone: zone }),
  );
  const { data, error, loading } = operations;
  const updating = loading || runtime.loading || report.loading;
  const reload = () => {
    operations.reload();
    runtime.reload();
    report.reload();
    void refreshSite();
  };
  useVisibleRefresh(!auto && !!data?.scan_roots.waiting && !detail && pause === null, () => {
    if (!loading) operations.reload();
  }, 6000);
  useVisibleRefresh(auto && !detail && pause === null, () => {
    if (!updating && !document.querySelector("dialog[open]")) reload();
  });

  async function toggle() {
    if (pause === null || saving) return;
    setSaving(true);
    try {
      await accountRequest("/admin/operations/queue", "PUT", { paused: pause });
      notify(pause ? "已暂停领取新任务" : "已恢复领取任务", "success");
      setPause(null);
      operations.reload();
      runtime.reload();
    } catch (reason) {
      notify(describeError(reason), "error");
    } finally {
      setSaving(false);
    }
  }

  return (
    <div className="overview-desk">
      <header className="desk-title">
        <h1 className="page-heading">站点总览</h1>
        <VersionBadge />
        {data && (
          <time dateTime={data.as_of} title={formatFullDateTime(data.as_of)}>
            {time.format(new Date(data.as_of))} 更新
          </time>
        )}
        <Link to="/admin/invites?issue=1" className="glass-button button-tinted button-md">
          <Plus size={16} />
          生成邀请码
        </Link>
        <RefreshButton
          size="icon"
          aria-label="刷新总览"
          onClick={reload}
          loading={updating}
          failed={!!(error || runtime.error || report.error)}
        />
      </header>
      {error && (
        <InfoCallout tone="warning" title={data ? "刷新失败，正在显示上次的结果" : "总览加载失败"}>
          {error}{" "}
          <button type="button" className="underline" onClick={reload}>
            重试
          </button>
        </InfoCallout>
      )}
      {runtime.error && (
        <InfoCallout tone="warning">
          运行状态读取失败。{runtime.error}{" "}
          <button type="button" className="underline" onClick={runtime.reload}>
            重试
          </button>
        </InfoCallout>
      )}
      {loading && !data && <PageLoading />}
      {data && (
        <>
          <div className="desk-snapshot">
            <button type="button" onClick={() => open("live")}>
              <span>
                <i aria-hidden="true" />
                当前在线
              </span>
              <strong>{formatPoints(data.activity.online)}</strong>
            </button>
            <button type="button" onClick={() => open("live")}>
              <span>
                <AudioLines size={16} />
                播放会话
              </span>
              <strong>{formatPoints(data.activity.active_playback_leases)}</strong>
            </button>
            <Link to="/admin/catalog">
              <span>
                <BookOpen size={16} />
                馆藏总数
              </span>
              <strong>{formatPoints(data.content.total)}</strong>
            </Link>
            <Link to="/admin/users">
              <span>
                <UsersRound size={16} />
                启用账号
              </span>
              <strong>{formatPoints(data.accounts.enabled)}</strong>
            </Link>
          </div>

          <Attention data={data} open={open} />
          <Listening
            period={period}
            setPeriod={setPeriod}
            report={report.data}
            error={report.error}
            reload={report.reload}
            hasAudio={!!data.content.playable}
          />
          <div className="desk-grid">
            <Inventory data={data} show={open} />
            <Queue data={data} open={() => open("queue")} />
            <Diagnostics data={data} service={runtime.data} error={runtime.error} open={open} />
          </div>

          <div className="desk-footer">
            <nav aria-label="成员与访问">
              <Link to="/admin/groups">
                <UsersRound size={15} />
                角色组
              </Link>
              <Link to="/admin/feedback">
                <MessagesSquare size={15} />
                读者反馈
              </Link>
              <Link to="/admin/settings?tab=access">
                {site
                  ? site.maintenance
                    ? "维护模式"
                    : REGISTRATION_MODE_LABELS[site.registration]
                  : "注册设置"}
                <ChevronRight size={14} />
              </Link>
            </nav>
            <GlassSwitch label="每 30 秒刷新" checked={auto} onChange={setAuto} />
          </div>
          <GlassModal open={!!detail} onClose={() => open(null)} title={detail ? detailNames[detail] : ""}>
            {detail === "live" ? (
              <div className="desk-explanation">
                <p>
                  近 {data.activity.online_window_seconds ?? 150} 秒有 {formatPoints(data.activity.online)}{" "}
                  个账号在线，当前有 {formatPoints(data.activity.active_playback_leases)} 个有效播放会话。
                </p>
                <p>
                  最近 {data.activity.window_seconds / 60} 分钟，{formatPoints(data.activity.active_users)}{" "}
                  人累计收听 {formatMediaDuration(data.activity.listened_ms)}。
                </p>
                <p>全站统计按已同步记录计算，多台设备的时长会累加。</p>
                <p>
                  启用账号 {formatPoints(data.accounts.enabled)} 个，已停用{" "}
                  {formatPoints(data.accounts.disabled)} 个。
                </p>
                <p>管理范围内有 {formatPoints(data.content.verified_versions)} 本公开书目关联了媒体版本。</p>
                <p>更新于 {formatFullDateTime(data.as_of)}</p>
              </div>
            ) : detail === "queue" ? (
              <QueueDetail data={data} disabled={loading || !!error} toggle={() => setPause(!data.paused)} />
            ) : detail && detail in issueNames ? (
              <AffectedItems kind={detail as Issue} />
            ) : (
              detail && (
                <DiagnosticDetail
                  kind={detail as Diagnostic}
                  data={data}
                  service={runtime.data}
                  error={runtime.error}
                />
              )
            )}
          </GlassModal>
          <GlassModal
            title={pause ? "暂停任务领取" : "恢复任务领取"}
            open={pause !== null}
            onClose={() => !saving && setPause(null)}
            footer={
              <>
                <GlassButton onClick={() => setPause(null)} disabled={saving}>
                  取消
                </GlassButton>
                <GlassButton variant="tinted" loading={saving} onClick={toggle}>
                  {pause ? "确认暂停" : "确认恢复"}
                </GlassButton>
              </>
            }
          >
            <p className="text-sm leading-7">
              {pause
                ? "暂停后，全站将不再领取新的扫描、批量标签和媒体预生成任务。正在执行的任务会继续运行，按需转码不受影响。"
                : "全站将继续领取队列中等待的扫描、批量标签和媒体预生成任务。"}
            </p>
          </GlassModal>
        </>
      )}
    </div>
  );
}
