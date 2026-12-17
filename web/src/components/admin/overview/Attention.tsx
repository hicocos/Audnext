import { useState } from "react";
import { Link } from "react-router";
import {
  BookOpenCheck,
  ChevronDown,
  ChevronRight,
  CirclePause,
  FileWarning,
  FolderPlus,
  FolderX,
  HardDrive,
  HeadphoneOff,
  MessageSquare,
  RefreshCw,
  ShieldAlert,
  Timer,
  Unplug,
  type LucideIcon,
} from "lucide-react";
import { GlassButton, InfoCallout } from "@/components/glass";
import { useArrayPages } from "@/hooks/useArrayPages";
import { formatPoints } from "@/lib/format";
import { percentUsed, queueCounts } from "@/lib/overview";
import type { AdminOverview } from "@/lib/types";
import type { Diagnostic } from "./Diagnostics";

export const issueNames = {
  playback: "播放故障",
  invalid: "无效条目",
  missing: "文件缺失",
  unrecorded: "暂无音频",
  ready: "待审核书目",
  unbound: "未绑定入库目录",
  offline: "目录离线",
  interrupted: "扫描中断",
  waiting: "等待扫描的目录",
};
export type Issue = keyof typeof issueNames;
export type Detail = Issue | Diagnostic | "queue" | "live";

interface Row {
  icon: LucideIcon;
  title: string;
  action: string;
  to?: string;
  detail?: Detail;
  priority?: boolean;
}

function attentionRows(data: AdminOverview) {
  const { content, scan_roots: roots, backup } = data;
  const { failed } = queueCounts(data.queues);
  const rows: Row[] = [];
  if (data.paused)
    rows.push({ icon: CirclePause, title: "已暂停领取新任务", action: "查看队列", detail: "queue" });
  else if (!data.worker_claiming)
    rows.push({
      icon: Unplug,
      title: "任务服务未连接",
      action: "查看状态",
      detail: "system",
      priority: true,
    });
  const add = (
    count: number,
    icon: LucideIcon,
    label: string,
    action: string,
    detail: Issue,
    priority = true,
  ) => {
    if (count) rows.push({ icon, title: formatPoints(count) + " " + label, action, detail, priority });
  };
  add(roots.offline, FolderX, "个目录离线", "检查目录", "offline");
  add(content.playback_unavailable, HeadphoneOff, "本书播放异常", "查看书目", "playback");
  if (Object.values(data.space).some((volume) => (percentUsed(volume) ?? 0) >= 90))
    rows.push({
      icon: HardDrive,
      title: "存储已用达 90%",
      action: "查看空间",
      detail: "disks",
      priority: true,
    });
  if (
    ["stale", "failed", "version_mismatch", "collection_error", "unsupported_ledger"].includes(backup.state)
  )
    rows.push({
      icon: ShieldAlert,
      title: "备份状态异常",
      action: "检查备份",
      detail: "backup",
      priority: true,
    });
  if (failed)
    rows.push({
      icon: FileWarning,
      title: formatPoints(failed) + " 个任务失败",
      action: "排查任务",
      to: "/admin/jobs?state=failed",
      priority: true,
    });
  add(roots.interrupted, RefreshCw, "个目录扫描中断", "检查目录", "interrupted");
  add(content.missing, FileWarning, "本书缺少文件", "查看书目", "missing");
  add(content.invalid, FileWarning, "个条目无效", "查看条目", "invalid");
  if (data.feedback_pending)
    rows.push({
      icon: MessageSquare,
      title: formatPoints(data.feedback_pending) + " 条反馈待处理",
      action: "去处理",
      to: "/admin/feedback",
    });
  add(content.ready, BookOpenCheck, "本新书待审核", "去审核", "ready", false);
  add(roots.unbound ?? 0, FolderPlus, "座书库未绑定目录", "去绑定", "unbound", false);
  const scanner = data.scan_automation;
  const paused = data.paused || !data.worker_claiming || scanner?.enabled === false || scanner?.worker_interval_seconds === 0;
  add(roots.waiting ?? 0, Timer, paused ? "个目录保留待扫变动" : "个目录等待文件稳定", "查看进度", "waiting", false);
  return rows;
}

export function Attention({ data, open }: { data: AdminOverview; open: (key: Detail) => void }) {
  const [expanded, setExpanded] = useState(false);
  const rows = attentionRows(data);
  if (!rows.length) return null;
  return (
    <section className="desk-attention" data-waiting={rows.every((row) => row.detail === "waiting") || undefined} aria-label="待处理事项">
      <div>
        {rows
          .slice(0, expanded ? rows.length : 2)
          .map(({ icon: Icon, title, action, to, detail, priority }) => {
            const label = (
              <>
                <Icon size={17} data-priority={priority || undefined} aria-hidden="true" />
                <strong>{title}</strong>
                <span>{action}</span>
                <ChevronRight size={14} aria-hidden="true" />
              </>
            );
            return to ? (
              <Link key={to} to={to}>
                {label}
              </Link>
            ) : (
              <button key={detail} type="button" onClick={() => open(detail!)}>
                {label}
              </button>
            );
          })}
      </div>
      {rows.length > 2 && (
        <button
          className="attention-more"
          type="button"
          aria-expanded={expanded}
          onClick={() => setExpanded(!expanded)}
        >
          {expanded ? "收起" : "另有 " + (rows.length - 2) + " 项"} <ChevronDown size={14} />
        </button>
      )}
    </section>
  );
}

interface Book {
  item_id: string;
  title: string;
  library: string;
  library_id?: string;
}
interface AffectedLibrary {
  library_id: string;
  name: string;
  count: number;
  item_id?: never;
}

export function AffectedItems({ kind }: { kind: Issue }) {
  const books = ["playback", "invalid", "missing"].includes(kind);
  const path =
    kind === "playback"
      ? "playback-faults"
      : books
        ? "scan-anomalies?state=" + kind
        : "attention?kind=" + kind;
  const list = useArrayPages<Book | AffectedLibrary>(
    "/admin/operations/" + path,
    books ? "item_id" : "library_id",
  );
  return (
    <div className="desk-explanation">
      {list.rows.map((row) => {
        const direct = row.item_id !== undefined;
        const to = direct
          ? "/admin/catalog?item=" + row.item_id
          : kind === "ready"
            ? "/admin/catalog?status=ready&library=" + row.library_id
            : kind === "unrecorded"
              ? "/admin/catalog?status=published&quality=unrecorded&library=" + row.library_id
              : "/admin/jobs?library=" +
                row.library_id +
                (kind === "unbound" ? "&unbound=1" : "&issue=" + kind);
        const unit = kind === "ready" || kind === "unrecorded" ? " 本" : " 个目录";
        return (
          <Link className="affected-entry" to={to} key={row.item_id || row.library_id}>
            <span>
              <strong>{direct ? row.title : row.name}</strong>
              {direct && <small>{row.library}</small>}
            </span>
            {!direct && <span>{kind === "unbound" ? "绑定目录" : formatPoints(row.count) + unit}</span>}
            <ChevronRight size={16} aria-hidden="true" />
          </Link>
        );
      })}
      {list.error && (
        <InfoCallout tone="warning">
          {list.error}{" "}
          <button type="button" className="underline" onClick={list.reload}>
            重试
          </button>
        </InfoCallout>
      )}
      {list.loading && !list.rows.length && <p role="status">正在加载…</p>}
      {!list.loading && !list.error && !list.rows.length && <p>当前没有符合条件的记录。</p>}
      {list.more && (
        <GlassButton loading={list.loading} onClick={list.next}>
          继续加载
        </GlassButton>
      )}
    </div>
  );
}
