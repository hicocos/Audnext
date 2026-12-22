import { TrailPager } from "@/components/Pager";
import { RemoveRecords } from "@/components/RemoveRecords";
import { AdminSearch } from "@/components/admin/AdminSearch";
import { Diagnostic } from "@/components/admin/Diagnostic";
import { RefreshButton } from "@/components/glass";
import { useEffect, useRef, useState } from "react";
import { Link, useSearchParams } from "react-router";
import { ArrowUpRight, ChevronRight, Send } from "lucide-react";
import { useApp } from "@/contexts/AppContext";
import { useToast } from "@/contexts/ToastContext";
import { useAccountData } from "@/hooks/useAccountData";
import { useArrayPages } from "@/hooks/useArrayPages";
import { ApiError, describeError } from "@/lib/api";
import { FEEDBACK_CATEGORIES, FEEDBACK_STATES, formatShortDateTime, UUID_RE } from "@/lib/format";
import type { AdminFeedback, NotificationDelivery } from "@/lib/types";
import {
  GlassBadge,
  GlassButton,
  GlassCard,
  GlassInput,
  GlassModal,
  GlassSelect,
  GlassTextarea,
  InfoCallout,
  SectionHeader,
} from "@/components/glass";
import { PageLoading } from "@/components/layout/PageOutlet";

const sources: Record<string, string> = {
  personal: "账户页",
  detail: "书目页",
  player: "播放器",
  telegram: "Telegram",
  legacy: "历史记录",
};
const deliveryStates: Record<string, string> = {
  queued: "待投递",
  sending: "投递中",
  delivered: "已送达",
  failed: "投递失败",
  capacity: "外发队列已满",
};
const snippets = [
  ["已收到", "感谢反馈。我们正在核对，会在这里告知处理结果。"],
  ["已修复", "问题已修复，请刷新页面后再试。如果仍有问题，欢迎继续反馈。"],
  ["需要更多信息", "请补充设备型号、浏览器版本和出错前的操作，方便我们排查。"],
];

function DeliveryLog({ id, revision }: { id: string; revision: AdminFeedback["revision"] }) {
  const { accountRequest } = useApp();
  const { notify } = useToast();
  const [trail, setTrail] = useState<number[]>([]);
  const [retrying, setRetrying] = useState("");
  const { data, loading, error, reload } = useAccountData<{
    items: NotificationDelivery[];
    next_before: number | null;
    total_pages?: number;
  }>("/admin/feedback/" + id + "/deliveries" + (trail.length ? "?before=" + trail.at(-1) : ""));
  const lastRevision = useRef(revision);
  useEffect(() => {
    if (lastRevision.current === revision) return;
    lastRevision.current = revision;
    reload();
  }, [revision, reload]);
  async function retry(notification: string) {
    if (retrying) return;
    setRetrying(notification);
    try {
      await accountRequest("/admin/notification-deliveries/" + notification + "/retry", "POST");
      notify("已重新提交外发通知", "success");
      reload();
    } catch (e) {
      notify(
        e instanceof ApiError && e.status === 409
          ? "暂时无法重试，请检查投递状态和中继配置"
          : describeError(e),
        "error",
      );
    } finally {
      setRetrying("");
    }
  }
  return (
    <section className="space-y-2 border-t border-[var(--glass-border-subtle)] pt-3">
      <div className="flex items-center justify-between gap-2">
        <h3 className="font-semibold">外发通知</h3>
        <GlassButton size="sm" variant="ghost" loading={loading} onClick={reload}>
          刷新记录
        </GlassButton>
      </div>
      {error && <InfoCallout tone="warning">{error}</InfoCallout>}
      {data?.items.length === 0 && (
        <p className="text-xs text-[var(--ink-muted)]">暂无外发记录。站内通知单独发送。</p>
      )}
      {data?.items.map((item) => (
        <div key={item.notification_id} className="flex flex-wrap items-center justify-between gap-3 text-xs">
          <div>
            <p>
              版本 {item.feedback_revision} · {deliveryStates[item.state] || "状态未知"} · 已尝试{" "}
              {item.attempts} 次
            </p>
            <Diagnostic code={item.error_code} />
            {item.state === "queued" && item.due_at && <p>下次投递 {formatShortDateTime(item.due_at)}</p>}
          </div>
          {(item.state === "failed" || item.state === "capacity") && (
            <GlassButton
              size="sm"
              loading={retrying === item.notification_id}
              disabled={!!retrying}
              onClick={() => retry(item.notification_id)}
            >
              重新投递
            </GlassButton>
          )}
        </div>
      ))}
      <TrailPager
        label="外发记录翻页"
        trail={trail}
        setTrail={setTrail}
        busy={loading}
        next={data?.next_before}
        total={data?.total_pages}
      />
    </section>
  );
}

