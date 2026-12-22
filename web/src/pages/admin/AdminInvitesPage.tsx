import { useCallback, useEffect, useState } from "react";
import { Link, useSearchParams } from "react-router";
import {
  ArrowLeft,
  CalendarPlus,
  ChevronRight,
  Layers3,
  List,
  Plus,
  Search,
  Ticket,
  UserPlus,
} from "lucide-react";
import { useApp } from "@/contexts/AppContext";
import { useVisibleRefresh } from "@/hooks/useVisibleRefresh";
import { formatShortDateTime as date, UUID_RE } from "@/lib/format";
import { describeError } from "@/lib/api";
import {
  actions,
  endpoint,
  grantLabel,
  kindLabels,
  maskedCode,
  states,
  supports,
  targetLabel,
  type BatchSummary,
  type CodeAction,
  type CodeEntry,
  type CodeKind,
  type CodeStatus,
  type Ledger,
} from "@/lib/invitations";
import {
  GlassButton,
  GlassCard,
  GlassTabs,
  InfoCallout,
  RefreshButton,
  SectionHeader,
} from "@/components/glass";
import { AdminSearch } from "@/components/admin/AdminSearch";
import { Pager } from "@/components/Pager";
import { CopyCodes } from "@/components/admin/invites/CopyInvites";
import { GenerateInvites } from "@/components/admin/invites/GenerateInvites";
import {
  CodeState,
  ConfirmChange,
  InviteDetails,
  type Change,
} from "@/components/admin/invites/InviteDetails";
import "@/styles/invites.css";

const modes = [
  { value: "single" as const, label: "按码", icon: <List size={15} /> },
  { value: "batch" as const, label: "按批次", icon: <Layers3 size={15} /> },
];

function SelectionBar({
  items,
  clear,
  change,
}: {
  items: CodeEntry[];
  clear: () => void;
  change: (v: Change) => void;
}) {
  const kind = items[0].kind;
  const copy = items.filter((v) => v.status === "active" && v.suffix);
  return (
    <div className="code-selection">
      <strong>已选 {items.length} 个</strong>
      {copy.length < items.length && <span className="code-muted">可复制 {copy.length} 个</span>}
      {copy.length > 0 && <CopyCodes selection={{ kind, ids: copy.map((v) => v.code_id) }} exportable />}
      {(Object.keys(actions) as CodeAction[]).map((action) => {
        const eligible = items.filter((v) => supports(v, action));
        if (!eligible.length) return null;
        return (
          <GlassButton
            key={action}
            size="sm"
            variant="subtle"
            className={action === "delete" || action === "revoke" ? "code-risk" : ""}
            onClick={() =>
              change({
                action,
                selection: { kind, ids: eligible.map((v) => v.code_id) },
                label: "已选 " + items.length + " 个，符合条件 " + eligible.length + " 个",
              })
            }
          >
            {actions[action]} {eligible.length}
          </GlassButton>
        );
      })}
      <GlassButton variant="ghost" size="sm" onClick={clear}>
        取消选择
      </GlassButton>
    </div>
  );
}

type Row = CodeEntry | BatchSummary;

export function AdminInvitesPage() {
  const [params] = useSearchParams();
  const kind = params.get("kind") === "renewal" ? "renewal" : "invite";
  // Browser back/forward must discard stale filters, selections and open secrets.
  return <Management key={kind} kind={kind} />;
}

