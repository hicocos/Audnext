import { useState } from "react";
import { CalendarClock, Brush } from "lucide-react";
import { useApp } from "@/contexts/AppContext";
import { useToast } from "@/contexts/ToastContext";
import { describeError } from "@/lib/api";
import { eventLabels, routineActions, type AuditPolicy } from "@/lib/audit";
import { GlassButton, GlassModal, GlassSelect, InfoCallout } from "@/components/glass";

interface Preview {
  through: number;
  confirmed: boolean;
  count: number;
}

export function AuditCleanup({
  policy,
  close,
  reload,
}: {
  policy: AuditPolicy;
  close: () => void;
  reload: () => void;
}) {
  const { accountRequest } = useApp();
  const { notify } = useToast();
  const [retention, setRetention] = useState(String(policy.routine_days));
  const [days, setDays] = useState("7");
  const [action, setAction] = useState("");
  const [preview, setPreview] = useState<Preview>();
  const [mode, setMode] = useState<"auto" | "manual">("manual");
  const [confirm, setConfirm] = useState(false);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState("");
  const automatic = mode === "auto";
  const request = async (commit = false) => {
    if (busy) return;
    setBusy(true);
    setError("");
    try {
      if (automatic) {
        if (!commit && Number(retention) < policy.routine_days) {
          setConfirm(true);
          return;
        }
        await accountRequest("/admin/events/policy", "PUT", {
          routine_days: Number(retention),
          revision: policy.revision,
        });
        notify("已保存自动清理设置", "success");
      } else {
        const result = await accountRequest<Preview>("/admin/events/cleanup", "POST", {
          days: Number(days),
          ...(action ? { action } : {}),
          ...(commit && preview ? { confirm: true, through: preview.through, expected: preview.count } : {}),
        });
        if (!result.confirmed) {
          setPreview(result);
          if (result.count > 0) setConfirm(true);
          return;
        }
        notify("已清理 " + result.count.toLocaleString("zh-CN") + " 条日常日志", "success");
      }
      close();
      reload();
    } catch (e) {
      setError(describeError(e));
      setConfirm(false);
      setPreview(undefined);
    } finally {
      setBusy(false);
    }
  };
  return (
    <GlassModal
      open
      title="日志清理"
      onClose={() => !busy && close()}
      size="sm"
      footer={
        <>
          <GlassButton disabled={busy} onClick={close}>
            关闭
          </GlassButton>
          <GlassButton
            loading={busy && !confirm}
            disabled={busy || (automatic && Number(retention) === policy.routine_days)}
            onClick={() => request()}
            variant="tinted"
          >
            {automatic ? "保存设置" : "预览清理范围"}
          </GlassButton>
        </>
      }
    >
      <div className="space-y-4">
        <div className="choice-strip">
          <button
            type="button"
            aria-pressed={!automatic}
            onClick={() => {
              setMode("manual");
              setError("");
            }}
          >
            <Brush size={16} />
            立即清理
          </button>
          <button
            type="button"
            aria-pressed={automatic}
            onClick={() => {
              setMode("auto");
              setError("");
            }}
          >
            <CalendarClock size={16} />
            自动清理
          </button>
        </div>
        {automatic ? (
          <>
            <GlassSelect
              label="日常日志保留时长"
              value={retention}
              onChange={(e) => setRetention(e.target.value)}
            >
              {[7, 14, 30, 60, 90, 180].map((d) => (
                <option key={d} value={d}>
                  {d} 天
                </option>
              ))}
            </GlassSelect>
            <p className="text-sm leading-relaxed text-[var(--ink-secondary)]">
              后台定期分批删除到期的日常记录。对应的个人安全记录也会过期，无需反复手动清理。
            </p>
          </>
        ) : (
          <>
            <GlassSelect
              label="清理类型"
              value={action}
              onChange={(e) => {
                setAction(e.target.value);
                setPreview(undefined);
              }}
            >
              <option value="">全部日常日志</option>
              {routineActions.map((a) => (
                <option key={a} value={a}>
                  {eventLabels[a]}
                </option>
              ))}
            </GlassSelect>
            <GlassSelect
              label="时间范围"
              value={days}
              onChange={(e) => {
                setDays(e.target.value);
                setPreview(undefined);
              }}
            >
              {[7, 14, 30, 60, 90].map((d) => (
                <option key={d} value={d}>
                  {d} 天前
                </option>
              ))}
              <option value="0">不限时间</option>
            </GlassSelect>
            {preview?.count === 0 && (
              <p role="status" className="text-sm text-[var(--accent)]">
                此范围内没有需要清理的日常日志。
              </p>
            )}
            <p className="text-sm leading-relaxed text-[var(--ink-secondary)]">
              手动清理会从后台移除相应日志。个人安全记录保留到期，每批最多处理 10,000 条。
            </p>
          </>
        )}
        <InfoCallout title="重要日志保留 180 天">
          账号和权限变更、站点设置、邀请码领取等记录受到保护。
        </InfoCallout>
        {error && (
          <p role="alert" className="text-sm text-[var(--danger)]">
            {error}
          </p>
        )}
      </div>
      {confirm && (
        <GlassModal
          open
          size="sm"
          title={automatic ? "缩短保留时间" : "确认清理范围"}
          onClose={() => !busy && setConfirm(false)}
          footer={
            <>
              <GlassButton onClick={() => setConfirm(false)} disabled={busy}>
                返回修改
              </GlassButton>
              <GlassButton loading={busy} variant="danger" onClick={() => request(true)}>
                {automatic ? "确认缩短" : "确认清理"}
              </GlassButton>
            </>
          }
        >
          <div className="space-y-3 text-sm leading-relaxed">
            {automatic ? (
              <p>
                日常日志将从保留 {policy.routine_days} 天改为 {retention}{" "}
                天。超过新期限的日常日志和对应的个人安全记录会在下次清理时删除。
              </p>
            ) : (
              <>
                <p className="text-lg font-semibold">
                  将移除 {preview?.count.toLocaleString("zh-CN")} 条日常日志
                </p>
                <p>
                  {action ? eventLabels[action] : "全部日常类型"} ·{" "}
                  {days === "0" ? "不限时间" : days + " 天前"}。预览后产生的新记录不会被清理。
                </p>
              </>
            )}
            <p className="text-[var(--danger)]">清理后无法在后台恢复。</p>
          </div>
        </GlassModal>
      )}
    </GlassModal>
  );
}