function Review({
  row,
  saved,
  reload,
  stale,
}: {
  row: AdminFeedback;
  saved: (result: AdminFeedback) => void;
  reload: () => void;
  stale: boolean;
}) {
  const { accountRequest } = useApp();
  const { notify } = useToast();
  const [status, setStatus] = useState(row.status);
  const [reply, setReply] = useState("");
  const [job, setJob] = useState(row.job_id || "");
  const [saving, setSaving] = useState(false);
  const [conflict, setConflict] = useState(false);
  const [error, setError] = useState("");
  useEffect(() => {
    setStatus(row.status);
    setJob(row.job_id || "");
    setConflict(false);
  }, [row]);
  const nextJob = job.trim() || null;
  const text = reply.trim();
  const updatedReply = text && text !== row.reply ? text : null;
  const notifyReader = !!updatedReply || status !== row.status;
  const dirty = notifyReader || nextJob !== row.job_id;
  async function submit(event: React.FormEvent) {
    event.preventDefault();
    if (!dirty || saving || stale || conflict) return;
    if (nextJob && !UUID_RE.test(nextJob)) {
      setError("请填写完整的任务 ID。");
      return;
    }
    setSaving(true);
    setError("");
    try {
      const result = await accountRequest<AdminFeedback>("/admin/feedback/" + row.feedback_id, "PUT", {
        revision: row.revision,
        status,
        reply: updatedReply,
        job_id: nextJob,
      });
      notify(notifyReader ? "已保存并生成站内通知" : "关联任务已更新", "success");
      setReply("");
      setConflict(false);
      saved(result);
    } catch (e) {
      if (e instanceof ApiError && e.status === 409) setConflict(true);
      else
        setError(
          e instanceof ApiError && e.status === 404 && nextJob
            ? "未找到可以关联的任务，请核对书目和媒体版本。"
            : describeError(e),
        );
    } finally {
      setSaving(false);
    }
  }
  return (
    <div className="space-y-4 text-sm">
      <div className="flex flex-wrap items-center gap-2">
        <GlassBadge tone="accent">{FEEDBACK_CATEGORIES[row.category]}</GlassBadge>
        <GlassBadge>{FEEDBACK_STATES[row.status]}</GlassBadge>
        <span className="text-xs text-[var(--ink-muted)]">
          {sources[row.source]} · {formatShortDateTime(row.created_at)}
        </span>
      </div>
      <p className="whitespace-pre-wrap rounded-xl bg-[var(--glass-bg-subtle)] p-3.5 leading-7">
        {row.message}
      </p>
      {row.reply && (
        <div className="space-y-1">
          <h3 className="font-semibold">当前回复</h3>
          <p className="whitespace-pre-wrap leading-6 text-[var(--ink-secondary)]">{row.reply}</p>
        </div>
      )}
      {(row.item_id || row.job_id) && (
        <div className="flex flex-wrap gap-3 text-[var(--accent)]">
          {row.item_id && row.title && (
            <Link className="flex min-w-0 items-center gap-1" to={"/admin/catalog?item=" + row.item_id}>
              查看书目
              <ArrowUpRight size={14} />
            </Link>
          )}
          {row.job_id && (
            <Link className="flex items-center gap-1" to={"/admin/jobs?job=" + row.job_id}>
              查看关联任务
              <ArrowUpRight size={14} />
            </Link>
          )}
        </div>
      )}
      <details className="break-all text-xs leading-6 text-[var(--ink-muted)]">
        <summary className="cursor-pointer">编号与诊断信息</summary>
        <p>
          反馈 ID · {row.feedback_id} · 版本 {row.revision}
        </p>
        {row.item_id && <p>书目 ID · {row.item_id}</p>}
        {row.related_request_id && <p>请求 ID · {row.related_request_id}</p>}
        <Diagnostic code={row.error_code} />
        {row.media_version_id && <p>媒体版本 · {row.media_version_id}</p>}
      </details>
      <form onSubmit={submit} className="space-y-4 border-t border-[var(--glass-border-subtle)] pt-4">
        <div className="grid items-start gap-3 sm:grid-cols-2">
          <GlassSelect
            label="更新处理状态"
            disabled={saving}
            value={status}
            onChange={(event) => setStatus(event.target.value)}
          >
            {Object.entries(FEEDBACK_STATES)
              .filter(
                ([key]) => row.category !== "request" || row.status !== "resolved" || key === "resolved",
              )
              .map(([key, title]) => (
                <option value={key} key={key}>
                  {title}
                </option>
              ))}
          </GlassSelect>
          {row.item_id && (
            <GlassInput
              label="关联任务 ID（选填）"
              value={job}
              maxLength={36}
              disabled={saving}
              onChange={(event) => setJob(event.target.value)}
              hint="仅限该书目及版本的复查、预生成或按需转码任务。"
            />
          )}
        </div>
        <GlassTextarea
          label="给读者的回复"
          rows={4}
          disabled={saving}
          maxLength={2000}
          value={reply}
          placeholder={row.reply ? "留空保留当前回复，新内容会替换原回复" : "输入回复，最多 2,000 字"}
          onChange={(event) => setReply(event.target.value)}
        />
        <div className="flex flex-wrap items-center gap-1.5">
          <span className="text-xs text-[var(--ink-muted)]">插入常用语</span>
          {snippets.map(([name, value]) => (
            <GlassButton
              size="sm"
              variant="subtle"
              disabled={saving || reply.length + value.length + 1 > 2000}
              key={name}
              onClick={() => setReply((current) => (current ? current + "\n" + value : value))}
            >
              {name}
            </GlassButton>
          ))}
        </div>
        {conflict && (
          <InfoCallout tone="warning" title="反馈已被更新">
            请核对最新回复后再提交。刷新会保留你正在输入的文字。
            <button type="button" className="ml-1 underline" onClick={reload}>
              读取最新状态
            </button>
          </InfoCallout>
        )}
        {error && <InfoCallout tone="warning">{error}</InfoCallout>}
        <div className="flex flex-wrap items-center justify-between gap-3">
          <p className="text-xs text-[var(--ink-muted)]">
            {notifyReader ? "保存后将通知读者。" : "仅修改关联任务不会通知读者。"}
          </p>
          <GlassButton type="submit" variant="tinted" loading={saving} disabled={!dirty || conflict || stale}>
            <Send size={16} />
            保存处理结果
          </GlassButton>
        </div>
      </form>
      <DeliveryLog id={row.feedback_id} key={row.feedback_id} revision={row.revision} />
    </div>
  );
}

