import { RemoveRecords } from "@/components/RemoveRecords";
import { useApp } from "@/contexts/AppContext";
import { RefreshButton } from "@/components/glass";
import { useState } from "react";
import { Link } from "react-router";
import {
  Brush,
  ChevronRight,
  SlidersHorizontal,
  CalendarClock,
  ShieldCheck,
  Activity,
  X,
  Ticket,
  UsersRound,
  FolderSync,
  BookOpen,
  Settings2,
  LogIn,
  LogOut,
  Smartphone,
} from "lucide-react";
import { useAccountData } from "@/hooks/useAccountData";
import { AuditCleanup } from "@/components/admin/AuditCleanup";
import { auditTitle, eventLabels, objectLabels, routineActions, type AuditPolicy } from "@/lib/audit";
import { formatFullDateTime, UUID_RE } from "@/lib/format";
import type { AuditEvent } from "@/lib/types";
import { useArrayPages } from "@/hooks/useArrayPages";
import {
  GlassButton,
  GlassCard,
  GlassInput,
  GlassSelect,
  GlassModal,
  InfoCallout,
  SectionHeader,
  GlassTabs,
} from "@/components/glass";
import { PageLoading } from "@/components/layout/PageOutlet";

function targets(row: AuditEvent) {
  const values = Object.entries(objectLabels).flatMap(([key, label]) => {
    const id = row.details?.[key];
    return typeof id === "string" && UUID_RE.test(id) ? [{ label, id, key }] : [];
  });
  return row.subject ? [{ label: "账号", id: row.subject, key: "subject" }, ...values] : values;
}

const scopes = { important: "重要", routine: "日常", all: "全部" };
type Scope = keyof typeof scopes;
const empty = { term: "", action: "", days: "" };

function eventStyle({ action, routine }: AuditEvent) {
  if (routine)
    return {
      icon:
        action === "signed_in"
          ? LogIn
          : action === "signed_out"
            ? LogOut
            : action.includes("device")
              ? Smartphone
              : Activity,
      tone: "quiet",
    };
  if (action.startsWith("invite_") || action === "account_joined") return { icon: Ticket, tone: "invite" };
  if (action.startsWith("access_") || action.endsWith("_grant_changed"))
    return { icon: UsersRound, tone: "group" };
  if (action.startsWith("scan_") || action.startsWith("job_")) return { icon: FolderSync, tone: "scan" };
  if (action.endsWith("settings_updated") || action.startsWith("site_") || action.startsWith("audit_"))
    return { icon: Settings2, tone: "group" };
  if (action.startsWith("catalog_") || action === "metadata_updated" || action === "publication_changed")
    return { icon: BookOpen, tone: "scan" };
  return { icon: ShieldCheck, tone: "account" };
}

function RelatedIds({ event, open }: { event: AuditEvent; open: (id: string) => void }) {
  const related = [
    ["invite_ids", "本批邀请"],
    ["added", "加入的账号"],
    ["removed", "移出的账号"],
  ];
  return (
    <>
      {related.map(([key, label]) => {
        const list = event.details[key];
        if (!Array.isArray(list)) return null;
        const ids = list.filter((v): v is string => typeof v === "string" && UUID_RE.test(v));
        if (!ids.length) return null;
        return (
          <details key={key}>
            <summary className="min-h-11 cursor-pointer py-3 font-medium">
              {label} · {ids.length}
            </summary>
            <div className="flex flex-wrap gap-2">
              {ids.map((id) => (
                <button
                  type="button"
                  className="min-h-11 rounded-xl bg-[var(--accent-soft)] px-3 text-[var(--accent)]"
                  key={id}
                  title={id}
                  onClick={() => open(id)}
                >
                  #{id.slice(0, 8)}
                </button>
              ))}
            </div>
          </details>
        );
      })}
    </>
  );
}