function Management({ kind }: { kind: CodeKind }) {
  const { site, accountRequest } = useApp();
  const [params, setParams] = useSearchParams();
  const name = kindLabels[kind];
  const invitation = kind === "invite";
  const group = params.get("group");
  const creating = params.get("issue") === "1";
  const [status, setStatus] = useState<CodeStatus | "">("");
  const [query, search] = useState("");
  const [mode, setMode] = useState<"single" | "batch">("single");
  const [batch, filterBatch] = useState<string>();
  const [page, setPage] = useState(1);
  const [data, setData] = useState<Ledger>();
  const [error, fail] = useState("");
  const [busy, loading] = useState(true);
  const [refresh, tick] = useState(0);
  const [selected, select] = useState<string[]>([]);
  const [detail, open] = useState<Row>();
  const [resume, setResume] = useState<BatchSummary>();
  const [change, confirm] = useState<Change>();
  const reload = useCallback(() => tick((n) => n + 1), []);
  const batches = mode === "batch";
  const shown = data?.items ?? [];
  const codes = shown.filter((v): v is CodeEntry => "code_id" in v);
  const selection = codes.filter((v) => selected.includes(v.code_id));
  const checked = !!codes.length && selection.length === codes.length;
  const stats = data?.statistics;
  function reset() {
    select([]);
    setPage(1);
    search("");
    setStatus("");
    filterBatch(undefined);
    open(undefined);
    setData(undefined);
  }
  function gotoBatch(id: string) {
    reset();
    setMode("single");
    filterBatch(id);
    closeEditor();
  }
  function closeEditor() {
    setResume(undefined);
    if (creating) setParams(invitation ? {} : { kind }, { replace: true });
  }
  function dismiss() {
    select([]);
    confirm(undefined);
    open(undefined);
    reload();
  }
  useEffect(() => {
    const controller = new AbortController();
    const signal = controller.signal;
    fail("");
    loading(true);
    void accountRequest<Ledger>(
      endpoint + "/list",
      "POST",
      {
        kind,
        batch_id: batch,
        q: query || null,
        status: status || null,
        page,
        batches,
      },
      undefined,
      signal,
    )
      .then((next) => {
        if (signal.aborted) return;
        setData(next);
        if (next.page !== page) setPage(next.page);
        select((ids) => ids.filter((id) => next.items.some((x) => "code_id" in x && x.code_id === id)));
      })
      .catch((e) => {
        if (!signal.aborted) {
          fail(describeError(e));
          setData(undefined);
        }
      })
      .finally(() => {
        if (!signal.aborted) loading(false);
      });
    return () => controller.abort();
  }, [accountRequest, kind, batch, query, status, page, batches, refresh]);
  useVisibleRefresh(!busy && !creating && !detail && !resume && !change && !selected.length, reload, 30000, {
    onFocus: true,
    minInterval: 3000,
  });
  const visit = (p: number) => {
    setPage(p);
    select([]);
  };
  const choose = (type: CodeKind) => {
    if (type === kind) return;
    setParams(type === "invite" ? {} : { kind: type });
  };
  const filters = ["", ...Object.keys(states)] as (CodeStatus | "")[];
  const issue = () => setParams({ kind, issue: "1" });
  const empty = !!query || !!status || !!batch;
  return (
    <div className="code-manager space-y-4">
      <SectionHeader
        title="邀请码与续期码"
        actions={
          <>
            <RefreshButton
              size="icon"
              aria-label="刷新记录"
              loading={busy}
              failed={!!error}
              onClick={reload}
            />
            <GlassButton variant="tinted" onClick={issue}>
              <Plus size={17} />
              生成{name}
            </GlassButton>
          </>
        }
      />
      <div role="group" aria-label="选择码类型" className="code-kinds">
        {(["invite", "renewal"] as const).map((type) => {
          const Icon = type === "invite" ? UserPlus : CalendarPlus;
          return (
            <button
              type="button"
              key={type}
              onClick={() => choose(type)}
              aria-pressed={kind === type}
              aria-label={kindLabels[type]}
            >
              <span className="code-emblem">
                <Icon size={21} />
              </span>
              <span>
                <b>{kindLabels[type]}</b>
                <small>{type === "invite" ? "注册新账号并授予角色组" : "为已有读者延长会员期限"}</small>
              </span>
            </button>
          );
        })}
      </div>
      {invitation && (site?.maintenance || site?.registration === "closed") && (
        <InfoCallout tone="warning">
          站点当前暂停注册，邀请码暂时无法使用。
          <Link to="/admin/settings?tab=access" className="underline">
            注册设置
          </Link>
        </InfoCallout>
      )}
      {!invitation && site?.maintenance && (
        <InfoCallout tone="warning">站点维护中，读者暂时无法兑换续期码。</InfoCallout>
      )}
      <GlassCard padding="none" className="code-ledger">
        <div className="code-tools">
          <AdminSearch
            label={"搜索" + name}
            placeholder="输入完整码、备注或用户名"
            value={query}
            onSearch={(q) => {
              search(q);
              visit(1);
            }}
          />
          <GlassTabs
            items={modes}
            value={mode}
            size="sm"
            onChange={(v) => {
              if (v !== mode) {
                setData(undefined);
                setMode(v);
                filterBatch(undefined);
                visit(1);
              }
            }}
            ariaLabel="列表视图"
          />
        </div>
        {batch && (
          <div className="code-batch-focus">
            <button
              type="button"
              onClick={() => {
                reset();
                setMode("batch");
              }}
            >
              <ArrowLeft size={15} />
              全部批次
            </button>
            <span>批次 {batch.slice(0, 8)}</span>
            <CopyCodes selection={{ kind, batch_id: batch }} exportable disabled={!stats?.active} />
          </div>
        )}
        <div className="code-filters" role="group" aria-label="筛选状态">
          {filters.map((s) => (
            <button
              key={s}
              aria-pressed={status === s}
              type="button"
              onClick={() => {
                setStatus(s);
                visit(1);
              }}
            >
              {s ? states[s] : "全部"} <b>{stats?.[s || "total"] ?? "–"}</b>
            </button>
          ))}
        </div>
        {selection.length > 0 && <SelectionBar items={selection} clear={() => select([])} change={confirm} />}
        {error && (
          <InfoCallout tone="warning">
            {error}{" "}
            <button type="button" onClick={reload} className="underline">
              重试
            </button>
          </InfoCallout>
        )}
        <div className="code-display" aria-busy={busy} inert={busy || !!error}>
          {shown.length > 0 && (
            <>
              <div className="code-columns code-header" data-mode={mode}>
                {!batches && (
                  <input
                    type="checkbox"
                    aria-label="选择本页"
                    checked={checked}
                    ref={(n) => {
                      if (n) n.indeterminate = !!selection.length && !checked;
                    }}
                    onChange={() => select(checked ? [] : codes.map((v) => v.code_id))}
                  />
                )}
                <span>{batches ? "批次与备注" : name + "与备注"}</span>
                <span>{invitation ? "期限与授权" : "期限与适用账号"}</span>
                <span>{batches ? "可用 / 总数" : "状态与使用次数"}</span>
                <span>兑换截止</span>
                <span>操作</span>
              </div>
              {!batches && (
                <label className="code-mobile-select">
                  <input
                    type="checkbox"
                    checked={checked}
                    onChange={() => select(checked ? [] : codes.map((v) => v.code_id))}
                  />
                  选择本页
                </label>
              )}
            </>
          )}
          {shown.map((row) => {
            const single = "code_id" in row;
            const key = single ? row.code_id : row.batch_id;
            const label = single ? maskedCode(row) : row.note || "批次 " + row.batch_id.slice(0, 8);
            const target = targetLabel(row);
            return (
              <article
                key={key}
                data-mode={single ? "single" : "batch"}
                className="code-columns code-row"
                aria-label={label}
              >
                {single && (
                  <input
                    type="checkbox"
                    checked={selected.includes(key)}
                    onChange={(e) =>
                      select(e.target.checked ? [...selected, key] : selected.filter((id) => id !== key))
                    }
                    aria-label={"选择 " + label}
                  />
                )}
                <button
                  type="button"
                  className="code-lead"
                  onClick={() => open(row)}
                  title={"查看详情 · " + label}
                >
                  {single ? <code>{label}</code> : <b>{label}</b>}
                  <small>
                    {single
                      ? row.note || "批次 " + row.batch_id.slice(0, 8)
                      : (row.note ? row.batch_id.slice(0, 8) + " · " : "") + date(row.created_at)}
                    {row.pending ? " · 生成中" : ""}
                  </small>
                </button>
                <div className="code-grant">
                  <b>{grantLabel(row)}</b>
                  <small>
                    {invitation
                      ? [row.group_name || "历史授权", row.target].filter(Boolean).join(" · ")
                      : target + (row.max_uses > 1 ? " · 每人 " + row.per_user_limit + " 次" : "")}
                  </small>
                </div>
                <div className="code-state">
                  {single ? (
                    <CodeState status={row.status} />
                  ) : (
                    <b>
                      {row.active} / {row.total} 可用
                    </b>
                  )}
                  <small>
                    {row.pending
                      ? "已生成 " + row.generated + " / " + row.quantity
                      : single
                        ? "已用 " + row.uses + " / " + row.max_uses + " 次"
                        : "已用 " + row.uses + " 次"}
                  </small>
                </div>
                <div className="code-ends">
                  <span>{row.expires_at ? date(row.expires_at) : "不限时间"}</span>
                </div>
                <div className="code-row-actions">
                  {(single ? row.status === "active" && row.suffix : row.active > 0) && (
                    <CopyCodes selection={single ? { kind, ids: [key] } : { kind, batch_id: key }} compact />
                  )}
                  <GlassButton
                    size="sm"
                    variant="ghost"
                    onClick={() => open(row)}
                    aria-label={"管理 " + label}
                  >
                    管理
                    <ChevronRight size={14} />
                  </GlassButton>
                </div>
              </article>
            );
          })}
          {data && !shown.length && (
            <div className="code-empty">
              <span className="code-emblem">{empty ? <Search size={24} /> : <Ticket size={24} />}</span>
              <h2>{empty ? "没有符合条件的记录" : "还没有生成" + name}</h2>
              <p>
                {empty
                  ? "换个关键词，或清除当前筛选。"
                  : invitation
                    ? "选择角色组，设置新读者的会员期限，再分享邀请码或注册链接。"
                    : "设置延长天数，将续期码发给已有读者。网页兑换无需启用 Telegram。"}
              </p>
              <GlassButton size="sm" variant="subtle" onClick={empty ? reset : issue}>
                {empty ? "清除筛选" : "生成第一批"}
              </GlassButton>
            </div>
          )}
          {busy && !data && (
            <div role="status" className="code-empty">
              正在读取{name}…
            </div>
          )}
        </div>
        {data && (
          <div className="code-footer">
            <span>
              共 {data.total} {batches ? "个批次" : "个码"} · {invitation ? "注册" : "兑换"}{" "}
              {stats?.redemptions ?? 0} 次
            </span>
            <Pager
              label="管理记录翻页"
              current={data.page}
              total={data.total_pages}
              busy={busy}
              first={page > 2 ? () => visit(1) : undefined}
              next={page < data.total_pages ? () => visit(page + 1) : undefined}
              previous={page > 1 ? () => visit(page - 1) : undefined}
            />
          </div>
        )}
      </GlassCard>
      {!invitation && (
        <p className="code-muted">
          读者可以在「我的 → 账户概览」兑换，到期后 7 天内也可在登录页续期。
          <Link to="/admin/telegram?tab=services" className="underline">
            设置 Telegram 私聊兑换
          </Link>
        </p>
      )}
      {(creating || resume) && (
        <GenerateInvites
          kind={kind}
          resume={resume}
          groupId={group && UUID_RE.test(group) ? group : undefined}
          onClose={closeEditor}
          viewBatch={gotoBatch}
          reload={reload}
        />
      )}
      {detail && (
        <InviteDetails
          row={detail}
          onClose={() => {
            open(undefined);
            reload();
          }}
          change={confirm}
          viewBatch={gotoBatch}
          resume={(b) => {
            open(undefined);
            setResume(b);
          }}
        />
      )}
      {change && <ConfirmChange value={change} onClose={() => confirm(undefined)} done={dismiss} />}
    </div>
  );
}
