import { eventLabels } from "@/lib/audit";
import { useState } from "react";
import { KeyRound, ShieldCheck, Smartphone, Trash2, Monitor, ChevronRight } from "lucide-react";
import { useApp } from "@/contexts/AppContext";
import { usePlayerControls } from "@/contexts/PlayerContext";
import { useToast } from "@/contexts/ToastContext";
import { useArrayPages } from "@/hooks/useArrayPages";
import { useAccountData } from "@/hooks/useAccountData";
import { describeError } from "@/lib/api";
import { forgetDevice } from "@/lib/device";
import { formatFullDateTime, formatShortDateTime } from "@/lib/format";
import type { AuditEvent, Device, Page } from "@/lib/types";
import {
  GlassBadge,
  GlassButton,
  GlassCard,
  GlassInput,
  GlassModal,
  GlassTabs,
  RefreshButton,
} from "@/components/glass";
import { TelegramProfileCard } from "./TelegramProfileCard";
import { LoadError } from "@/components/ReaderState";

export function SecurityPanel() {
  const { site, profile } = useApp();
  const [password, setPassword] = useState(false);
  const [revision, setRevision] = useState(0);
  return (
    <>
      <Devices changed={() => setRevision((n) => n + 1)} />
      <GlassCard padding="none">
        <button
          type="button"
          className="flex min-h-14 w-full items-center gap-3 px-5 py-3 text-left font-semibold"
          onClick={() => setPassword(true)}
        >
          <KeyRound size={18} className="text-[var(--accent)]" />
          修改密码
          <ChevronRight size={17} className="ml-auto text-[var(--ink-muted)]" />
        </button>
      </GlassCard>
      {site?.telegram_bot && profile && !profile.administrator && <TelegramProfileCard />}
      <Events key={revision} />
      {password && <ChangePassword close={() => setPassword(false)} />}
    </>
  );
}

type DeviceAction =
  { mode: "revoke" | "delete"; device: Device } | { mode: "others" | "clear"; device?: undefined };
const deviceActions = {
  revoke: "撤销设备",
  delete: "删除设备",
  others: "撤销其他设备",
  clear: "清空已撤销设备",
};

