import { useEffect, useRef, useState } from "react";
import { Check, Send, X } from "lucide-react";
import { useApp } from "@/contexts/AppContext";
import { useToast } from "@/contexts/ToastContext";
import { useAccountData } from "@/hooks/useAccountData";
import { useArrayPages } from "@/hooks/useArrayPages";
import { ApiError, describeError } from "@/lib/api";
import { randomUUID } from "@/lib/browser";
import { audienceName, audiences, messageDraft, type Audience, type MessageDraft } from "@/lib/messages";
import type { AccessGroup, Member } from "@/lib/types";
import { GlassButton, GlassInput, GlassModal, GlassSwitch, GlassTabs, GlassTextarea, InfoCallout } from "@/components/glass";

function Recipients({
  audience,
  selected,
  limit,
  toggle,
}: {
  audience: "groups" | "users";
  selected: Map<string, string>;
  limit: number;
  toggle: (id: string, name: string) => void;
}) {
  const [term, setTerm] = useState("");
  const [query, setQuery] = useState("");
  const people = audience === "users";
  useEffect(() => {
    const timer = window.setTimeout(() => setQuery(term.trim()), 250);
    return () => window.clearTimeout(timer);
  }, [term]);
  const groups = useAccountData<AccessGroup[]>(people ? null : "/admin/groups");
  const users = useArrayPages<Member>(
    people ? "/admin/users" + (query ? "?q=" + encodeURIComponent(query) : "") : null,
    "user_id",
  );
  const { loading, error, reload } = people ? users : groups;
  const pending = people && term.trim() !== query;
  const options = people
    ? users.rows.map((user) => ({
        id: user.user_id,
        name: user.username,
        info: user.disabled_at ? "已停用" : user.administrator ? "管理员" : "",
        disabled: !!user.disabled_at,
      }))
    : (groups.data || [])
        .filter((group) => group.name.toLowerCase().includes(term.trim().toLowerCase()))
        .map((group) => ({
          id: group.group_id,
          name: group.name,
          info: group.member_count + " 人",
          disabled: group.member_count === 0,
        }));
  return (
    <div className="space-y-2">
      <GlassInput
        type="search"
        maxLength={128}
        placeholder={people ? "搜索用户名" : "搜索角色组"}
        aria-label={people ? "搜索用户名" : "搜索角色组"}
        value={term}
        onChange={(event) => setTerm(event.target.value)}
      />
      {selected.size > 0 && (
        <div className="flex flex-wrap items-center gap-1.5">
          {[...selected].map(([id, name]) => (
            <GlassButton key={id} size="sm" variant="subtle" aria-label={"移除 " + name} onClick={() => toggle(id, name)}>
              <span className="max-w-40 truncate">{name}</span>
              <X size={13} />
            </GlassButton>
          ))}
        </div>
      )}
      <div className="glass-scroll max-h-44 overflow-y-auto overscroll-contain rounded-xl bg-[var(--glass-bg-subtle)] p-1 text-sm">
        {!pending && options.map(({ id, name, info, disabled }) => {
          const checked = selected.has(id);
          return (
            <button
              key={id}
              type="button"
              aria-pressed={checked}
              disabled={!checked && (disabled || selected.size >= limit)}
              className="flex min-h-11 w-full items-center gap-2.5 rounded-lg px-3 py-1.5 text-left hover:bg-[var(--glass-bg-hover)] disabled:opacity-50 aria-pressed:bg-[var(--accent-soft)]"
              onClick={() => toggle(id, name)}
            >
              <span className="grid size-4 shrink-0 place-items-center rounded border border-current text-[var(--accent)]">
                {checked && <Check size={13} />}
              </span>
              <span className="min-w-0 flex-1 [overflow-wrap:anywhere]">{name}</span>
              <span className="text-xs text-[var(--ink-muted)]">{info}</span>
            </button>
          );
        })}
        {error && (
          <button type="button" className="w-full p-3 text-sm" onClick={reload}>{error} · 重试</button>
        )}
        {(pending || (!error && !options.length)) && (
          <p className="p-3 text-center text-[var(--ink-muted)]" role="status">
            {loading || pending ? "正在加载…" : "暂无匹配项"}
          </p>
        )}
        {people && users.more && !pending && (
          <GlassButton variant="ghost" className="w-full" loading={users.loading} onClick={users.next}>
            更多用户
          </GlassButton>
        )}
      </div>
      <p className="text-xs text-[var(--ink-muted)]" role="status">
        已选 {selected.size} / {limit} {people ? "人" : "个组，重复成员只收一条"}
      </p>
    </div>
  );
}

interface Preview {
  draft: MessageDraft;
  snapshot: string;
  recipient_count: number;
  key: string;
}

