import { Activity, ChevronRight, Database, HardDrive, Server } from "lucide-react";
import { Link } from "react-router";
import { GlassBadge, InfoCallout } from "@/components/glass";
import { formatBytes, formatFullDateTime, formatPoints } from "@/lib/format";
import { percentUsed } from "@/lib/overview";
import type { AdminOverview } from "@/lib/types";

const spaceNames: Record<string, string> = {
  track_store: "轨道快照",
  derived_store: "转码缓存",
  original_mount: "原始媒体库",
  database_mount: "数据库与日志",
  backup_mount: "备份卷",
};
const routes: Record<string, string> = {
  playback_create: "创建播放会话",
  playback_target: "加载音频",
  sync: "同步进度",
};
const backupStates: Record<string, string> = {
  verified: "恢复已验证",
  failed: "备份或恢复失败",
  unverified: "待恢复验证",
  no_sample: "暂无记录",
  stale: "备份已过期",
  collection_error: "采集失败",
  version_mismatch: "版本不一致",
  unsupported_ledger: "备份工具待更新",
  unknown: "未接入监控",
};
function Space({ space }: Pick<AdminOverview, "space">) {
  return (
    <div className="space-y-4">
      {Object.entries(space).map(([key, volume]) => {
        const { total_bytes: total, available_bytes: available } = volume;
        const used = percentUsed(volume);
        return (
          <div key={key} className="space-y-2">
            <div className="flex flex-wrap items-baseline justify-between gap-x-3 gap-y-1">
              <span>{spaceNames[key] || key}</span>
              <span className="text-xs text-[var(--ink-muted)]">
                {used === null
                  ? volume.state === "unknown"
                    ? "未接入监控"
                    : "暂无数据"
                  : "剩余 " + formatBytes(available) + " / " + formatBytes(total)}
              </span>
            </div>
            {used !== null && (
              <div
                role="meter"
                aria-label={(spaceNames[key] || key) + "已用百分比"}
                aria-valuemin={0}
                aria-valuemax={100}
                aria-valuenow={Math.round(used)}
                className="h-1.5 rounded-full bg-[var(--glass-bg-subtle)]"
              >
                <div
                  className="h-full rounded-full"
                  style={{ width: used + "%", background: used >= 90 ? "var(--warning)" : "var(--accent)" }}
                />
              </div>
            )}
          </div>
        );
      })}
      <p className="text-xs text-[var(--ink-muted)]">各目录可能共用磁盘，容量不可直接相加。</p>
    </div>
  );
}

function ApiActivity({ requests }: Pick<AdminOverview, "requests">) {
  return (
    <div className="space-y-4">
      <div className="grid gap-3">
        {Object.entries(requests.routes).map(([route, stat]) => {
          const total = stat.success + stat.client_error + stat.rejected + stat.error;
          const percent = total
            ? ((stat.success / total) * 100).toLocaleString("zh-CN", { maximumFractionDigits: 2 })
            : "—";
          return (
            <div key={route} className="space-y-1">
              <p className="flex flex-wrap items-baseline justify-between gap-1">
                {routes[route] || route}
                <span className="text-[var(--accent)]">{total ? percent + "% 成功" : "暂无请求"}</span>
              </p>
              <p className="text-xs leading-relaxed text-[var(--ink-muted)]">
                成功 {formatPoints(stat.success)} · 请求有误 {formatPoints(stat.client_error)} · 拒绝{" "}
                {formatPoints(stat.rejected)} · 服务异常 {formatPoints(stat.error)}
              </p>
            </div>
          );
        })}
      </div>
      {!Object.keys(requests.routes).length && <p>暂无请求记录</p>}
      <p className="text-xs text-[var(--ink-muted)]">统计从当前 API 进程启动时开始。</p>
    </div>
  );
}

export interface ServiceState {
  state: "serving" | "draining" | "maintenance";
  migration_ready: boolean;
  worker_claiming: boolean;
  request_body_limit_bytes: number;
}
const serviceNames = { serving: "接收请求", draining: "正在排空", maintenance: "维护中" };

