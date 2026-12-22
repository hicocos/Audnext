import { useState, useEffect } from "react";
import { ArrowRight, Eye, EyeOff, Pause, Play, Ban, Trash2 } from "lucide-react";
import { GlassBadge, GlassButton, GlassModal, InfoCallout } from "@/components/glass";
import { useApp } from "@/contexts/AppContext";
import { useToast } from "@/contexts/ToastContext";
import { ApiError, describeError } from "@/lib/api";
import { formatFullDateTime as date } from "@/lib/format";
import {
  actions,
  endpoint,
  kindLabels,
  displayCode,
  grantLabel,
  maskedCode,
  receiveCodes,
  states,
  supports,
  targetLabel,
  type BatchSummary,
  type CodeEntry,
  type CodeAction,
  type CodeStatus,
  type Selection,
} from "@/lib/invitations";
import { CopyCodes } from "./CopyInvites";
import { RedemptionLog } from "./RedemptionLog";

const actionIcons = { disable: Pause, enable: Play, revoke: Ban, delete: Trash2 };
export type Change = { selection: Selection; action: CodeAction; label: string };
type Snapshot = { count: number; more: boolean; snapshot: string };
const danger = (action: CodeAction) => action === "delete" || action === "revoke";

export function CodeState({ status }: { status: CodeStatus }) {
  const tones = {
    active: "success",
    disabled: "warning",
    revoked: "danger",
    expired: "neutral",
    used: "neutral",
  } as const;
  return <GlassBadge tone={tones[status]}>{states[status]}</GlassBadge>;
}

export function CodeActions({ row, change }: { row: CodeEntry | BatchSummary; change: (v: Change) => void }) {
  const single = "code_id" in row;
  const selection: Selection = single
    ? { kind: row.kind, ids: [row.code_id] }
    : { kind: row.kind, batch_id: row.batch_id };
  const label = single
    ? maskedCode(row)
    : [row.note, "批次 " + row.batch_id.slice(0, 8)].filter(Boolean).join(" · ");
  const available = (action: CodeAction) => {
    if (single) return supports(row, action);
    if (row.pending) return action === "revoke";
    if (action === "disable") return row.active > 0;
    if (action === "enable") return row.disabled > 0;
    if (action === "revoke") return row.active + row.disabled > 0;
    return row.unused > 0;
  };
  return (
    <div className="code-actions">
      {(Object.keys(actions) as CodeAction[]).filter(available).map((action) => {
        const Icon = actionIcons[action];
        const title = single
          ? actions[action]
          : action === "delete"
            ? "删除未用码"
            : row.pending
              ? "停止生成并撤销"
              : actions[action] + "整批";
        return (
          <GlassButton
            key={action}
            variant="subtle"
            size="sm"
            className={danger(action) ? "code-risk" : ""}
            onClick={() => change({ selection, action, label })}
          >
            <Icon size={15} />
            {title}
          </GlassButton>
        );
      })}
    </div>
  );
}

export function ConfirmChange({
  value,
  onClose,
  done,
}: {
  value: Change;
  onClose: () => void;
  done: () => void;
}) {
  const { accountRequest } = useApp();
  const { notify } = useToast();
  const [preview, setPreview] = useState<Snapshot>();
  const [busy, setBusy] = useState(false);
  const [error, fail] = useState("");
  const { action, selection, label } = value;
  const name = kindLabels[selection.kind];
  const verb = actions[action];
  useEffect(() => {
    const c = new AbortController();
    void accountRequest<Snapshot>(endpoint + "/change", "POST", { ...selection, action }, undefined, c.signal)
      .then((v) => {
        if (!c.signal.aborted) setPreview(v);
      })
      .catch((e) => {
        if (!c.signal.aborted)
          fail(
            e instanceof ApiError && e.code === "STATE_CONFLICT"
              ? "状态已变化，已使用的码不能删除。请刷新后重试。"
              : describeError(e),
          );
      });
    return () => c.abort();
  }, [accountRequest, selection, action]);
  async function submit() {
    if (!preview || busy) return;
    setBusy(true);
    try {
      const re = await accountRequest<Snapshot>(endpoint + "/change", "POST", {
        ...selection,
        action,
        snapshot: preview.snapshot,
      });
      notify(re.count ? "已" + verb + " " + re.count + " 个" + name : "已停止后续生成", "success");
      done();
    } catch (e) {
      fail(
        e instanceof ApiError && e.status === 409
          ? "记录已变化，本次操作未执行。请刷新后重新选择。"
          : describeError(e),
      );
    } finally {
      setBusy(false);
    }
  }
  return (
    <GlassModal
      open
      title={verb + name}
      size="sm"
      onClose={() => !busy && onClose()}
      footer={
        <>
          <GlassButton disabled={busy} onClick={onClose}>
            取消
          </GlassButton>
          <GlassButton
            variant={danger(action) ? "danger" : "tinted"}
            disabled={!preview || !!error}
            loading={busy}
            onClick={submit}
          >
            确认{verb}
          </GlassButton>
        </>
      }
    >
      <div className="space-y-3 text-sm">
        <p className="break-all">{label}</p>
        {preview && (
          <>
            <p className="font-semibold text-base">
              {preview.count ? "将" + verb + " " + preview.count + " 个" + name : "将停止本批后续生成"}
            </p>
            <p>
              {action === "disable"
                ? "这些码会立即暂停使用。启用后可继续使用剩余次数。"
                : action === "enable"
                  ? "未过期的停用码将恢复使用，不会重置已使用次数。"
                  : action === "revoke"
                    ? "剩余次数将永久失效，已经注册的账号和兑换过的期限不受影响。"
                    : "仅删除从未使用的码，删除后无法恢复。已使用的码和核销记录会保留。"}
            </p>
            {preview.more && (
              <InfoCallout tone="warning">一次最多处理 10,000 个码，剩余记录可稍后继续处理。</InfoCallout>
            )}
          </>
        )}
        {error ? (
          <p role="alert" className="text-[var(--danger)]">
            {error}
          </p>
        ) : (
          !preview && <p role="status">正在核对记录…</p>
        )}
      </div>
    </GlassModal>
  );
}