function Devices({ changed }: { changed: () => void }) {
  const { identity, profile, accountRequest, finishRevokedSession } = useApp();
  const { notify } = useToast();
  const { flushBeforeLogout } = usePlayerControls();
  const [cursor, setCursor] = useState("");
  const [prior, setPrior] = useState<Device[]>([]);
  const [state, setState] = useState<"active" | "revoked">("active");
  const [confirm, setConfirm] = useState<DeviceAction>();
  const [busy, setBusy] = useState(false);
  const { data, error, loading, reload } = useAccountData<Page<Device>>(
    "/devices?limit=30&state=" + state + (cursor ? "&cursor=" + encodeURIComponent(cursor) : ""),
  );
  const currentId = identity?.device.device_id;
  const devices = [...prior, ...(data?.items || [])].sort(
    (a, b) =>
      Number(b.device_id === currentId) - Number(a.device_id === currentId) ||
      b.created_at.localeCompare(a.created_at),
  );
  const refresh = () => {
    setPrior([]);
    setCursor("");
    reload();
  };
  const current = !!confirm?.device && confirm.device.device_id === currentId;
  const apply = async () => {
    if (!confirm || busy) return;
    const { mode, device } = confirm;
    setBusy(true);
    try {
      if (current) await flushBeforeLogout();
      if (mode === "others") await accountRequest("/me/logout-others", "POST");
      else if (mode === "clear") await accountRequest("/devices?state=revoked", "DELETE");
      else if (device) {
        const path = "/devices/" + device.device_id;
        if (mode === "revoke") await accountRequest(path + "/revoke", "POST");
        else await accountRequest(path, "DELETE");
      }
      setConfirm(undefined);
      if (current) {
        if (currentId) forgetDevice(currentId);
        finishRevokedSession();
        notify("设备已失效，请重新登录", "info");
      } else {
        notify(
          { others: "其他设备已撤销", revoke: "已撤销设备", delete: "已删除设备", clear: "已清空撤销记录" }[
            mode
          ],
          "success",
        );
        refresh();
        changed();
      }
    } catch (e) {
      notify(describeError(e), "error");
    } finally {
      setBusy(false);
    }
  };
  return (
    <GlassCard className="space-y-3">
      <div className="flex flex-wrap items-center justify-between gap-1">
        <h2 className="flex items-center gap-2">
          <Smartphone size={18} className="text-[var(--accent)]" />
          我的设备
        </h2>
        <RefreshButton
          failed={!!error}
          variant="ghost"
          size="icon"
          aria-label="刷新设备"
          loading={loading}
          onClick={refresh}
        />
      </div>
      {profile?.limits && (
        <p className="text-sm leading-6 text-[var(--ink-secondary)]">
          最多绑定 {profile.limits.device_limit} 台设备，同时播放 {profile.limits.playback_limit}{" "}
          个会话，同时下载 {profile.limits.download_limit} 项。
        </p>
      )}
      <GlassTabs<"active" | "revoked">
        ariaLabel="设备状态"
        className="w-full"
        items={[
          { value: "active", label: "有效设备" },
          { value: "revoked", label: "已撤销" },
        ]}
        value={state}
        onChange={(value) => {
          if (value === state) return;
          setState(value);
          setCursor("");
          setPrior([]);
        }}
      />
      {error && <LoadError message={error} retry={refresh} />}
      {loading && !devices.length && (
        <div role="status" className="security-row text-[var(--ink-muted)]">
          <span className="flex min-h-[var(--tap-dense)] items-center">正在读取设备…</span>
        </div>
      )}
      {!loading && !error && !devices.length && (
        <p className="py-2 text-sm text-[var(--ink-muted)]">
          {state === "active" ? "暂无有效设备" : "暂无已撤销设备"}
        </p>
      )}
      <ul className="divide-y divide-[var(--glass-border-subtle)]">
        {devices.map((device) => {
          const Icon = /iPhone|android|手机|mobile|iPad/i.test(device.name) ? Smartphone : Monitor;
          return (
            <li key={device.device_id} className="security-row">
              <Icon className="shrink-0 text-[var(--ink-muted)]" size={18} />
              <div className="min-w-0 flex-1">
                <div className="flex flex-wrap items-center gap-2 font-semibold">
                  {device.name}
                  {device.device_id === currentId && <GlassBadge tone="accent">当前设备</GlassBadge>}
                </div>
                <time className="mt-1 block text-xs text-[var(--ink-muted)]">
                  {device.revoked_at ? "撤销于 " : "添加于 "}
                  {formatShortDateTime(device.revoked_at || device.created_at)}
                </time>
              </div>
              <div className="flex shrink-0 gap-0.5">
                {!device.revoked_at && (
                  <GlassButton
                    variant="ghost"
                    size="sm"
                    aria-label={"撤销设备 " + device.name}
                    disabled={busy}
                    onClick={() => setConfirm({ mode: "revoke", device })}
                  >
                    撤销
                  </GlassButton>
                )}
                <GlassButton
                  variant="ghost"
                  size="icon"
                  title="删除"
                  aria-label={"删除设备 " + device.name}
                  disabled={busy}
                  onClick={() => setConfirm({ mode: "delete", device })}
                >
                  <Trash2 size={16} />
                </GlassButton>
              </div>
            </li>
          );
        })}
      </ul>
      <div className="flex flex-wrap items-center justify-between gap-2">
        {data?.next_cursor && (
          <GlassButton
            variant="subtle"
            disabled={loading}
            onClick={() => {
              setPrior(devices);
              setCursor(data.next_cursor!);
            }}
          >
            更多设备
          </GlassButton>
        )}
        {state === "active" && devices.some((d) => d.device_id !== currentId) && (
          <GlassButton variant="subtle" size="sm" onClick={() => setConfirm({ mode: "others" })}>
            撤销其他设备
          </GlassButton>
        )}
        {state === "revoked" && !!devices.length && (
          <GlassButton
            size="sm"
            className="text-[var(--danger)]"
            onClick={() => setConfirm({ mode: "clear" })}
          >
            清空已撤销设备
          </GlassButton>
        )}
      </div>
      {confirm && (
        <GlassModal
          open
          onClose={() => !busy && setConfirm(undefined)}
          size="sm"
          title={deviceActions[confirm.mode]}
          footer={
            <>
              <GlassButton disabled={busy} onClick={() => setConfirm(undefined)}>
                取消
              </GlassButton>
              <GlassButton variant="danger" loading={busy} onClick={apply}>
                {confirm.mode === "others" || confirm.mode === "revoke"
                  ? "确认撤销"
                  : confirm.mode === "clear"
                    ? "确认清空"
                    : "确认删除"}
              </GlassButton>
            </>
          }
        >
          <p className="text-sm leading-relaxed">
            {confirm.mode === "clear"
              ? "删除本账号下所有已撤销设备的显示记录。有效设备和收听进度会保留。"
              : confirm.mode === "others"
                ? "除当前设备外，所有设备的登录都会失效。"
                : confirm.device?.revoked_at
                  ? "将从列表中移除「" + confirm.device.name + "」，收听进度会保留。"
                  : (current
                      ? "这是当前设备，操作后会立即退出登录。"
                      : "「" + confirm.device?.name + "」的登录将失效，播放和下载授权也会停止。") +
                    (confirm.mode === "delete" ? "同时会从设备列表删除该记录。" : "记录会保存在“已撤销”中。")}
          </p>
        </GlassModal>
      )}
    </GlassCard>
  );
}