function auditActor(row: AuditEvent) {
  return row.actor_name || (row.actor ? "账号 #" + row.actor.slice(0, 8) : "系统");
}
function auditObject(row: AuditEvent) {
  if (typeof row.details?.name === "string") return row.details.name;
  if (row.action === "audit_policy_changed" && typeof row.details.previous === "number")
    return "原为 " + row.details.previous + " 天";
  if (row.subject_name && row.subject !== row.actor) return row.subject_name;
  if (typeof row.details?.path === "string") return row.details.path;
  const first = targets(row).find((t) => t.id !== row.actor && t.key !== "request_id");
  return first ? first.label + " #" + first.id.slice(0, 8) : "";
}

export function AdminAuditPage() {
  const { accountRequest } = useApp();
  const [scope, setScope] = useState<Scope>("important");
  const [filter, setFilter] = useState(empty);
  const [draft, setDraft] = useState(empty);
  const [sheet, setSheet] = useState<"filters" | "cleanup">();
  const [event, setEvent] = useState<AuditEvent>();
  const policy = useAccountData<AuditPolicy>("/admin/events/policy");
  const params = new URLSearchParams({ scope, include_names: "true" });
  if (filter.action) params.set("action", filter.action);
  if (filter.days) params.set("days", filter.days);
  if (filter.term) params.set(UUID_RE.test(filter.term) ? "object" : "q", filter.term);
  const { rows, setRows, loading, error, more, next, reload } = useArrayPages<AuditEvent>(
    "/admin/events?" + params,
    "event_id",
    "before",
  );
  function refresh() {
    void reload();
    policy.reload();
  }
  function removeAction(row: AuditEvent, text?: string) {
    return (
      row.routine && (
        <RemoveRecords
          title="删除日常日志"
          label={"删除日常日志 " + auditTitle(row) + " " + formatFullDateTime(row.occurred_at)}
          text={text}
          disabled={loading}
          remove={() => accountRequest("/admin/events/" + row.event_id, "DELETE")}
          onRemoved={() => {
            setEvent(undefined);
            policy.reload();
            if (scope === "all" || rows.length === 1) void reload();
            else setRows((current) => current.filter((entry) => entry.event_id !== row.event_id));
          }}
        >
          将从后台移除 {formatFullDateTime(row.occurred_at)} 的「{auditTitle(row)}」记录。
          个人安全记录不受影响。
        </RemoveRecords>
      )
    );
  }

  function apply(name: string, id: string) {
    setEvent(undefined);
    setFilter({ term: id, action: name, days: "" });
    setScope("all");
    window.scrollTo({ top: 0 });
  }
  const summary = policy.data;
  const counts = summary
    ? { important: summary.important, routine: summary.routine, all: summary.important + summary.routine }
    : null;
  const filters = Object.values(filter).filter(Boolean).length;
  return (
    <div className="space-y-4">
      <SectionHeader
        title="审计日志"
        actions={
          <>
            <GlassButton onClick={() => setSheet("cleanup")} disabled={!summary}>
              <Brush size={16} />
              日志清理
            </GlassButton>
            <RefreshButton
              failed={!!error}
              size="icon"
              aria-label="刷新审计日志"
              loading={loading}
              onClick={refresh}
            />
          </>
        }
      />
      <GlassTabs
        className="audit-tabs w-full"
        ariaLabel="日志类别"
        value={scope}
        items={(Object.keys(scopes) as Scope[]).map((key) => ({
          value: key,
          label: scopes[key],
          badge: counts?.[key].toLocaleString("zh-CN"),
        }))}
        onChange={(key) => {
          if (key === scope) return;
          setScope(key);
          setFilter({ ...filter, action: "" });
        }}
      />
      <div className="flex flex-wrap items-center justify-between gap-2">
        {summary ? (
          <button
            type="button"
            className="inline-flex min-h-11 items-center gap-2 text-[.8125rem] text-[var(--ink-secondary)]"
            onClick={() => setSheet("cleanup")}
          >
            <CalendarClock size={16} />
            日常保留 {summary.routine_days} 天 · 重要 {summary.important_days} 天
          </button>
        ) : (
          <span className="min-h-11" aria-hidden="true" />
        )}
        <GlassButton
          size="sm"
          onClick={() => {
            setDraft(filter);
            setSheet("filters");
          }}
          variant={filters ? "tinted" : "glass"}
        >
          <SlidersHorizontal size={15} />
          筛选{filters ? " " + filters : ""}
        </GlassButton>
      </div>
      {policy.error && (
        <InfoCallout tone="warning">
          {policy.error}{" "}
          <button type="button" className="underline" onClick={policy.reload}>
            重试
          </button>
        </InfoCallout>
      )}
      {!!filters && (
        <div className="flex flex-wrap gap-2">
          {(Object.keys(filter) as (keyof typeof filter)[]).map(
            (key) =>
              filter[key] && (
                <button
                  type="button"
                  key={key}
                  className="inline-flex min-h-10 max-w-full items-center gap-1.5 rounded-xl bg-[var(--accent-soft)] px-3 text-sm text-[var(--accent)]"
                  onClick={() => setFilter({ ...filter, [key]: "" })}
                >
                  <span className="truncate">
                    {key === "action"
                      ? eventLabels[filter[key]] || filter[key]
                      : key === "days"
                        ? "最近 " + filter[key] + " 天"
                        : filter[key]}
                  </span>
                  <X className="shrink-0" size={15} />
                </button>
              ),
          )}
        </div>
      )}
      {sheet === "filters" && (
        <GlassModal
          open
          size="sm"
          title="筛选日志"
          onClose={() => setSheet(undefined)}
          footer={
            <>
              <GlassButton
                onClick={() => {
                  setFilter(empty);
                  setSheet(undefined);
                }}
              >
                重置
              </GlassButton>
              <GlassButton type="submit" form="audit-filter" variant="tinted">
                应用筛选
              </GlassButton>
            </>
          }
        >
          <form
            id="audit-filter"
            className="space-y-4"
            onSubmit={(e) => {
              e.preventDefault();
              setFilter({ ...draft, term: draft.term.trim() });
              setSheet(undefined);
            }}
          >
            <GlassInput
              type="search"
              enterKeyHint="search"
              label="账号名、组名或对象 ID"
              placeholder="输入名称或粘贴完整 ID"
              maxLength={128}
              value={draft.term}
              onChange={(e) => setDraft({ ...draft, term: e.target.value })}
            />
            <GlassSelect
              label="操作类型"
              value={draft.action}
              onChange={(e) => setDraft({ ...draft, action: e.target.value })}
            >
              <option value="">全部{scope === "all" ? "" : scopes[scope]}操作</option>
              {Object.entries(eventLabels)
                .filter(([a]) => scope === "all" || (scope === "routine") === routineActions.includes(a))
                .map(([a, label]) => (
                  <option key={a} value={a}>
                    {label}
                  </option>
                ))}
            </GlassSelect>
            <GlassSelect
              label="时间范围"
              value={draft.days}
              onChange={(e) => setDraft({ ...draft, days: e.target.value })}
            >
              <option value="">不限时间</option>
              {[1, 7, 30, 90].map((d) => (
                <option key={d} value={d}>
                  最近 {d} 天
                </option>
              ))}
            </GlassSelect>
          </form>
        </GlassModal>
      )}
      {sheet === "cleanup" && summary && (
        <AuditCleanup policy={summary} close={() => setSheet(undefined)} reload={refresh} />
      )}
      {error && (
        <InfoCallout tone="warning">
          {error}{" "}
          <button type="button" className="underline" onClick={reload}>
            重试
          </button>
        </InfoCallout>
      )}
      {loading && !rows.length ? (
        <PageLoading />
      ) : rows.length ? (
        <GlassCard padding="none" className="divide-y divide-[var(--glass-border-subtle)] overflow-hidden">
          {rows.map((row) => {
            const subject = auditObject(row);
            const { icon: EventIcon, tone } = eventStyle(row);
            return (
              <div key={row.event_id} className="record-line">
                <button type="button" className="audit-entry" onClick={() => setEvent(row)}>
                  <span className="audit-mark" data-tone={tone}>
                    <EventIcon size={17} />
                  </span>
                  <span className="min-w-0">
                    <span className="block font-semibold">{auditTitle(row)}</span>
                    <span className="mt-1 block truncate text-[.8125rem] text-[var(--ink-secondary)]">
                      {auditActor(row)}
                      {subject && " · " + subject}
                    </span>
                  </span>
                  <time className="text-xs tabular-nums text-[var(--ink-muted)]" dateTime={row.occurred_at}>
                    {formatFullDateTime(row.occurred_at)}
                  </time>
                  <ChevronRight className="size-4 text-[var(--ink-muted)]" />
                </button>
                {removeAction(row)}
              </div>
            );
          })}
        </GlassCard>
      ) : (
        !error && (
          <GlassCard className="flex flex-wrap items-center justify-center gap-x-4 gap-y-1 text-center text-sm text-[var(--ink-muted)]">
            {filters ? "没有匹配的记录。" : "暂无" + (scope === "all" ? "审计" : scopes[scope]) + "记录。"}
            {filters ? (
              <button className="text-link" type="button" onClick={() => setFilter(empty)}>
                清除筛选
              </button>
            ) : (
              scope !== "all" &&
              !!counts?.all && (
                <button className="text-link" type="button" onClick={() => setScope("all")}>
                  查看全部 {counts.all.toLocaleString("zh-CN")} 条
                </button>
              )
            )}
          </GlassCard>
        )
      )}
      {more && (
        <div className="flex justify-center">
          <GlassButton loading={loading} onClick={next}>
            加载更早记录
          </GlassButton>
        </div>
      )}
      <GlassModal
        open={!!event}
        title={event ? auditTitle(event) : "审计详情"}
        subtitle={event && formatFullDateTime(event.occurred_at)}
        onClose={() => setEvent(undefined)}
      >
        {event && (
          <div className="space-y-4 text-sm">
            <p>
              操作人 · <span className="select-text break-all">{auditActor(event)}</span>
            </p>
            {auditObject(event) && (
              <p className="select-text break-all text-[var(--ink-secondary)]">{auditObject(event)}</p>
            )}
            <RelatedIds event={event} open={(id) => apply("", id)} />
            <div className="space-y-2">
              <button
                type="button"
                className="block min-h-11 break-all text-left text-[var(--accent)] hover:underline"
                onClick={() => apply(event.action, "")}
              >
                查看同类操作 · {eventLabels[event.action] || event.action}
              </button>
              {targets(event).map(({ label, id, key }) => (
                <div key={key} className="flex flex-wrap gap-2">
                  <button
                    type="button"
                    className="min-h-11 break-all text-left text-[var(--accent)] hover:underline"
                    onClick={() => apply("", id)}
                  >
                    相关{label} · {id}
                  </button>
                  {(key === "item_id" || key === "job_id") && (
                    <Link
                      className="font-medium underline"
                      to={(key === "item_id" ? "/admin/catalog?item=" : "/admin/jobs?job=") + id}
                    >
                      打开{label}
                    </Link>
                  )}
                </div>
              ))}
            </div>
            {event.routine ? (
              removeAction(event, "删除")
            ) : (
              <p className="text-xs text-[var(--ink-muted)]">重要审计记录保留 180 天，不能手动删除。</p>
            )}
            <details>
              <summary className="min-h-11 cursor-pointer py-2 font-semibold">
                详细数据 · #{event.event_id}
              </summary>
              <pre className="select-text whitespace-pre-wrap break-all rounded-xl bg-[var(--glass-bg-subtle)] p-3 text-xs leading-relaxed">
                {JSON.stringify(event.details, null, 2)}
              </pre>
            </details>
          </div>
        )}
      </GlassModal>
    </div>
  );
}
