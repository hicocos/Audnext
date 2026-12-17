import { useState } from "react";
import { ChevronRight, Timer } from "lucide-react";
import { GlassButton, GlassInput, GlassModal, GlassSwitch, InfoCallout } from "@/components/glass";
import { useAccountData } from "@/hooks/useAccountData";
import { useApp } from "@/contexts/AppContext";
import { useToast } from "@/contexts/ToastContext";
import { ApiError, describeError } from "@/lib/api";
import { formatShortDateTime } from "@/lib/format";
import type { ScanAutomation, ScanRoot } from "@/lib/types";

const endpoint = "/admin/operations/scan-automation";

export function PendingScan({ root, automatic }: { root: ScanRoot; automatic?: boolean }) {
  const change = root.pending;
  if (!change) return null;
  const seconds = Math.ceil((Date.parse(change.next_check_at) - Date.now()) / 1000);
  const wait = automatic === false
    ? "自动扫描未运行，变动已保留"
    : seconds > 0
      ? `等待文件稳定，最早 ${seconds} 秒后检查`
      : "变动已合并，等待调度";
  return (
    <div className="mt-2 grid gap-0.5 text-xs leading-relaxed text-[var(--ink-secondary)]">
      <strong className="flex items-start gap-1.5 text-[var(--accent)]">
        <Timer size={15} className="mt-0.5 shrink-0" aria-hidden />{wait}
      </strong>
      <span>
        {change.pending_paths.toLocaleString("zh-CN")} 处变动 · 最近变动 {formatShortDateTime(change.last_change_at)}
      </span>
    </div>
  );
}

export function ScanAutomationButton({ onSaved, active }: { onSaved?: () => void; active?: boolean }) {
  const [open, setOpen] = useState(false);
  return (
    <>
      <button className="scan-automation" type="button" onClick={() => setOpen(true)} aria-haspopup="dialog">
        <Timer size={16} aria-hidden />
        <span>自动扫描设置</span>
        <span className="ml-auto text-xs text-[var(--ink-muted)]">
          {active === undefined ? "全站" : active ? "已开启" : "未运行"}
        </span>
        <ChevronRight size={15} aria-hidden />
      </button>
      {open && <AutomationDialog close={() => setOpen(false)} onSaved={onSaved} />}
    </>
  );
}

function AutomationDialog({ close, onSaved }: { close: () => void; onSaved?: () => void }) {
  const { data, error, reload, loading } = useAccountData<ScanAutomation>(endpoint);
  const { accountRequest } = useApp();
  const { notify } = useToast();
  const [draft, edit] = useState<ScanAutomation>();
  const [busy, setBusy] = useState(false);
  const [conflict, setConflict] = useState(false);
  const [delay, setDelay] = useState<string>();
  const [period, setPeriod] = useState<string>();
  const value = draft ?? data;
  const quiet = delay ?? String(value?.debounce_seconds ?? "");
  const interval = period ?? String(value?.reconcile_seconds ?? "");
  const valid = (s: string, min: number, max: number) => /^\d+$/.test(s) && +s >= min && +s <= max;
  const validDelay = valid(quiet, 1, 3600);
  const validPeriod = !interval || valid(interval, 5, 86400);
  const canSave = !!value && validDelay && validPeriod && !conflict && !error && !loading;

  async function save() {
    if (!canSave || busy) return;
    setBusy(true);
    try {
      await accountRequest<ScanAutomation>(endpoint, "PUT", {
        revision: value.revision,
        enabled: value.enabled,
        local_scans: value.local_scans,
        debounce_seconds: Number(quiet),
        reconcile_seconds: interval ? Number(interval) : null,
      });
      notify("已保存全站自动扫描设置", "success");
      onSaved?.();
      close();
    } catch (e) {
      if (e instanceof ApiError && e.status === 409) setConflict(true);
      else notify(describeError(e), "error");
    } finally {
      setBusy(false);
    }
  }

  return (
    <GlassModal
      open size="sm" title="自动扫描设置" subtitle="适用于所有书库"
      onClose={() => !busy && close()}
      footer={
        <>
          <GlassButton disabled={busy} onClick={close}>取消</GlassButton>
          <GlassButton variant="tinted" loading={busy} disabled={!canSave} onClick={save}>保存自动扫描设置</GlassButton>
        </>
      }
    >
      <div className="grid gap-4">
        {(conflict || error) && (
          <InfoCallout tone="warning">
            {error || "设置已被其他管理员更新，请重新加载后再编辑。"}{" "}
            <button className="underline" type="button" onClick={() => {
              edit(undefined); setDelay(undefined); setPeriod(undefined); setConflict(false); reload();
            }}>重新加载</button>
          </InfoCallout>
        )}
        {!value && !error && <p role="status">正在读取扫描设置…</p>}
        {value && (
          <>
            <GlassSwitch
              label="开启自动扫描" checked={value.enabled} disabled={busy}
              onChange={(enabled) => edit({ ...value, enabled })}
              description="关闭后保留已记录的变动，仍可手动扫描。已提交的任务会继续执行。"
            />
            {value.worker_interval_seconds === 0 ? (
              <InfoCallout tone="warning">服务器已禁用自动扫描。请检查 worker 的 AB_SCAN_RECONCILE_SECONDS。</InfoCallout>
            ) : value.worker_interval_seconds == null || value.paused ? (
              <InfoCallout tone="warning">{value.paused ? "任务队列已暂停。" : "任务服务未连接。"}</InfoCallout>
            ) : null}
            <GlassSwitch
              label="优先扫描变动的书目" checked={value.local_scans} disabled={busy}
              onChange={(local_scans) => edit({ ...value, local_scans })}
              description="每本书单独等待。其他书仍在上传时，已传完的书可先入库。目录移动或归属不清时会核对整个绑定目录。"
            />
            <GlassInput
              label="文件稳定等待时间（秒）" inputMode="numeric" value={quiet}
              aria-invalid={!validDelay} disabled={busy} maxLength={4}
              onChange={(e) => setDelay(e.target.value)}
              hint={validDelay ? "每次写入后重新计时。批量上传建议保留 60 秒。" : "请输入 1 到 3600 之间的整数。"}
            />
            <GlassInput
              label="完整核对间隔（秒）" inputMode="numeric" value={interval}
              placeholder={String(value.worker_interval_seconds || 900)}
              aria-invalid={!validPeriod} disabled={busy} maxLength={5}
              onChange={(e) => setPeriod(e.target.value)}
              hint={validPeriod ? "定期检查漏掉的文件变动。留空沿用服务器配置，默认 900 秒。" : "请输入 5 到 86400 之间的整数，或留空。"}
            />
            <div className="rounded-xl bg-[var(--accent-soft)] px-3 py-2 text-xs leading-relaxed text-[var(--ink-secondary)]">
              <strong>临时清单</strong>
              <span className="ml-2">
                {value.cleanup.pending_runs
                  ? `${value.cleanup.pending_runs} 份待清理，共涉及 ${value.cleanup.pending_entries.toLocaleString("zh-CN")} 项`
                  : "没有待清理的记录"}
              </span>
              {value.cleanup.oldest_ended_at && <p>最早一份结束于 {formatShortDateTime(value.cleanup.oldest_ended_at)}</p>}
            </div>
            <button className="min-h-9 justify-self-start text-sm font-medium text-[var(--accent)]"
              type="button" disabled={busy} onClick={() => {
                edit({ ...value, enabled: true, local_scans: true });
                setDelay("60"); setPeriod("");
              }}
            >恢复默认值</button>
          </>
        )}
      </div>
    </GlassModal>
  );
}