function FeedbackDetail({ id, close, refresh }: { id: string; close: () => void; refresh: () => void }) {
  const { data, error, loading, reload } = useAccountData<AdminFeedback>("/admin/feedback/" + id);
  const [saved, setSaved] = useState<AdminFeedback>();
  const row = saved && (!data || saved.revision >= data.revision) ? saved : data;
  return (
    <GlassModal open onClose={close} title={row?.title || "反馈详情"} size="lg">
      {!row && loading && <PageLoading />}
      {error && (
        <InfoCallout tone="warning">
          {error}{" "}
          <button type="button" className="underline" onClick={reload}>
            重试
          </button>
        </InfoCallout>
      )}
      {row && (
        <Review
          row={row}
          saved={(result) => {
            setSaved(result);
            refresh();
          }}
          stale={!!error || loading}
          reload={reload}
        />
      )}
    </GlassModal>
  );
}

export function AdminFeedbackPage() {
  const { accountRequest } = useApp();
  const [state, setState] = useState("unresolved");
  const [filters] = useSearchParams();
  const [category, setCategory] = useState(() => (filters.get("category") === "request" ? "request" : ""));
  const [term, setTerm] = useState("");
  const [current, setCurrent] = useState("");
  const filtered = !!(term || state || category);
  const params = new URLSearchParams();
  if (state) params.set("status", state);
  if (category) params.set("category", category);
  if (term) {
    if (UUID_RE.test(term)) params.set("item_id", term.toLowerCase());
    else params.set("q", term);
  }
  const { rows, setRows, loading, error, reload, next, more } = useArrayPages<AdminFeedback>(
    "/admin/feedback?" + params,
    "feedback_id",
  );

  return (
    <div className="space-y-5">
      <SectionHeader
        title="读者反馈"
        actions={
          <RefreshButton failed={!!error} onClick={reload} loading={loading}>
            刷新
          </RefreshButton>
        }
      />
      <div className="admin-list-tools">
        <AdminSearch label="搜索反馈" placeholder="书名、反馈内容或书目 ID" value={term} onSearch={setTerm} />
        <div className="admin-list-filters">
          <GlassSelect
            aria-label="处理状态"
            data-filtered={(state && state !== "unresolved") || undefined}
            value={state}
            onChange={(event) => setState(event.target.value)}
          >
            <option value="unresolved">未解决</option>
            <option value="">全部状态</option>
            {Object.entries(FEEDBACK_STATES).map(([key, label]) => (
              <option key={key} value={key}>
                {label}
              </option>
            ))}
          </GlassSelect>
          <GlassSelect
            aria-label="反馈分类"
            data-filtered={!!category || undefined}
            value={category}
            onChange={(event) => setCategory(event.target.value)}
          >
            <option value="">所有分类</option>
            {Object.entries(FEEDBACK_CATEGORIES).map(([key, label]) => (
              <option key={key} value={key}>
                {label}
              </option>
            ))}
          </GlassSelect>
        </div>
      </div>
      {error && (
        <InfoCallout tone="warning">
          {error}{" "}
          <button type="button" className="underline" onClick={reload}>
            重试
          </button>
        </InfoCallout>
      )}
      {!rows.length && loading ? (
        <PageLoading />
      ) : rows.length ? (
        <GlassCard padding="none" className="divide-y divide-[var(--glass-border-subtle)] overflow-hidden">
          {rows.map((row) => (
            <div className="record-line" key={row.feedback_id}>
              <button
                className="flex w-full items-center gap-3 p-4 text-left text-sm -outline-offset-4 hover:bg-[var(--glass-bg-hover)] sm:p-5"
                onClick={() => setCurrent(row.feedback_id)}
              >
                <span className="min-w-0 flex-1 space-y-2">
                  <span className="flex flex-wrap items-center gap-2">
                    <GlassBadge
                      tone={
                        row.status === "resolved"
                          ? "success"
                          : row.status === "working"
                            ? "accent"
                            : "warning"
                      }
                    >
                      {FEEDBACK_STATES[row.status]}
                    </GlassBadge>
                    <span className="font-medium">{FEEDBACK_CATEGORIES[row.category]}</span>
                    <span className="text-xs text-[var(--ink-muted)]">
                      {formatShortDateTime(row.created_at)}
                    </span>
                  </span>
                  <span className="line-clamp-2 leading-6">
                    {row.title && <strong>《{row.title}》</strong>}
                    {row.message}
                  </span>
                  {row.delivery && (
                    <span className="block text-xs text-[var(--ink-muted)]">
                      外发通知 · {deliveryStates[row.delivery.state] || "状态未知"}
                    </span>
                  )}
                </span>
                <ChevronRight className="size-4 shrink-0 text-[var(--ink-muted)]" />
              </button>
              {row.status === "resolved" && (
                <RemoveRecords
                  title="删除已解决的反馈"
                  label={"删除反馈记录 " + formatShortDateTime(row.created_at)}
                  disabled={loading}
                  remove={() =>
                    accountRequest(
                      "/admin/feedback/" + row.feedback_id + "?revision=" + row.revision,
                      "DELETE",
                    )
                  }
                  onRemoved={() => {
                    if (rows.length === 1) void reload();
                    else setRows((current) => current.filter((item) => item.feedback_id !== row.feedback_id));
                  }}
                >
                  <p className="mb-2 line-clamp-2 font-semibold">{row.message}</p>
                  从后台反馈列表移除这条已解决的记录？读者的反馈和已发送的回复会保留。
                </RemoveRecords>
              )}
            </div>
          ))}
        </GlassCard>
      ) : (
        !error && (
          <GlassCard className="flex flex-wrap items-center justify-center gap-x-3 gap-y-1 text-center text-sm text-[var(--ink-muted)]">
            <p role="status">
              {term || category
                ? "没有匹配的反馈。"
                : state === "unresolved"
                  ? "暂无待处理的反馈。"
                  : "当前范围内暂无反馈。"}
            </p>
            {filtered && (
              <button
                type="button"
                className="text-link"
                onClick={() => {
                  setState("");
                  setCategory("");
                  setTerm("");
                }}
              >
                查看全部反馈
              </button>
            )}
          </GlassCard>
        )
      )}
      {more && (
        <div className="flex justify-center">
          <GlassButton onClick={next} loading={loading}>
            加载更多反馈
          </GlassButton>
        </div>
      )}
      {current && <FeedbackDetail id={current} close={() => setCurrent("")} refresh={reload} />}
    </div>
  );
}
