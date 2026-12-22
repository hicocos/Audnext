import { useEffect, useRef, useState, type FormEvent } from "react";
import { ArrowRight, CheckCircle2, Clock3, Settings2 } from "lucide-react";
import { randomUUID } from "@/lib/browser";
import { useApp } from "@/contexts/AppContext";
import {
  GlassButton,
  GlassInput,
  GlassModal,
  GlassSelect,
  InfoCallout,
  CopyButton,
} from "@/components/glass";
import { useAccountData } from "@/hooks/useAccountData";
import { canInviteToGroup } from "@/lib/grants";
import { ApiError, describeError } from "@/lib/api";
import {
  endpoint,
  finishBatch,
  kindLabels,
  grantLabel,
  displayCode,
  type CodeKind,
  type CodeBatch,
  type Revealed,
} from "@/lib/invitations";
import type { AccessGroup, InviteProgress } from "@/lib/types";
import { CopyCodes } from "./CopyInvites";
import { GroupEditor } from "../GroupEditor";
import { useAdminLibraries } from "@/hooks/useOperationLibraries";

interface Props {
  kind: CodeKind;
  groupId?: string;
  resume?: CodeBatch;
  onClose: () => void;
  viewBatch: (id: string) => void;
  reload: () => void;
}

function Generated({
  kind,
  progress,
  onClose,
  viewBatch,
}: Pick<Props, "kind" | "onClose" | "viewBatch"> & { progress: InviteProgress }) {
  const { accountRequest } = useApp();
  const [codes, setCodes] = useState<Revealed[]>();
  const [error, setError] = useState("");
  const name = kindLabels[kind];
  useEffect(() => {
    const controller = new AbortController();
    void accountRequest<{ items: Revealed[] }>(
      endpoint + "/reveal",
      "POST",
      { kind, batch_id: progress.batch_id },
      undefined,
      controller.signal,
    )
      .then((v) => {
        if (!controller.signal.aborted) setCodes(v.items.slice(0, 8));
      })
      .catch((e) => {
        if (!controller.signal.aborted) setError(describeError(e));
      });
    return () => controller.abort();
  }, [accountRequest, kind, progress.batch_id]);
  return (
    <GlassModal
      open
      onClose={onClose}
      title={name + "已生成"}
      footer={
        <>
          <GlassButton variant="ghost" onClick={() => viewBatch(progress.batch_id)}>
            查看本批 <ArrowRight size={16} />
          </GlassButton>
          <GlassButton variant="tinted" onClick={onClose}>
            完成
          </GlassButton>
        </>
      }
    >
      <div className="space-y-4">
        <p className="code-success">
          <CheckCircle2 size={19} />
          本批共生成 {progress.generated} 个{name}
        </p>
        {error && <InfoCallout tone="warning">{error}</InfoCallout>}
        <div className="code-outputs">
          {codes?.map((item) => (
            <div key={item.code_id}>
              <code>{displayCode(item.code, kind)}</code>
              <CopyButton size="sm" value={item.code}>
                复制
              </CopyButton>
            </div>
          ))}
          {!codes && !error && <p role="status">正在读取…</p>}
          {codes?.length === 0 && <p role="status">本批暂无可用码，请查看本批记录。</p>}
        </div>
        {progress.generated > 8 && (
          <p className="code-muted">仅显示前 8 个可用码。整批复制和导出包含所有可用码。</p>
        )}
        <div className="code-actions">
          <CopyCodes selection={{ kind, batch_id: progress.batch_id }} exportable />
        </div>
        <p className="code-muted">请仅交给接收人。关闭后可在管理列表中再次复制可用码。</p>
      </div>
    </GlassModal>
  );
}

function EditInviteGroup({
  initial,
  all,
  close,
  saved,
}: {
  initial?: AccessGroup;
  all: AccessGroup[];
  close: () => void;
  saved: (g: AccessGroup) => void;
}) {
  const scope = useAdminLibraries();
  if (scope.loading || scope.error)
    return (
      <GlassModal open onClose={close} title="读取书库">
        {scope.error ? (
          <InfoCallout tone="warning">
            {scope.error}{" "}
            <button type="button" onClick={scope.reload}>
              重试
            </button>
          </InfoCallout>
        ) : (
          <p role="status">正在读取…</p>
        )}
      </GlassModal>
    );
  return <GroupEditor initial={initial} all={all} libraries={scope.libraries} close={close} saved={saved} />;
}

