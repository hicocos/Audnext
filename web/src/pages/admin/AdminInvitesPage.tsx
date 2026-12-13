import { useState } from "react";
import { Link, useSearchParams } from "react-router";
import { ChevronRight, CircleCheck, CircleSlash, Plus, Ticket, X } from "lucide-react";
import { useApp } from "@/contexts/AppContext";
import { useAccountData } from "@/hooks/useAccountData";
import { formatShortDateTime, UUID_RE } from "@/lib/format";
import { accessName, serviceDays } from "@/lib/invitations";
import type { InviteBatch } from "@/lib/types";
import {
  GlassBadge,
  GlassButton,
  GlassCard,
  InfoCallout,
  RefreshButton,
  SectionHeader,
} from "@/components/glass";
import { AdminSearch } from "@/components/admin/AdminSearch";
import { CopyInvites } from "@/components/admin/invites/CopyInvites";
import { GenerateInvites } from "@/components/admin/invites/GenerateInvites";
import { InviteDetails } from "@/components/admin/invites/InviteDetails";
import { RemoveRecords } from "@/components/RemoveRecords";
import "@/styles/invites.css";

interface Ledger {
  items: InviteBatch[];
  next_after: string | null;
  statistics: { active: number; joined: number; revoked: number; pending: number };
}

const statusFilters = [
  { value: "active", key: "active", label: "可用", Icon: Ticket },
  { value: "used", key: "joined", label: "已注册", Icon: CircleCheck },
  { value: "revoked", key: "revoked", label: "已撤销", Icon: CircleSlash },
] as const;

