import { useEffect, useState, type FormEvent } from "react";
import { ExternalLink, Pencil, Play, Plus, ShieldCheck, Trash2 } from "lucide-react";
import {
  GlassBadge,
  GlassButton,
  GlassCard,
  GlassInput,
  GlassModal,
  GlassSelect,
  InfoCallout,
} from "@/components/glass";
import { credentialProblem, modes, scenes, type Settings, type CredentialInput } from "@/lib/geetestSettings";
import { challenge, type CaptchaMode, type Challenge } from "@/lib/geetest";
import { describeError } from "@/lib/api";
import { useApp } from "@/contexts/AppContext";

interface EditorProps {
  saved: Settings;
  busy: boolean;
  onClose: () => void;
  onCommit: (profile: CredentialInput | null) => Promise<void>;
}

function CredentialEditor({ saved, busy, onClose, onCommit }: EditorProps) {
  const existing = saved.provider;
  const [id, setId] = useState(existing?.captcha_id ?? "");
  const [key, setKey] = useState("");
  const [deleting, setDeleting] = useState(false);
  const [error, setError] = useState("");
  const affected = scenes.filter(({ id }) => saved.policy.scenes[id]);
  const keepingId = existing?.captcha_id === id;
  const modified = id !== (existing?.captcha_id ?? "") || !!key;
  useEffect(() => {
    if (!modified) return;
    function warn(e: BeforeUnloadEvent) {
      e.preventDefault();
      e.returnValue = true;
    }
    window.addEventListener("beforeunload", warn);
    return () => window.removeEventListener("beforeunload", warn);
  }, [modified]);

  const title = deleting ? "删除极验行为验 4.0" : existing ? "编辑极验行为验 4.0" : "添加极验行为验 4.0";
  const close = () => {
    if (!busy) onClose();
  };

  async function commit(remove: boolean) {
    if (busy) return;
    if (!remove) {
      const problem = credentialProblem(existing, id, key);
      if (problem) return setError(problem);
    }
    setError("");
    try {
      await onCommit(remove ? null : { captcha_id: id, ...(key ? { captcha_key: key } : {}) });
    } catch (reason) {
      setError(describeError(reason));
    }
  }

  return (
    <GlassModal
      open
      title={title}
      onClose={close}
      size="sm"
      footer={
        deleting ? (
          <>
            <GlassButton
              disabled={busy}
              onClick={() => {
                setDeleting(false);
                setError("");
              }}
            >
              返回
            </GlassButton>
            <GlassButton variant="danger" loading={busy} onClick={() => void commit(true)}>
              确认删除
            </GlassButton>
          </>
        ) : (
          <>
            <GlassButton disabled={busy} onClick={close}>
              取消
            </GlassButton>
            <GlassButton
              type="submit"
              form="geetest-credential"
              variant="tinted"
              loading={busy}
              disabled={!saved.key_available}
            >
              验证并保存
            </GlassButton>
          </>
        )
      }
    >
      {deleting ? (
        <div className="space-y-3 text-sm leading-relaxed">
          <p>将从本站删除 ID 和密钥，关闭人机验证并清空所有场景选择。</p>
          {!!affected.length && (
            <InfoCallout tone="warning">
              {affected.map((s) => s.label).join("、")}的验证也会关闭。
            </InfoCallout>
          )}
        </div>
      ) : (
        <form
          id="geetest-credential"
          autoComplete="off"
          onSubmit={(event: FormEvent) => {
            event.preventDefault();
            if (saved.key_available) void commit(false);
          }}
        >
          <fieldset className="min-w-0 space-y-4" disabled={busy}>
            <p className="text-sm leading-relaxed text-[var(--ink-secondary)]">
              保存时将发起一次极验，服务器校验通过后才会保存。所有场景共用这套凭据。
            </p>
            <GlassInput
              label="验证 ID（captcha_id）"
              placeholder="输入 32 位验证 ID"
              spellCheck={false}
              autoCapitalize="none"
              autoComplete="off"
              disabled={!saved.key_available}
              maxLength={64}
              value={id}
              onChange={(e) => {
                setId(e.target.value.trim());
                setError("");
              }}
            />
            <GlassInput
              label="验证密钥（captcha_key）"
              type="password"
              autoComplete="off"
              disabled={!saved.key_available}
              value={key}
              placeholder={keepingId ? "已保存，留空保留原密钥" : "输入对应的验证密钥"}
              onChange={(e) => {
                setKey(e.target.value.trim());
                setError("");
              }}
            />
            {saved.enabled && !!affected.length && modified && (
              <InfoCallout tone="warning">
                保存后，{affected.map((s) => s.label).join("、")}将立即使用新凭据。
              </InfoCallout>
            )}
            <div className="flex flex-wrap items-center justify-between gap-2">
              <a
                className="inline-flex min-h-11 items-center gap-1 text-sm text-[var(--accent)] hover:underline"
                target="_blank"
                rel="noopener noreferrer"
                href="https://docs.geetest.com/gt4/handbook/"
              >
                获取凭据 <ExternalLink size={14} aria-hidden="true" />
              </a>
              {existing && (
                <button
                  type="button"
                  className="inline-flex min-h-11 items-center gap-1.5 text-sm text-[var(--danger)]"
                  onClick={() => {
                    setDeleting(true);
                    setError("");
                  }}
                >
                  <Trash2 size={15} aria-hidden="true" />
                  删除极验
                </button>
              )}
            </div>
          </fieldset>
        </form>
      )}
      {error && (
        <p role="alert" className="mt-3 text-sm text-[var(--danger)]">
          {error}
        </p>
      )}
    </GlassModal>
  );
}