function ChangePassword({ close }: { close: () => void }) {
  const { profile, accountRequest, finishRevokedSession } = useApp();
  const { book, flushBeforeLogout } = usePlayerControls();
  const { notify } = useToast();
  const [current, setCurrent] = useState("");
  const [next, setNext] = useState("");
  const [confirm, setConfirm] = useState("");
  const [saving, setSaving] = useState(false);
  const [error, setError] = useState("");
  const submit = async () => {
    if (saving) return;
    if (/\p{Script=Han}/u.test(next)) {
      setError("新密码不能包含中文");
      return;
    }
    if ([...next].length < 12) {
      setError("新密码至少需要 12 个字符");
      return;
    }
    if (next !== confirm) {
      setError("两次输入的新密码不一致");
      return;
    }
    setSaving(true);
    setError("");
    try {
      // Changing the password invalidates this session as part of the same transaction.
      if (book) await flushBeforeLogout();
      await accountRequest("/me/password", "POST", { current_password: current, new_password: next });
      setCurrent("");
      setNext("");
      setConfirm("");
      notify("密码已更新，请重新登录", "success");
      finishRevokedSession();
    } catch (e) {
      setError(describeError(e));
    } finally {
      setSaving(false);
    }
  };
  return (
    <GlassModal
      open
      title="修改密码"
      onClose={() => !saving && close()}
      footer={
        <>
          <GlassButton disabled={saving} onClick={close}>
            取消
          </GlassButton>
          <GlassButton form="change-password" type="submit" variant="tinted" loading={saving}>
            更新密码
          </GlassButton>
        </>
      }
    >
      <form
        id="change-password"
        className="grid gap-4"
        onSubmit={(e) => {
          e.preventDefault();
          void submit();
        }}
      >
        <input type="hidden" autoComplete="username" value={profile?.username || ""} readOnly />
        <GlassInput
          label="当前密码"
          type="password"
          autoComplete="current-password"
          required
          maxLength={1024}
          value={current}
          onChange={(e) => setCurrent(e.target.value)}
        />
        <div className="grid gap-3 sm:grid-cols-2">
          <GlassInput
            label="新密码"
            type="password"
            autoComplete="new-password"
            placeholder="至少 12 个字符"
            required
            minLength={12}
            maxLength={1024}
            value={next}
            onChange={(e) => setNext(e.target.value)}
          />
          <GlassInput
            label="确认新密码"
            type="password"
            autoComplete="new-password"
            required
            minLength={12}
            maxLength={1024}
            value={confirm}
            onChange={(e) => setConfirm(e.target.value)}
          />
        </div>
        {error && (
          <p className="text-sm text-[var(--danger)]" role="alert">
            {error}
          </p>
        )}
        <p className="text-[.8125rem] text-[var(--ink-muted)]">更新后所有设备都需要重新登录。</p>
      </form>
    </GlassModal>
  );
}

