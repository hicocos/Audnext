import { randomUUID } from "@/lib/browser";
import { useEffect, useRef, useState, type FormEvent } from "react";
import { useApp } from "@/contexts/AppContext";
import { GlassButton, GlassInput, GlassModal, GlassSelect, InfoCallout } from "@/components/glass";
import { useAccountData } from "@/hooks/useAccountData";
import { readerGroup } from "@/lib/grants";
import { ApiError, describeError } from "@/lib/api";
import { accessName, finishBatch, serviceDays } from "@/lib/invitations";
import type { AccessGroup, InviteBatch, InviteProgress } from "@/lib/types";

interface Props {
  groupId?: string;
  resume?: InviteBatch;
  onClose: () => void;
  onGenerated: (batch: InviteBatch) => void;
  reload: () => void;
}

export function GenerateInvites({ groupId, resume, onClose, onGenerated, reload }: Props) {
  const { accountRequest } = useApp();
  const groups = useAccountData<AccessGroup[]>("/admin/groups");
  const eligible = groups.data?.filter(readerGroup) ?? [];
  const [quantity, setQuantity] = useState("1");
  const [days, setDays] = useState("");
  const [note, setNote] = useState("");
  const [access, setAccess] = useState(groupId);
  const [progress, setProgress] = useState(resume);
  const [error, setError] = useState("");
  const [working, setWorking] = useState(false);
  const task = useRef<AbortController | null>(null);
  const receipt = useRef<{ payload: string; key: string } | null>(null);
  useEffect(() => () => task.current?.abort(), []);

  const { loading, error: failed } = groups;
  const choice = access ?? eligible.find((group) => group.is_default)?.group_id ?? "";
  const group = eligible.find((group) => group.group_id === choice);

  function close() {
    task.current?.abort();
    if (working || progress || receipt.current) reload();
    onClose();
  }

  async function submit(event: FormEvent) {
    event.preventDefault();
    if (task.current) return;
    if (!progress) {
      if (loading || failed || !group) return setError("请选择授权角色组");
      if (!/^\d+$/.test(quantity) || !Number.isSafeInteger(Number(quantity)) || Number(quantity) < 1)
        return setError("生成数量请填写正整数");
      if (days && (!/^\d+$/.test(days) || +days < 1 || +days > 3650))
        return setError("账号服务天数为 1 至 3650 天，留空表示长期");
    }
    const controller = new AbortController();
    task.current = controller;
    setWorking(true);
    setError("");
    try {
      let batch = progress;
      if (!batch) {
        if (!group) return;
        const input = {
          quantity: Number(quantity),
          membership_days: days ? Number(days) : null,
          note: note.trim(),
          group_id: group.group_id,
          group_revision: group.revision,
        };
        const payload = JSON.stringify(input);
        if (receipt.current?.payload !== payload) receipt.current = { payload, key: randomUUID() };
        const start = await accountRequest<InviteProgress>(
          "/admin/invites",
          "POST",
          input,
          receipt.current.key,
          controller.signal,
        );
        controller.signal.throwIfAborted();
        batch = {
          ...input,
          ...start,
          library_id: null,
          library_name: null,
          group_name: group.name,
          created_at: new Date().toISOString(),
          active: start.generated,
          used: 0,
          joined: 0,
          revoked: 0,
          pending: start.generated < start.quantity,
          mine: true,
        };
        setProgress(batch);
      }
      const details = batch;
      const update = (next: InviteProgress) => ({
        ...details,
        ...next,
        active: details.active + next.generated - details.generated,
        pending: next.generated < next.quantity,
      });
      const result = await finishBatch(accountRequest, details, controller.signal, (next) =>
        setProgress(update(next)),
      );
      controller.signal.throwIfAborted();
      onGenerated(update(result));
    } catch (reason) {
      if (controller.signal.aborted) return;
      if (reason instanceof ApiError && reason.code === "REVISION_MISMATCH") {
        groups.reload();
        setError("角色组已更新，请核对权限后再生成");
      } else {
        setError(describeError(reason));
      }
      reload();
    } finally {
      if (!controller.signal.aborted) setWorking(false);
      task.current = null;
    }
  }

  return (
    <GlassModal
      open
      title={progress ? "生成进度" : "生成邀请码"}
      onClose={close}
      size="sm"
      footer={
        <>
          <GlassButton variant="ghost" onClick={close}>
            {progress ? (working ? "暂停" : "稍后继续") : "取消"}
          </GlassButton>
          <GlassButton
            variant="tinted"
            type="submit"
            form="generate-invites"
            loading={working}
            pendingLabel="生成中"
            disabled={!progress && (loading || !!failed || !group)}
          >
            {progress ? "继续生成" : "生成"}
          </GlassButton>
        </>
      }
    >
      <form className="space-y-4" id="generate-invites" onSubmit={submit}>
        {progress ? (
          <div className="space-y-3">
            <p className="text-sm">
              {accessName(progress)} · {serviceDays(progress.membership_days)}
            </p>
            <p role="status" className="font-semibold tabular-nums">
              已生成 {progress.generated} / {progress.quantity} 个
            </p>
            <progress
              className="w-full accent-[var(--accent)]"
              value={progress.generated}
              max={progress.quantity}
              aria-label="邀请码生成进度"
            />
          </div>
        ) : (
          <fieldset className="min-w-0 space-y-4" disabled={working}>
            <div className="invite-fields">
              <GlassInput
                label="生成数量"
                type="text"
                inputMode="numeric"
                pattern="[0-9]+"
                required
                autoComplete="off"
                value={quantity}
                onFocus={(event) => event.target.select()}
                onChange={(event) => setQuantity(event.target.value)}
              />
              <GlassInput
                label="账号服务天数"
                type="text"
                inputMode="numeric"
                autoComplete="off"
                pattern="[0-9]+"
                placeholder="长期"
                value={days}
                onChange={(event) => setDays(event.target.value)}
              />
            </div>
            <GlassSelect
              label="授权角色组"
              value={choice}
              required
              disabled={loading || !!failed}
              onChange={(event) => {
                setAccess(event.target.value);
                setError("");
              }}
            >
              {!group && (
                <option value={choice} disabled>
                  {loading ? "正在读取…" : "请选择可用的角色组"}
                </option>
              )}
              {eligible.map((role) => (
                <option key={role.group_id} value={role.group_id}>
                  {role.name}
                </option>
              ))}
            </GlassSelect>
            <GlassInput
              label="备注（选填）"
              value={note}
              maxLength={64}
              autoComplete="off"
              placeholder="仅管理员可见"
              onChange={(event) => setNote(event.target.value)}
            />
            {failed && (
              <InfoCallout tone="warning">
                {failed}{" "}
                <button type="button" className="underline" onClick={groups.reload}>
                  重新读取
                </button>
              </InfoCallout>
            )}
          </fieldset>
        )}
        {error && (
          <p role="alert" className="text-sm text-[var(--danger)]">
            {error}
          </p>
        )}
      </form>
    </GlassModal>
  );
}