export function GenerateInvites({ kind, groupId, resume, onClose, viewBatch, reload }: Props) {
  const { accountRequest } = useApp();
  const invitation = kind === "invite";
  const name = kindLabels[kind];
  const groups = useAccountData<AccessGroup[]>(invitation && !resume ? "/admin/groups" : null);
  const [access, setAccess] = useState(groupId);
  const [editor, setEditor] = useState<{ initial?: AccessGroup }>();
  const selected = groups.data?.find((g) => (access ? g.group_id === access : g.is_default));
  const group = selected && canInviteToGroup(selected) ? selected : undefined;
  const downloads = group?.grants.filter((g) => g.download) ?? [];
  const [quantity, setQuantity] = useState("1");
  const [days, setDays] = useState(invitation ? "" : "30");
  const [permanent, setPermanent] = useState(invitation);
  const [note, setNote] = useState("");
  const [uses, setUses] = useState("1");
  const [limit, setLimit] = useState("1");
  const [nameOnly, setName] = useState("");
  const [deadline, setDeadline] = useState("");
  const [more, expand] = useState(false);
  const [error, fail] = useState("");
  const [progress, update] = useState<InviteProgress | undefined>(resume);
  const [done, finish] = useState(false);
  const [busy, setBusy] = useState(false);
  const task = useRef<AbortController | null>(null);
  const receipt = useRef<{ payload: string; key: string } | null>(null);
  useEffect(() => () => task.current?.abort(), []);
  const valid = (val: string, max: number) => /^[1-9]\d*$/.test(val) && Number(val) <= max;
  const named = nameOnly.trim();
  const term = grantLabel({ kind, membership_days: permanent ? null : Number(days) });
  const disabled = invitation && (!group || !!groups.error || groups.loading);
  function close() {
    task.current?.abort();
    if (progress || receipt.current) reload();
    onClose();
  }
  async function submit(e: FormEvent) {
    e.preventDefault();
    if (task.current) return;
    if (!progress) {
      if (disabled) return fail("请选择授权角色组");
      if (!valid(quantity, Number.MAX_SAFE_INTEGER)) return fail("请填写正确的生成数量");
      if (!permanent && !valid(days, 3650)) return fail("会员天数为 1 至 3650 天");
      if (!valid(uses, 10000)) return fail("每码总次数为 1 至 10000 次");
      if (!invitation && !valid(limit, +uses)) return fail("每人上限应为正整数，且不能大于每码总次数");
      if (invitation && named && (quantity !== "1" || uses !== "1"))
        return fail("指定注册用户名时，只能生成一个单次邀请码");
      if (deadline && !(Date.parse(deadline) > Date.now())) return fail("兑换截止时间必须晚于现在");
    }
    const controller = new AbortController();
    task.current = controller;
    setBusy(true);
    fail("");
    try {
      let batch = progress;
      if (!batch) {
        const input = {
          kind,
          quantity: +quantity,
          note: note.trim(),
          membership_days: permanent ? null : +days,
          group_id: group?.group_id,
          group_revision: group?.revision,
          max_uses: +uses,
          per_user_limit: invitation ? 1 : +limit,
          designated_username: named || null,
          redeem_until: deadline ? new Date(deadline).toISOString() : null,
        };
        const payload = JSON.stringify(input);
        if (receipt.current?.payload !== payload) receipt.current = { payload, key: randomUUID() };
        batch = await accountRequest<InviteProgress>(
          endpoint,
          "POST",
          input,
          receipt.current.key,
          controller.signal,
        );
        controller.signal.throwIfAborted();
        update(batch);
      }
      await finishBatch(accountRequest, batch, controller.signal, update);
      controller.signal.throwIfAborted();
      finish(true);
      reload();
    } catch (err) {
      if (controller.signal.aborted) return;
      if (err instanceof ApiError && err.code === "REVISION_MISMATCH") {
        groups.reload();
        fail("角色组已更新，请核对权限后重新生成");
      } else fail(describeError(err));
      reload();
    } finally {
      if (!controller.signal.aborted) setBusy(false);
      task.current = null;
    }
  }
  if (done && progress)
    return <Generated kind={kind} progress={progress} onClose={close} viewBatch={viewBatch} />;
  return (
    <GlassModal
      open
      title={progress ? "生成进度" : "生成" + name}
      subtitle={
        invitation ? "用于注册新读者，并授予选定角色组的权限" : "仅改变现有读者的会员期限，网页和私聊共用"
      }
      onClose={close}
      footer={
        <>
          <GlassButton variant="ghost" onClick={close}>
            {progress ? (busy ? "暂停" : "稍后继续") : "取消"}
          </GlassButton>
          <GlassButton
            variant="tinted"
            type="submit"
            form="issue-codes"
            loading={busy}
            disabled={!progress && disabled}
            pendingLabel="生成中"
          >
            {progress ? "继续生成" : "确认生成"}
          </GlassButton>
        </>
      }
    >
      <form id="issue-codes" className="code-editor" onSubmit={submit}>
        {progress ? (
          <div className="space-y-3">
            <p role="status">
              已生成 {progress.generated} / {progress.quantity} 个{name}
            </p>
            <progress
              className="w-full accent-[var(--accent)]"
              value={progress.generated}
              max={progress.quantity}
              aria-label="生成进度"
            />
          </div>
        ) : (
          <fieldset disabled={busy} className="code-fields">
            {invitation && (
              <>
                <GlassSelect
                  label="授权角色组"
                  value={group?.group_id ?? ""}
                  onChange={(e) => {
                    setAccess(e.target.value);
                    fail("");
                  }}
                  required
                  disabled={groups.loading}
                >
                  {!group && (
                    <option value="" disabled>
                      {groups.loading ? "正在读取…" : "请选择可用的角色组"}
                    </option>
                  )}
                  {groups.data?.map((g) => {
                    const allowed = canInviteToGroup(g);
                    return (
                      <option key={g.group_id} value={g.group_id} disabled={!allowed}>
                        {allowed ? g.name : g.name + "（需手动入组）"}
                      </option>
                    );
                  })}
                </GlassSelect>
                {groups.data && !groups.error && !groups.loading && (
                  <div className="role-invite-actions">
                    {group && (
                      <button type="button" onClick={() => setEditor({ initial: group })}>
                        {group.grants.length ? "编辑角色组" : "分配书库"}
                      </button>
                    )}
                    <button type="button" onClick={() => setEditor({})}>
                      新建角色组
                    </button>
                  </div>
                )}
                {group?.grants.length === 0 && (
                  <InfoCallout tone="warning">
                    该组尚未分配书库。注册后读者仅加入此组，暂时无法浏览或收听书籍。
                  </InfoCallout>
                )}
                {downloads.length > 0 && (
                  <InfoCallout tone="warning">
                    受邀读者将获得
                    {downloads
                      .slice(0, 2)
                      .map((g) => "「" + g.library_name + "」")
                      .join("、")}
                    {downloads.length > 2 ? "等 " + downloads.length + " 座书库" : ""}的下载权限。
                  </InfoCallout>
                )}
                {groups.data?.some((g) => !canInviteToGroup(g)) && (
                  <p className="code-muted">含编辑、发布或管理权限的组，请在角色组页面手动添加成员。</p>
                )}
                {groups.error && (
                  <InfoCallout tone="warning">
                    {groups.error}{" "}
                    <button type="button" onClick={groups.reload}>
                      重试
                    </button>
                  </InfoCallout>
                )}
              </>
            )}
            <div className="code-grid">
              <GlassInput
                label="生成数量"
                type="number"
                min={1}
                value={quantity}
                required
                onChange={(e) => setQuantity(e.target.value)}
                onFocus={(e) => e.target.select()}
              />
              <GlassInput
                label="每码总次数"
                type="number"
                min={1}
                max={10000}
                value={uses}
                required
                onChange={(e) => {
                  setUses(e.target.value);
                  if (+e.target.value < +limit) setLimit("1");
                }}
                onFocus={(e) => e.target.select()}
              />
            </div>
            <div className="space-y-2">
              <span className="code-field-caption">{invitation ? "注册后会员期限" : "续期时长"}</span>
              <div className="code-presets" role="group" aria-label="会员期限">
                {[7, 30, 90, 365].map((n) => (
                  <button
                    key={n}
                    type="button"
                    aria-pressed={!permanent && days === String(n)}
                    onClick={() => {
                      setPermanent(false);
                      setDays(String(n));
                    }}
                  >
                    {n} 天
                  </button>
                ))}
                <button type="button" aria-pressed={permanent} onClick={() => setPermanent(true)}>
                  长期
                </button>
                <button
                  type="button"
                  aria-pressed={!permanent && !["7", "30", "90", "365"].includes(days)}
                  onClick={() => {
                    setPermanent(false);
                    setDays("");
                    requestAnimationFrame(() => document.getElementById("code-days")?.focus());
                  }}
                >
                  自定义
                </button>
              </div>
              {!permanent && (
                <GlassInput
                  id="code-days"
                  label={invitation ? "会员天数" : "延长天数"}
                  type="number"
                  value={days}
                  onChange={(e) => setDays(e.target.value)}
                  min={1}
                  max={3650}
                  required
                />
              )}
              {!invitation && permanent && (
                <InfoCallout tone="warning">
                  兑换后读者将长期有效，不再自动扣分续期。确认前请核对发放范围。
                </InfoCallout>
              )}
            </div>
            {!invitation && +uses > 1 && (
              <GlassInput
                label="每人最多使用次数"
                type="number"
                min={1}
                max={+uses}
                value={limit}
                required
                onChange={(e) => setLimit(e.target.value)}
                hint="默认每人只能兑换一次。"
              />
            )}
            <GlassInput
              label="批次备注（选填）"
              maxLength={64}
              value={note}
              autoComplete="off"
              onChange={(e) => setNote(e.target.value)}
              placeholder="方便日后查找，例如春季活动"
            />
            <button className="code-more" type="button" aria-expanded={more} onClick={() => expand(!more)}>
              <Settings2 size={16} />
              指定用户名与兑换截止时间<span>{more ? "收起" : "展开"}</span>
            </button>
            {more && (
              <>
                <GlassInput
                  label="指定用户名（选填）"
                  value={nameOnly}
                  onChange={(e) => setName(e.target.value)}
                  maxLength={128}
                  autoComplete="off"
                  hint={
                    invitation
                      ? "仅供这一新用户名注册。指定后限生成一个单次码。"
                      : "填写已有的限时读者用户名，仅限该账号使用。留空则不限账号。"
                  }
                />
                <GlassInput
                  label="兑换截止时间（选填）"
                  type="datetime-local"
                  value={deadline}
                  onChange={(e) => setDeadline(e.target.value)}
                  hint="按当前设备时区设置。留空表示不限兑换时间。"
                />
              </>
            )}
            <div className="code-summary">
              <Clock3 size={16} />
              <span>
                {quantity || "—"} 个{name} · 每码 {uses || "—"} 次 · {term}
                {named && " · 仅限 " + named}
                {!invitation && +uses > 1 && " · 每人 " + limit + " 次"}
                <br />
                {group && group.name + (downloads.length > 0 ? "（含下载）" : "") + " · "}
                {deadline ? deadline.replace("T", " ") + " 截止兑换" : "不限兑换时间"}
              </span>
            </div>
          </fieldset>
        )}
        {error && (
          <p role="alert" className="text-sm text-[var(--danger)]">
            {error}
          </p>
        )}
      </form>
      {editor && groups.data && (
        <EditInviteGroup
          initial={editor.initial}
          all={groups.data}
          close={() => {
            setEditor(undefined);
            groups.reload();
          }}
          saved={(updated) => {
            setEditor(undefined);
            groups.update((list) =>
              list.some((g) => g.group_id === updated.group_id)
                ? list.map((g) => (g.group_id === updated.group_id ? updated : g))
                : [...list, updated],
            );
            setAccess(updated.group_id);
            fail(canInviteToGroup(updated) ? "" : "该组包含运营权限，请更换角色组或手动添加成员。");
            groups.reload();
          }}
        />
      )}
    </GlassModal>
  );
}