function Events() {
  const { accountRequest } = useApp();
  const { notify } = useToast();
  const events = useArrayPages<AuditEvent>("/me/security-events", "event_id", "before");
  const [expanded, setExpanded] = useState(false);
  const [confirm, setConfirm] = useState<{ all: boolean; row: AuditEvent }>();
  const [busy, setBusy] = useState(false);
  const visible = expanded ? events.rows : events.rows.slice(0, 5);
  async function remove() {
    if (!confirm || busy) return;
    setBusy(true);
    try {
      const path = "/me/security-events" + (confirm.all ? "?through=" : "/") + confirm.row.event_id;
      await accountRequest(path, "DELETE");
      notify(confirm.all ? "安全记录已清空" : "已删除记录", "success");
      setConfirm(undefined);
      if (confirm.all) setExpanded(false);
      await events.reload();
    } catch (e) {
      notify(describeError(e), "error");
    } finally {
      setBusy(false);
    }
  }
  return (
    <GlassCard className="space-y-3">
      <div className="flex flex-wrap items-center justify-between gap-1">
        <h2 className="flex items-center gap-2">
          <ShieldCheck size={18} className="text-[var(--accent)]" />
          安全记录
        </h2>
        <div className="flex">
          {!!visible.length && (
            <GlassButton
              variant="ghost"
              size="sm"
              aria-label="清空安全记录"
              disabled={busy || events.loading}
              onClick={() => setConfirm({ all: true, row: visible[0] })}
            >
              清空
            </GlassButton>
          )}
          <RefreshButton
            failed={!!events.error}
            variant="ghost"
            size="icon"
            aria-label="刷新安全记录"
            loading={events.loading}
            onClick={events.reload}
          />
        </div>
      </div>
      {events.error && <LoadError message={events.error} retry={events.reload} />}
      <ul className="divide-y divide-[var(--glass-border-subtle)]">
        {visible.map((row) => (
          <li className="security-row" key={row.event_id}>
            <div className="min-w-0 flex-1">
              <p className="font-medium">
                {eventLabels[row.action] || row.action}
                {row.details?.transport === "web" && " · 网页"}
              </p>
              <time className="mt-1 block text-xs tabular-nums text-[var(--ink-muted)]">
                {formatFullDateTime(row.occurred_at)}
              </time>
            </div>
            <GlassButton
              variant="ghost"
              size="icon"
              disabled={busy}
              aria-label={
                "删除记录 " +
                (eventLabels[row.action] || row.action) +
                " " +
                formatFullDateTime(row.occurred_at)
              }
              title="删除"
              onClick={() => setConfirm({ all: false, row })}
            >
              <Trash2 size={16} />
            </GlassButton>
          </li>
        ))}
      </ul>
      {!visible.length && !events.loading && !events.error && (
        <p className="text-sm text-[var(--ink-muted)]">暂无安全记录</p>
      )}
      {events.rows.length > 5 && (
        <GlassButton variant="subtle" size="sm" onClick={() => setExpanded(!expanded)}>
          {expanded ? "收起" : "展开记录"}
        </GlassButton>
      )}
      {expanded && events.more && (
        <GlassButton variant="ghost" size="sm" onClick={events.next} loading={events.loading}>
          更早记录
        </GlassButton>
      )}
      {confirm && (
        <GlassModal
          open
          onClose={() => !busy && setConfirm(undefined)}
          size="sm"
          title={confirm.all ? "清空安全记录" : "删除安全记录"}
          footer={
            <>
              <GlassButton disabled={busy} onClick={() => setConfirm(undefined)}>
                取消
              </GlassButton>
              <GlassButton variant="danger" loading={busy} onClick={remove}>
                {confirm.all ? "确认清空" : "确认删除"}
              </GlassButton>
            </>
          }
        >
          <p className="text-sm leading-relaxed">
            {confirm.all
              ? "将清空本次刷新前的全部个人安全记录，包括未展开的记录。"
              : "将删除 " +
                formatFullDateTime(confirm.row.occurred_at) +
                " 的「" +
                (eventLabels[confirm.row.action] || confirm.row.action) +
                "」记录。"}
            站点审计日志不受影响。
          </p>
        </GlassModal>
      )}
    </GlassCard>
  );
}