export function AdminInvitesPage() {
  const { site, accountRequest } = useApp();
  const [params, setParams] = useSearchParams();
  const [filter, setFilter] = useState("");
  const [term, setTerm] = useState("");
  const [trail, setTrail] = useState<string[]>([]);
  const [detail, setDetail] = useState<InviteBatch>();
  const [resume, setResume] = useState<InviteBatch>();
  const group = params.get("group");
  const generating = params.get("issue") === "1";
  const query = new URLSearchParams();
  if (trail.length) query.set("after", trail[trail.length - 1]);
  if (filter) query.set("status", filter);
  if (term) query.set("q", term);
  const {
    data: current,
    placeholder,
    loading,
    error,
    reload,
  } = useAccountData<Ledger>("/admin/invites" + (query.size ? "?" + query : ""), {
    keepQueryPlaceholder: true,
  });
  const data = current ?? placeholder;
  const stats = data?.statistics;
  const opened = detail && (data?.items.find((row) => row.batch_id === detail.batch_id) || detail);

  function toggleFilter(value: string) {
    setFilter(value === filter ? "" : value);
    setTrail([]);
  }

  function afterRemoval() {
    setDetail(undefined);
    // Keep filters and position unless the last row of the page disappeared.
    if (trail.length && data?.items.length === 1 && !data.next_after) setTrail(trail.slice(0, -1));
    reload();
  }

  function closeEditor() {
    setResume(undefined);
    if (generating) setParams({}, { replace: true });
  }

  return (
    <div className="space-y-5 admin-invites">
      <SectionHeader
        title="邀请码"
        actions={
          <>
            <RefreshButton
              size="icon"
              aria-label="刷新邀请码"
              loading={loading && !placeholder}
              disabled={!!placeholder}
              failed={!!error}
              onClick={reload}
            />
            <GlassButton variant="tinted" onClick={() => setParams({ issue: "1" })}>
              <Plus size={18} aria-hidden="true" />
              生成邀请码
            </GlassButton>
          </>
        }
      />
      {(site?.maintenance || site?.registration === "closed") && (
        <InfoCallout tone="warning">
          {site.maintenance ? "站点维护中" : "注册已关闭"}，当前无法使用邀请码。
          <Link className="underline" to="/admin/settings?tab=access">
            注册设置
          </Link>
        </InfoCallout>
      )}
      <div className="invite-tools">
        <AdminSearch
          label="搜索邀请批次"
          placeholder="搜索备注或角色组"
          value={term}
          onSearch={(value) => {
            setTerm(value);
            setTrail([]);
          }}
        />
      </div>
      <div className="invite-stats" role="group" aria-label="按邀请状态筛选" aria-busy={loading}>
        {statusFilters.map(({ value, label, key, Icon }) => (
          <button type="button" key={key} aria-pressed={filter === value} onClick={() => toggleFilter(value)}>
            <span>
              <Icon size={16} aria-hidden="true" />
              {label}
            </span>
            <b>{stats?.[key].toLocaleString("zh-CN") ?? "—"}</b>
          </button>
        ))}
        {(filter === "pending" || !!stats?.pending) && (
          <button
            type="button"
            className="pending-invites"
            aria-pressed={filter === "pending"}
            onClick={() => toggleFilter("pending")}
          >
            {stats?.pending ?? "—"} 个批次未完成 <ChevronRight size={14} />
          </button>
        )}
      </div>
      <div className="invite-list-tools">
        {filter ? (
          <GlassButton variant="ghost" size="sm" onClick={() => toggleFilter("")}>
            <X size={15} aria-hidden="true" />
            清除筛选
          </GlassButton>
        ) : (
          <h2>{term ? "搜索结果" : "全部批次"}</h2>
        )}
        <RemoveRecords
          label={filter === "active" ? "清理可用码" : filter ? "清理邀请记录" : "清理失效码"}
          text={filter === "active" ? "清理可用码" : filter ? "清理" : "清理失效码"}
          title={filter === "active" ? "清理可用邀请码" : "清理邀请记录"}
          disabled={!current?.items.length || loading || !!error || filter === "pending"}
          cleanup={{
            path: "/admin/invites/cleanup",
            scope: {
              status: filter || "inactive",
              ...(term && { q: term }),
            },
          }}
          onRemoved={() => {
            setTrail([]);
            reload();
          }}
        >
          清理{term ? "搜索「" + term + "」匹配的" : "所有批次中"}
          {filter === "active"
            ? "仍可使用"
            : filter === "used"
              ? "已使用"
              : filter === "revoked"
                ? "已撤销"
                : "已使用和已撤销"}
          的记录，包含其他页。
          {filter === "active" ? "这些邀请码和链接会立即失效。" : "可用码会保留。"}
          未完成批次和已注册账号不受影响。删除后无法恢复。
        </RemoveRecords>
      </div>
      {error && (
        <InfoCallout tone="warning">
          {error}{" "}
          <button type="button" className="underline" onClick={reload}>
            重试
          </button>
        </InfoCallout>
      )}
      <div className="invite-results" aria-busy={loading}>
        {loading && (
          <span role="status" className="sr-only">
            正在更新邀请记录
          </span>
        )}
        {loading && !data && <div className="invite-first-load" aria-hidden="true" />}
        <div inert={!!placeholder}>
          {data &&
            (data.items.length ? (
              <GlassCard padding="none" className="invite-ledger">
                {data.items.map((row) => {
                  const access = accessName(row);
                  const title = row.note || access;
                  const records = row.active + row.used + row.revoked;
                  return (
                    <article key={row.batch_id} aria-label={title} className="invite-row">
                      <button type="button" className="invite-entry" onClick={() => setDetail(row)}>
                        <span className="invite-emblem">
                          <Ticket size={21} />
                        </span>
                        <span className="min-w-0">
                          <strong>{title}</strong>
                          <span className="invite-meta">
                            {row.note && <span>{access}</span>}
                            <span className="invite-days">{serviceDays(row.membership_days)}</span>
                            <span>{formatShortDateTime(row.created_at)}</span>
                          </span>
                        </span>
                        <span className="invite-tally">
                          {row.pending ? (
                            <GlassBadge tone="warning">
                              已生成 {row.generated} / {row.quantity}
                            </GlassBadge>
                          ) : row.active ? (
                            <b>
                              {row.active} / {records} 可用
                            </b>
                          ) : (
                            <GlassBadge tone={row.used === records ? "accent" : "neutral"}>
                              {row.used === records
                                ? "已使用"
                                : row.revoked === records
                                  ? "已撤销"
                                  : "无可用码"}
                            </GlassBadge>
                          )}
                          {row.joined > 0 && <span>已注册 {row.joined} 人</span>}
                        </span>
                        <ChevronRight size={17} className="text-[var(--ink-muted)]" />
                      </button>
                      <div className="invite-row-actions">
                        {row.active > 0 && (
                          <CopyInvites
                            compact
                            batch={row.batch_id}
                            multiple={row.active > 1}
                            onChange={reload}
                          />
                        )}
                        <RemoveRecords
                          disabled={loading}
                          text="删除"
                          label={"删除邀请记录 " + title + " " + formatShortDateTime(row.created_at)}
                          title={records === 1 && !row.pending ? "删除邀请记录" : "删除整批邀请记录"}
                          remove={() =>
                            accountRequest(
                              "/admin/invites/batches/" +
                                row.batch_id +
                                (row.active || row.pending ? "?revoke=true" : ""),
                              "DELETE",
                            )
                          }
                          success={row.active ? "已删除本批记录，可用码和链接已失效" : "已删除本批记录"}
                          onRemoved={afterRemoval}
                        >
                          删除「{title}」在 {formatShortDateTime(row.created_at)} 生成的整批记录？
                          {row.pending && "未完成的生成任务也会停止。"}
                          {row.active > 0 && (
                            <strong className="block text-[var(--danger)]">
                              本批 {row.active} 个可用码和对应链接会立即失效。
                            </strong>
                          )}
                          共 {records} 条记录，已注册账号、服务期限和角色组权限均保留。删除后无法恢复。
                        </RemoveRecords>
                      </div>
                    </article>
                  );
                })}
              </GlassCard>
            ) : (
              <GlassCard className="invite-empty">
                <span className="invite-emblem">
                  <Ticket size={25} aria-hidden="true" />
                </span>
                <h2>{term || filter || trail.length ? "没有符合条件的邀请批次" : "还没有生成邀请码"}</h2>
                {!term && !filter && !trail.length && <p>生成后可单独或批量复制邀请码和注册链接。</p>}
                {(term || filter || trail.length > 0) && (
                  <GlassButton
                    variant="subtle"
                    onClick={() => {
                      setTerm("");
                      setFilter("");
                      setTrail([]);
                    }}
                  >
                    查看全部
                  </GlassButton>
                )}
              </GlassCard>
            ))}
          {(trail.length > 0 || data?.next_after) && (
            <div className="invite-pagination">
              {trail.length > 0 && (
                <GlassButton size="sm" onClick={() => setTrail(trail.slice(0, -1))}>
                  上一页
                </GlassButton>
              )}
              <span>第 {trail.length + 1} 页</span>
              {data?.next_after && (
                <GlassButton size="sm" onClick={() => setTrail([...trail, data.next_after!])}>
                  下一页
                </GlassButton>
              )}
            </div>
          )}
        </div>
      </div>
      {(generating || resume) && (
        <GenerateInvites
          groupId={group && UUID_RE.test(group) ? group : undefined}
          resume={resume}
          onClose={closeEditor}
          reload={reload}
          onGenerated={(batch) => {
            closeEditor();
            setTerm("");
            setFilter("");
            setTrail([]);
            setDetail(batch);
            reload();
          }}
        />
      )}
      {opened && (
        <InviteDetails
          key={opened.batch_id}
          batch={opened}
          onRemoved={afterRemoval}
          onClose={() => {
            setDetail(undefined);
            reload();
          }}
          onResume={() => {
            setResume(opened);
            setDetail(undefined);
          }}
          reload={reload}
        />
      )}
    </div>
  );
}