export function InviteDetails({
  row,
  onClose,
  change,
  viewBatch,
  resume,
}: {
  row: CodeEntry | BatchSummary;
  onClose: () => void;
  change: (v: Change) => void;
  viewBatch: (id: string) => void;
  resume: (b: BatchSummary) => void;
}) {
  const { accountRequest } = useApp();
  const [clear, setClear] = useState("");
  const [busy, setBusy] = useState(false);
  const [error, fail] = useState("");
  const single = "code_id" in row;
  const title = kindLabels[row.kind];
  const active = single ? row.status === "active" : row.active > 0;
  const selection: Selection = single
    ? { kind: row.kind, ids: [row.code_id] }
    : { kind: row.kind, batch_id: row.batch_id };
  async function reveal() {
    if (clear) {
      setClear("");
      return;
    }
    setBusy(true);
    try {
      fail("");
      const [first] = await receiveCodes(accountRequest, selection, new AbortController().signal);
      setClear(displayCode(first.code, row.kind));
    } catch (err) {
      fail(describeError(err));
    } finally {
      setBusy(false);
    }
  }
  useEffect(() => {
    if (!clear) return;
    const timer = setTimeout(() => setClear(""), 30000);
    const hide = () => {
      if (document.hidden) setClear("");
    };
    document.addEventListener("visibilitychange", hide);
    return () => {
      clearTimeout(timer);
      document.removeEventListener("visibilitychange", hide);
    };
  }, [clear]);
  return (
    <GlassModal open title={title + (single ? "详情" : "批次")} onClose={onClose}>
      <div className="space-y-4 code-detail">
        <div className="code-info">
          <div className="code-split">
            {single ? (
              <>
                <code>{clear || maskedCode(row)}</code>
                <CodeState status={row.status} />
              </>
            ) : (
              <>
                <strong>{row.note || "未备注批次"}</strong>
                <GlassBadge>
                  {row.active} / {row.total} 可用
                </GlassBadge>
              </>
            )}
          </div>
          {active && (
            <div className="code-actions">
              {single && row.suffix && (
                <GlassButton variant="subtle" size="sm" loading={busy} onClick={reveal}>
                  {clear ? <EyeOff size={15} /> : <Eye size={15} />}
                  {clear ? "隐藏" : "查看完整码"}
                </GlassButton>
              )}
              {(!single || row.suffix) && <CopyCodes selection={selection} exportable={!single} />}
              {single && !row.suffix && <p className="code-muted">此历史码仅能用原码兑换，无法重新显示。</p>}
            </div>
          )}
          {error && <p role="alert">{error}</p>}
        </div>
        <dl>
          <dt>会员期限</dt>
          <dd>{grantLabel(row)}</dd>
          {row.kind === "invite" && (
            <>
              <dt>授权角色组</dt>
              <dd>{row.group_name || "历史授权"}</dd>
            </>
          )}
          <dt>适用账号</dt>
          <dd>{targetLabel(row)}</dd>
          <dt>使用次数</dt>
          <dd>
            {row.uses} / {single ? row.max_uses : row.capacity}
            {row.kind === "renewal" && " · 每人每码最多 " + row.per_user_limit + " 次"}
          </dd>
          <dt>兑换截止</dt>
          <dd>{row.expires_at ? date(row.expires_at) : "不限时间"}</dd>
          <dt>生成时间</dt>
          <dd>{date(row.created_at)}</dd>
          <dt>发放人</dt>
          <dd>{row.issuer}</dd>
          <dt>批次编号</dt>
          <dd>
            {row.batch_id.slice(0, 8)}
            {single && " · 第 " + row.position + " 个"}
          </dd>
          <dt>备注</dt>
          <dd>{row.note || "无"}</dd>
        </dl>
        <div className="code-split">
          <GlassButton size="sm" variant="ghost" onClick={() => viewBatch(row.batch_id)}>
            查看本批 <ArrowRight size={14} />
          </GlassButton>
          {!single && row.pending && row.mine && (
            <GlassButton size="sm" variant="tinted" onClick={() => resume(row)}>
              继续生成
            </GlassButton>
          )}
        </div>
        <CodeActions row={row} change={change} />
        {single && row.uses > 0 && <RedemptionLog row={row} />}
      </div>
    </GlassModal>
  );
}