export const diagnosticTitles = {
  system: "服务状态",
  disks: "存储空间",
  requests: "播放与同步请求",
  backup: "备份与恢复",
};
export type Diagnostic = keyof typeof diagnosticTitles;
interface DiagnosticProps {
  data: AdminOverview;
  service?: ServiceState;
  error?: string;
}
export function Diagnostics({
  data,
  service,
  error,
  open,
}: DiagnosticProps & {
  open: (key: Diagnostic) => void;
}) {
  const volumes = Object.values(data.space);
  const known = volumes.map(percentUsed).filter((value) => value !== null);
  const peak = known.length ? Math.max(...known) : null;
  const stats = Object.values(data.requests.routes);
  const total = stats.reduce((sum, s) => sum + s.success + s.client_error + s.rejected + s.error, 0);
  const failed = stats.reduce((sum, s) => sum + s.error, 0);
  const apiState = error
    ? "读取失败"
    : !service
      ? "读取中"
      : !service.migration_ready
        ? "迁移未就绪"
        : serviceNames[service.state];
  const rows = [
    {
      key: "system",
      icon: Server,
      value: apiState,
      warn: !!error || (!!service && (!service.migration_ready || service.state !== "serving")),
    },
    {
      key: "disks",
      icon: HardDrive,
      value: peak === null ? "暂无数据" : "最高已用 " + Math.floor(peak) + "%",
      warn: peak !== null && peak >= 90,
    },
    {
      key: "requests",
      icon: Activity,
      value: failed ? formatPoints(failed) + " 次服务异常" : formatPoints(total) + " 次请求",
      warn: !!failed,
    },
    {
      key: "backup",
      icon: Database,
      value: backupStates[data.backup.state] || data.backup.state,
      warn: !["unknown", "no_sample", "verified"].includes(data.backup.state),
    },
  ] as const;
  return (
    <section className="desk-panel">
      <div className="desk-heading">
        <h2>运行状态</h2>
        <Link className="desk-link" to="/admin/audit">
          审计日志 <ChevronRight size={14} />
        </Link>
      </div>
      <div className="desk-rows">
        {rows.map(({ key, icon: Icon, value, warn }) => (
          <button type="button" key={key} onClick={() => open(key)}>
            <Icon size={16} />
            <span>{diagnosticTitles[key]}</span>
            <span data-warn={warn || undefined}>{value}</span>
            <ChevronRight size={14} />
          </button>
        ))}
      </div>
    </section>
  );
}

export function DiagnosticDetail({ kind, data, service, error }: DiagnosticProps & { kind: Diagnostic }) {
  if (kind === "disks") return <Space space={data.space} />;
  if (kind === "requests") return <ApiActivity requests={data.requests} />;
  if (kind === "backup")
    return (
      <div className="desk-explanation">
        <GlassBadge tone={data.backup.state === "verified" ? "success" : "neutral"}>
          {backupStates[data.backup.state] || data.backup.state}
        </GlassBadge>
        <p>上次成功备份 · {formatFullDateTime(data.backup.last_success_at)}</p>
        <p>上次恢复验证 · {formatFullDateTime(data.backup.last_restore_verified_at)}</p>
        {data.backup.recoverable_at && <p>可恢复至 · {formatFullDateTime(data.backup.recoverable_at)}</p>}
        {data.backup.checked_at && <p>上次检查 · {formatFullDateTime(data.backup.checked_at)}</p>}
      </div>
    );
  return (
    <div className="desk-explanation">
      {error && <InfoCallout tone="warning">运行状态读取失败。{error}</InfoCallout>}
      {service && !error && (
        <>
          <p>接口服务 · {serviceNames[service.state]}</p>
          <p>数据库迁移 · {service.migration_ready ? "已就绪" : "未就绪"}</p>
          <p>后台任务 · {service.worker_claiming ? "正在领取" : "暂无领取"}</p>
          <p>请求体上限 · {formatBytes(service.request_body_limit_bytes)}</p>
        </>
      )}
      <p>数据库版本 · {data.schema}</p>
      {data.release && <p>服务版本 · {data.release}</p>}
    </div>
  );
}