export function MessageComposer({ close, sent }: { close: () => void; sent: () => void }) {
  const { accountRequest, profile } = useApp();
  const { notify } = useToast();
  const limit = profile?.limits?.admin_batch ?? 1;
  const [audience, setAudience] = useState<Audience>("all");
  const [selected, setSelected] = useState(new Map<string, string>());
  const [includeFutureUsers, setIncludeFutureUsers] = useState(false);
  const [title, setTitle] = useState("");
  const [body, setBody] = useState("");
  const [preview, setPreview] = useState<Preview>();
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState("");
  const previous = useRef<{ snapshot: string; key: string }>(undefined);
  const draft = messageDraft(title, body, audience, selected, limit, includeFutureUsers);

  function toggle(id: string, name: string) {
    const next = new Map(selected);
    if (next.has(id)) next.delete(id);
    else if (next.size < limit) next.set(id, name);
    setSelected(next);
  }

  async function review() {
    if (busy || !draft) return;
    setBusy(true);
    setError("");
    try {
      const result = await accountRequest<{ snapshot: string; recipient_count: number }>(
        "/admin/messages/preview", "POST", draft,
      );
      // Reuse the key after a lost response, even if the sender reopens the preview.
      if (previous.current?.snapshot !== result.snapshot) {
        previous.current = { snapshot: result.snapshot, key: randomUUID() };
      }
      setPreview({ ...result, draft, key: previous.current.key });
    } catch (e) {
      setError(describeError(e));
    } finally {
      setBusy(false);
    }
  }

  async function send() {
    if (busy || !preview) return;
    setBusy(true);
    setError("");
    try {
      const result = await accountRequest<{ recipient_count: number }>(
        "/admin/messages", "POST", { draft: preview.draft, snapshot: preview.snapshot }, preview.key,
      );
      const more = preview.draft.include_future_users ? "，新用户注册时也会收到" : "";
      notify("已发送给 " + result.recipient_count + " 人" + more, "success");
      sent();
    } catch (e) {
      if (e instanceof ApiError && (e.status === 409 || e.status === 422)) setPreview(undefined);
      setError(describeError(e));
    } finally {
      setBusy(false);
    }
  }

  return (
    <GlassModal
      key={preview ? "review" : "edit"}
      open
      title={preview ? "确认发送" : "新建站内消息"}
      onClose={() => !busy && close()}
      footer={
        <>
          <GlassButton disabled={busy} onClick={() => { setError(""); if (preview) setPreview(undefined); else close(); }}>
            {preview ? "返回修改" : "取消"}
          </GlassButton>
          <GlassButton variant="tinted" loading={busy} disabled={!preview && !draft} onClick={preview ? send : review}>
            <Send size={16} />
            {preview ? "发送给 " + preview.recipient_count + " 人" : "预览并核对"}
          </GlassButton>
        </>
      }
    >
      {error && <div className="mb-4" role="alert"><InfoCallout tone="warning">{error}</InfoCallout></div>}
      {preview ? (
        <section className="space-y-4 [overflow-wrap:anywhere]">
          <InfoCallout title={(preview.draft.include_future_users ? "现在发送给 " : "将发送给 ") + preview.recipient_count + " 人"}>
            {audienceName(preview.draft.audience, [...selected.values()])}
            {preview.draft.include_future_users && (
              <p className="mt-1">以后注册的用户也会收到，直到关闭此选项或撤回消息。</p>
            )}
          </InfoCallout>
          <h3 className="text-lg font-semibold">{preview.draft.title}</h3>
          <p className="text-sm leading-7 whitespace-pre-wrap">{preview.draft.body}</p>
        </section>
      ) : (
        <fieldset className="min-w-0 space-y-4" disabled={busy}>
          <div className="space-y-2">
            <GlassTabs
              ariaLabel="收件人"
              className="w-full"
              items={[...audiences]}
              value={audience}
              onChange={(value) => {
                if (value === audience) return;
                setAudience(value);
                setIncludeFutureUsers(false);
                setSelected(new Map());
                setError("");
              }}
            />
            {audience === "all" ? (
              <div className="space-y-2">
                <p className="text-xs text-[var(--ink-muted)]">发送给所有启用的账号，含管理员。</p>
                <GlassSwitch
                  label="以后注册的用户也接收"
                  description="开启后，新用户注册时自动收到这条消息。"
                  checked={includeFutureUsers}
                  onChange={setIncludeFutureUsers}
                  disabled={busy}
                />
              </div>
            ) : (
              <Recipients key={audience} audience={audience} selected={selected} limit={limit} toggle={toggle} />
            )}
          </div>
          <GlassInput
            label="消息标题"
            required
            maxLength={100}
            value={title}
            onChange={(event) => setTitle(event.target.value)}
            placeholder="最多 100 字"
          />
          <GlassTextarea
            label="消息正文"
            required
            rows={6}
            maxLength={4000}
            value={body}
            onChange={(event) => setBody(event.target.value)}
            hint={body.length + " / 4,000"}
          />
        </fieldset>
      )}
    </GlassModal>
  );
}
