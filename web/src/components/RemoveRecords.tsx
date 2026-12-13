import { useEffect, useRef, useState, type ReactNode } from "react";
import { Trash2 } from "lucide-react";
import { useApp } from "@/contexts/AppContext";
import { useToast } from "@/contexts/ToastContext";
import { ApiError, describeError } from "@/lib/api";
import { GlassButton, GlassModal } from "@/components/glass";

interface Preview {
  count: number;
  snapshot: string;
  more?: boolean;
}

type Removal = {
  label: string;
  title: string;
  children: ReactNode;
  text?: string;
  disabled?: boolean;
  onRemoved?: () => void;
  success?: string;
} & (
  | { remove: () => Promise<unknown> | void; cleanup?: never }
  | { cleanup: { path: string; scope: object }; remove?: never }
);

// A sibling of the row's navigation button. Snapshot the target at the moment
// of activation so a background refresh cannot change a pending confirmation.
export function RemoveRecords(props: Removal) {
  const [target, setTarget] = useState<Removal>();
  return (
    <>
      <GlassButton
        className="remove-records"
        variant="ghost"
        size={props.text ? "sm" : "icon"}
        aria-label={props.label}
        title={props.label}
        disabled={props.disabled}
        onClick={() => setTarget(props)}
      >
        <Trash2 size={17} aria-hidden="true" />
        {props.text}
      </GlassButton>
      {target && <ConfirmRemoval target={target} close={() => setTarget(undefined)} />}
    </>
  );
}

function ConfirmRemoval({ target, close }: { target: Removal; close: () => void }) {
  const { accountRequest } = useApp();
  const { notify } = useToast();
  const [error, setError] = useState("");
  const [preview, setPreview] = useState<Preview>();
  const [revision, retry] = useState(0);
  const [busy, setBusy] = useState(false);
  const submitting = useRef(false);
  const { cleanup } = target;

  useEffect(() => {
    if (!cleanup) return;
    const controller = new AbortController();
    const { signal } = controller;
    setError("");
    setPreview(undefined);
    void accountRequest<Preview>(cleanup.path, "POST", cleanup.scope, undefined, signal).then(
      (result) => {
        if (signal.aborted) return;
        if (Number.isSafeInteger(result?.count) && result.count >= 0 && result.snapshot) setPreview(result);
        else setError("无法核对清理范围，请重试。");
      },
      (reason) => {
        if (!signal.aborted) setError(describeError(reason));
      },
    );
    return () => controller.abort();
  }, [accountRequest, cleanup, revision]);

  async function submit() {
    if (submitting.current || (cleanup && !preview?.count)) return;
    submitting.current = true;
    setBusy(true);
    setError("");
    try {
      if (cleanup && preview) {
        const result = await accountRequest<{ count: number }>(cleanup.path, "POST", {
          ...cleanup.scope,
          snapshot: preview.snapshot,
        });
        notify("已清理 " + result.count.toLocaleString("zh-CN") + " 条记录", "success");
      } else if (target.remove) {
        await target.remove();
        notify(target.success || "记录已删除", "success");
      }
    } catch (reason) {
      submitting.current = false;
      setBusy(false);
      if (cleanup) setPreview(undefined);
      setError(
        reason instanceof ApiError && reason.status === 409 && cleanup
          ? "记录已变化，未执行清理。请重新核对数量。"
          : describeError(reason),
      );
      return;
    }
    close();
    target.onRemoved?.();
  }

  return (
    <GlassModal
      open
      size="sm"
      title={target.title}
      onClose={() => {
        if (!submitting.current) close();
      }}
      footer={
        <>
          <GlassButton disabled={busy} onClick={close}>
            取消
          </GlassButton>
          {cleanup && error ? (
            <GlassButton variant="tinted" onClick={() => retry((v) => v + 1)}>
              重新核对
            </GlassButton>
          ) : (
            <GlassButton
              variant="danger"
              loading={busy}
              pendingLabel="处理中"
              disabled={!!cleanup && !preview?.count}
              onClick={submit}
            >
              {cleanup ? "确认清理" : "确认删除"}
            </GlassButton>
          )}
        </>
      }
    >
      <div className="space-y-3 break-words text-sm leading-6 text-[var(--ink-secondary)]">
        {cleanup && !error && (
          <p role="status" className="font-semibold text-[var(--ink-primary)]">
            {!preview
              ? "正在核对清理范围…"
              : preview.count
                ? "将清理 " +
                  preview.count.toLocaleString("zh-CN") +
                  " 条记录" +
                  (preview.more ? "，其余可分批清理。" : "。")
                : "当前范围内没有可清理的记录。"}
          </p>
        )}
        <div>{target.children}</div>
        {error && (
          <p role="alert" className="text-[var(--danger)]">
            {error}
          </p>
        )}
      </div>
    </GlassModal>
  );
}
