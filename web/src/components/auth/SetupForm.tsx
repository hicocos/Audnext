import { useState, type FormEvent } from "react";
import { ArrowRight } from "lucide-react";
import { useApp } from "@/contexts/AppContext";
import { ApiError, describeError, request } from "@/lib/api";
import { GlassButton } from "@/components/glass/GlassButton";
import { GlassInput } from "@/components/glass/GlassFields";

export function SetupForm({ onLoginNeeded }: { onLoginNeeded: (name: string, message: string) => void }) {
  const { login } = useApp();
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState("");

  async function submit(event: FormEvent<HTMLFormElement>) {
    event.preventDefault();
    if (busy) return;
    const form = new FormData(event.currentTarget);
    const siteName = String(form.get("site_name")).trim();
    const username = String(form.get("username")).trim();
    const password = String(form.get("password"));
    if (!username || [...username].length > 128) return setError("请填写 1 至 128 个字符的管理员账号。");
    if ([...siteName].length > 100) return setError("站点名称最多 100 个字符。");
    if ([...password].length < 12 || [...password].length > 1024)
      return setError("管理员密码须为 12 至 1024 个字符。");
    if (password !== form.get("confirm")) return setError("两次输入的密码不一致，请重新确认。");
    setBusy(true);
    setError("");
    try {
      await request<void>("/auth/setup", "POST", { site_name: siteName || "Audnext", username, password });
    } catch (reason) {
      setBusy(false);
      if (reason instanceof ApiError && reason.code === "SETUP_COMPLETE") {
        onLoginNeeded(username, "管理员已创建，请直接登录。");
        return;
      }
      setError(describeError(reason));
      return;
    }
    // Account creation has committed even if automatic sign-in fails.
    try {
      await login({ username, password, newlyRegistered: true });
    } catch {
      onLoginNeeded(username, "管理员已创建，请使用刚设置的密码登录。");
    }
  }

  return (
    <>
      <h1>欢迎使用 Audnext</h1>
      <p className="auth-subtitle">首次使用，先创建管理员账号</p>
      <form className="auth-form" onSubmit={submit}>
        <GlassInput
          label="站点名称"
          name="site_name"
          defaultValue="Audnext"
          placeholder="Audnext"
          autoComplete="off"
          maxLength={100}
          readOnly={busy}
        />
        <GlassInput
          label="管理员账号"
          name="username"
          defaultValue="admin"
          autoComplete="username"
          autoCapitalize="none"
          spellCheck={false}
          maxLength={128}
          required
          readOnly={busy}
        />
        <GlassInput
          label="管理员密码"
          name="password"
          type="password"
          autoComplete="new-password"
          placeholder="至少 12 个字符"
          required
          readOnly={busy}
        />
        <GlassInput
          label="确认密码"
          name="confirm"
          type="password"
          autoComplete="new-password"
          placeholder="请再输入一次密码"
          required
          readOnly={busy}
        />
        {error && (
          <p role="alert" className="text-sm text-[var(--danger)]">
            {error}
          </p>
        )}
        <GlassButton
          type="submit"
          variant="tinted"
          size="lg"
          className="auth-submit"
          loading={busy}
          pendingLabel="正在创建管理员…"
        >
          创建并登录 <ArrowRight size={17} aria-hidden="true" />
        </GlassButton>
      </form>
    </>
  );
}