function TestDialog({ saved, onClose }: Pick<EditorProps, "saved" | "onClose">) {
  const { accountRequest } = useApp();
  const [mode, setMode] = useState<CaptchaMode>("smart");
  const [busy, setBusy] = useState(false);
  const [result, setResult] = useState<{ ok: boolean; message: string }>();
  async function test() {
    if (busy) return;
    setBusy(true);
    setResult(undefined);
    try {
      const input = { revision: saved.revision, mode };
      const params = await accountRequest<Challenge>("/admin/geetest/challenge", "POST", input);
      const geetest = await challenge(params.captcha_id, saved.policy, params);
      await accountRequest("/admin/geetest/test", "POST", { ...input, geetest });
      setResult({ ok: true, message: "测试通过" });
    } catch (reason) {
      setResult({ ok: false, message: describeError(reason) });
    } finally {
      setBusy(false);
    }
  }
  const close = () => {
    if (!busy) onClose();
  };
  return (
    <GlassModal
      open
      size="sm"
      title="测试极验"
      onClose={close}
      footer={
        <>
          <GlassButton onClick={close} disabled={busy}>
            关闭
          </GlassButton>
          <GlassButton variant="tinted" onClick={() => void test()} loading={busy}>
            开始测试
          </GlassButton>
        </>
      }
    >
      <div className="space-y-3">
        <GlassSelect
          label="验证方法"
          value={mode}
          disabled={busy}
          onChange={(e) => {
            setMode(e.target.value as CaptchaMode);
            setResult(undefined);
          }}
        >
          {modes.map(({ label, value }) => (
            <option key={value} value={value}>
              {label}
            </option>
          ))}
        </GlassSelect>
        <p className="text-sm leading-relaxed text-[var(--ink-secondary)]">
          {modes.find((m) => m.value === mode)?.setup} 测试使用已保存的设置，不会启用任何场景。
        </p>
        <a
          target="_blank"
          rel="noopener noreferrer"
          href="https://docs.geetest.com/gt4/features/direct"
          className="inline-flex items-center gap-1 text-sm text-[var(--accent)] hover:underline"
        >
          查看极验配置说明
          <ExternalLink size={14} aria-hidden="true" />
        </a>
        {result && (
          <p
            role={result.ok ? "status" : "alert"}
            className={result.ok ? "text-sm text-[var(--positive)]" : "text-sm text-[var(--danger)]"}
          >
            {result.message}
          </p>
        )}
      </div>
    </GlassModal>
  );
}

type CredentialsProps = Omit<EditorProps, "onClose">;

export function GeetestCredentials({ saved, busy, onCommit }: CredentialsProps) {
  const [dialog, setDialog] = useState<"edit" | "test">();
  const [error, setError] = useState("");
  const provider = saved.provider;
  const id = provider?.captcha_id;
  const ready = provider?.verified;
  const close = () => setDialog(undefined);
  return (
    <GlassCard className="geetest-credentials">
      <div className="flex flex-wrap items-center justify-between gap-2">
        <h2 className="flex items-center gap-2 font-semibold">
          <ShieldCheck className="text-[var(--accent)]" size={20} aria-hidden="true" />
          极验行为验 4.0
        </h2>
        <GlassBadge tone={ready ? "success" : provider ? "warning" : "neutral"}>
          {ready ? "已验证" : provider ? "待验证" : "未配置"}
        </GlassBadge>
      </div>
      <div className="geetest-profile">
        <div className="min-w-0 text-sm leading-relaxed text-[var(--ink-secondary)]">
          {id && (
            <span className="block font-mono text-sm">
              ID {id.slice(0, 6)}…{id.slice(-6)}
            </span>
          )}
          {!provider
            ? "添加一套 ID 和密钥，所有场景共用。"
            : ready
              ? "所有场景共用这套凭据。"
              : "已保留原密钥，验证通过后即可选择场景。"}
        </div>
        <div className="geetest-actions">
          <GlassButton
            size="sm"
            variant={provider ? "glass" : "tinted"}
            disabled={busy || (!provider && !saved.key_available)}
            onClick={() => {
              setDialog("edit");
              setError("");
            }}
          >
            {provider ? (
              <>
                <Pencil size={14} aria-hidden="true" />
                编辑凭据
              </>
            ) : (
              <>
                <Plus size={16} aria-hidden="true" />
                添加极验
              </>
            )}
          </GlassButton>
          {provider &&
            (ready ? (
              <GlassButton size="sm" disabled={busy} onClick={() => setDialog("test")}>
                <Play size={14} aria-hidden="true" />
                测试验证
              </GlassButton>
            ) : (
              <GlassButton
                variant="tinted"
                size="sm"
                disabled={!saved.key_available}
                loading={busy}
                onClick={async () => {
                  if (busy) return;
                  setError("");
                  try {
                    await onCommit({ captcha_id: provider.captcha_id });
                  } catch (reason) {
                    setError(describeError(reason));
                  }
                }}
              >
                验证并保存
              </GlassButton>
            ))}
        </div>
      </div>
      {error && (
        <p role="alert" className="mt-3 text-sm text-[var(--danger)]">
          {error}
        </p>
      )}
      {!saved.key_available && (
        <InfoCallout tone="warning">
          请为 API 配置持久密钥文件 AB_GEETEST_KEY_FILE 或 AB_INVITE_KEY_FILE。
        </InfoCallout>
      )}
      {dialog === "edit" && (
        <CredentialEditor
          saved={saved}
          busy={busy}
          onClose={close}
          onCommit={async (candidate) => {
            await onCommit(candidate);
            close();
          }}
        />
      )}
      {dialog === "test" && <TestDialog saved={saved} onClose={close} />}
    </GlassCard>
  );
}
