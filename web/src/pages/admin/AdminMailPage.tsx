import { RefreshButton } from "@/components/glass";
import { EmailFilterFields } from "@/components/admin/EmailFilterFields";
import { emailFilterProblem, previewMail, templateProblem } from "@/lib/mail";
import { PageLoading } from "@/components/layout/PageOutlet";
import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { AlertTriangle, Eye, FileText, RotateCcw, Save, Send, Server } from "lucide-react";
import { useApp } from "@/contexts/AppContext";
import { useToast } from "@/contexts/ToastContext";
import { ApiError, describeError } from "@/lib/api";
import type { MailTemplate, SmtpSettings } from "@/lib/types";
import {
  GlassBadge,
  GlassButton,
  GlassCard,
  GlassInput,
  GlassModal,
  GlassSelect,
  GlassSwitch,
  GlassTabs,
  InfoCallout,
  SectionHeader,
} from "@/components/glass";

const VAR_LABELS: Record<string, string> = {
  username: "账号名",
  code: "验证码",
  days: "续期天数",
  expires_at: "服务截止时间",
  grace_ends_at: "宽限期截止时间",
};

const SMTP_ERROR_HINTS: Record<string, string> = {
  SMTP_PASSWORD_REQUIRED: "启用 SMTP 认证时必须填写授权码或密码。",
  SMTP_KEY_UNAVAILABLE: "服务端 SMTP 加密密钥未配置或不可用，请检查服务器环境变量与部署配置。",
  SMTP_DISABLED: "SMTP 投递尚未启用，请先打开「启用邮件发送」并保存后再测试。",
  SMTP_CONFIGURATION: "SMTP 设置不完整或无效，请核对发件邮箱、主机地址与端口。",
  SMTP_AUTH_FAILED: "SMTP 身份认证失败，请核对认证用户名（留空默认发件邮箱）与邮箱授权码。",
  SMTP_TLS_FAILED:
    "TLS 握手或证书校验失败，请检查服务器域名、端口（TLS 常为 465，STARTTLS 常为 587）和加密模式。",
  SMTP_STARTTLS_REQUIRED: "目标 SMTP 服务器未提供 STARTTLS 支持，请切换为隐式 TLS 或检查端口。",
  SMTP_PROTOCOL_ERROR: "SMTP 服务器返回协议异常，通常由加密模式与端口不匹配导致。",
  SMTP_REJECTED: "邮件被 SMTP 服务器拒绝，请检查发件人地址权限、收件地址以及服务商反垃圾策略。",
  SMTP_TEMPORARY_REJECTION: "SMTP 服务器暂时限流或拒收，请稍后重试。",
  SMTP_CONNECTION_FAILED: "无法连接到 SMTP 服务器，请检查服务器地址、端口及宿主机出网防火墙。",
  SMTP_TIMEOUT: "连接或发送超时（>20s），请检查网络连通性与端口/加密模式。",
};

function explainSmtpError(error: unknown): string {
  if (error instanceof ApiError) {
    if (error.code && SMTP_ERROR_HINTS[error.code]) {
      return `${SMTP_ERROR_HINTS[error.code]}（${error.code}）`;
    }
    if (error.reason === "smtp_test_rate") {
      return "测试邮件发送过于频繁，请稍候片刻再试。";
    }
  }
  return describeError(error);
}

export function AdminMailPage() {
  const { accountRequest, syncSite } = useApp();
  const { notify } = useToast();

  const [tab, setTab] = useState<"smtp" | "templates">("smtp");

  // SMTP state
  const [smtp, setSmtp] = useState<SmtpSettings | null>(null);
  const [savedSmtpJson, setSavedSmtpJson] = useState("");
  const [smtpPass, setSmtpPass] = useState("");
  const [clearPass, setClearPass] = useState(false);
  const [smtpBusy, setSmtpBusy] = useState(false);
  const [testTo, setTestTo] = useState("");
  const [testBusy, setTestBusy] = useState(false);
  const [lastSmtpError, setLastSmtpError] = useState<string | null>(null);

  // Templates state with per-kind draft preservation
  const [templates, setTemplates] = useState<MailTemplate[]>([]);
  const [selectedKind, setSelectedKind] = useState("");
  const [drafts, setDrafts] = useState<Record<string, { subject: string; body: string }>>({});
  const [restoreOpen, setRestoreOpen] = useState(false);
  const [tplBusy, setTplBusy] = useState(false);
  const [showPreview, setShowPreview] = useState(true);
  const lastFieldRef = useRef<"subject" | "body">("body");
  const subjectRef = useRef<HTMLInputElement>(null);
  const bodyRef = useRef<HTMLTextAreaElement>(null);

  const [loading, setLoading] = useState(true);
  const [loadError, setLoadError] = useState("");

  const loadAll = useCallback(async () => {
    setLoading(true);
    setLoadError("");
    try {
      const [sm, tpls] = await Promise.all([
        accountRequest<SmtpSettings>("/admin/smtp"),
        accountRequest<{ items: MailTemplate[] }>("/admin/mail-templates"),
      ]);
      setSmtp(sm);
      setSavedSmtpJson(JSON.stringify(sm));
      setTemplates(tpls.items);
      setSelectedKind((previous) =>
        tpls.items.some((item) => item.kind === previous) ? previous : tpls.items[0]?.kind || "",
      );
      setLastSmtpError(null);
    } catch (error) {
      setLoadError(describeError(error));
    } finally {
      setLoading(false);
    }
  }, [accountRequest]);

  useEffect(() => {
    void loadAll();
  }, [loadAll]);

  const smtpDirty = Boolean(
    smtp && (JSON.stringify(smtp) !== savedSmtpJson || smtpPass.length > 0 || clearPass),
  );
  const filterError = smtp?.email_filter ? emailFilterProblem(smtp.email_filter) : "";

  const saveSmtp = async (event: React.FormEvent) => {
    event.preventDefault();
    if (!smtp || smtpBusy || !smtpDirty || filterError) return;
    if (smtp.enabled && smtp.auth && (clearPass || (!smtpPass && !smtp.password_set))) {
      setLastSmtpError("启用邮件服务并使用账号认证时，请填写授权码或保留已有授权码。");
      return;
    }
    if (
      new TextEncoder().encode(smtpPass).length > 1024 ||
      new TextEncoder().encode(smtp.username).length > 512
    ) {
      setLastSmtpError("授权码不可超过 1,024 字节，用户名不可超过 512 字节。");
      return;
    }
    setSmtpBusy(true);
    setLastSmtpError(null);
    const secret = smtpPass;
    setSmtpPass("");
    try {
      const { password_set: _, ...rest } = smtp;
      const saved = await accountRequest<SmtpSettings>("/admin/smtp", "PUT", {
        ...rest,
        ...(clearPass ? { password: null } : secret ? { password: secret } : {}),
      });
      setSmtp(saved);
      syncSite({ registration_email_required: saved.registration_email_required });
      setSavedSmtpJson(JSON.stringify(saved));
      setClearPass(false);
      notify(clearPass ? "SMTP 设置已保存，已清除授权码" : "SMTP 设置已保存", "success");
    } catch (error) {
      const msg = explainSmtpError(error);
      setLastSmtpError(msg);
      notify(msg, "error");
    } finally {
      setSmtpBusy(false);
    }
  };

  const sendTestMail = async (event: React.FormEvent) => {
    event.preventDefault();
    if (!testTo.trim() || testBusy || smtpDirty || !smtp?.enabled) return;
    setTestBusy(true);
    setLastSmtpError(null);
    try {
      await accountRequest("/admin/smtp/test", "POST", { to: testTo.trim() });
      notify(`测试邮件已交由 SMTP 服务器投递至 ${testTo.trim()}，请检查收件箱`, "success");
      setTestTo("");
    } catch (error) {
      const msg = explainSmtpError(error);
      setLastSmtpError(msg);
      notify(msg, "error");
    } finally {
      setTestBusy(false);
    }
  };

  // Active template + current draft values
  const activeTemplate = useMemo(
    () => templates.find((t) => t.kind === selectedKind) ?? null,
    [selectedKind, templates],
  );

  const currentSubject = activeTemplate
    ? (drafts[activeTemplate.kind]?.subject ?? activeTemplate.subject)
    : "";
  const currentBody = activeTemplate ? (drafts[activeTemplate.kind]?.body ?? activeTemplate.body) : "";

  const setCurrentDraft = (patch: Partial<{ subject: string; body: string }>) => {
    if (!activeTemplate) return;
    setDrafts((prev) => {
      const base = prev[activeTemplate.kind] ?? {
        subject: activeTemplate.subject,
        body: activeTemplate.body,
      };
      return { ...prev, [activeTemplate.kind]: { ...base, ...patch } };
    });
  };

  const isKindDirty = (tpl: MailTemplate) => {
    const d = drafts[tpl.kind];
    return Boolean(d && (d.subject !== tpl.subject || d.body !== tpl.body));
  };

  // Exact cursor-position variable insertion
  const insertVarAtCursor = (name: string) => {
    if (!activeTemplate) return;
    const token = `{{${name}}}`;
    const isSubject = lastFieldRef.current === "subject";
    const el = isSubject ? subjectRef.current : bodyRef.current;
    const value = isSubject ? currentSubject : currentBody;
    const start = el?.selectionStart ?? value.length;
    const end = el?.selectionEnd ?? value.length;
    const nextValue = value.slice(0, start) + token + value.slice(end);
    setCurrentDraft(isSubject ? { subject: nextValue } : { body: nextValue });

    requestAnimationFrame(() => {
      if (el) {
        el.focus();
        const cursor = start + token.length;
        el.setSelectionRange(cursor, cursor);
      }
    });
  };

  const templateError = activeTemplate
    ? templateProblem(activeTemplate.kind, activeTemplate.variables, currentSubject, currentBody)
    : "";
  const verifyMissingCode =
    (activeTemplate?.kind === "verify" || activeTemplate?.kind === "signup") &&
    !currentBody.includes("{{code}}");

  const saveTemplate = async (event: React.FormEvent) => {
    event.preventDefault();
    if (!activeTemplate || tplBusy) return;
    if (templateError) {
      notify(templateError, "error");
      return;
    }
    setTplBusy(true);
    try {
      const updated = await accountRequest<MailTemplate>(
        `/admin/mail-templates/${encodeURIComponent(activeTemplate.kind)}`,
        "PUT",
        { subject: currentSubject, body: currentBody },
      );
      setTemplates((prev) => prev.map((t) => (t.kind === updated.kind ? updated : t)));
      setDrafts((prev) => {
        const next = { ...prev };
        delete next[updated.kind];
        return next;
      });
      notify(`模板「${updated.label}」已保存`, "success");
    } catch (error) {
      notify(describeError(error), "error");
    } finally {
      setTplBusy(false);
    }
  };

  const restoreTemplate = async () => {
    if (!activeTemplate || tplBusy) return;
    setRestoreOpen(false);
    setTplBusy(true);
    try {
      const updated = await accountRequest<MailTemplate>(
        `/admin/mail-templates/${encodeURIComponent(activeTemplate.kind)}`,
        "DELETE",
      );
      setTemplates((prev) => prev.map((t) => (t.kind === updated.kind ? updated : t)));
      setDrafts((prev) => {
        const next = { ...prev };
        delete next[updated.kind];
        return next;
      });
      notify("已恢复系统默认邮件模板", "success");
    } catch (error) {
      notify(describeError(error), "error");
    } finally {
      setTplBusy(false);
    }
  };

  const renderSample = (text: string) => previewMail(text, activeTemplate?.samples || {});

  const unsavedDraftCount = templates.filter(isKindDirty).length;
  const hasDrafts = smtpDirty || unsavedDraftCount > 0;
  useEffect(() => {
    if (!hasDrafts) return;
    function warn(e: BeforeUnloadEvent) {
      e.preventDefault();
      e.returnValue = true;
    }
    window.addEventListener("beforeunload", warn);
    return () => window.removeEventListener("beforeunload", warn);
  }, [hasDrafts]);

  return (
    <div className="space-y-6">
      <SectionHeader
        title="邮件与模板"
        description="设置发信服务和用户邮箱限制，编辑验证、到期提醒和反馈通知模板。"
        actions={
          <RefreshButton
            failed={!!loadError}
            variant="subtle"
            size="sm"
            loading={loading}
            disabled={hasDrafts || smtpBusy || tplBusy}
            onClick={() => void loadAll()}
          >
            刷新配置
          </RefreshButton>
        }
      />

      {loadError && <InfoCallout tone="warning">{loadError}</InfoCallout>}
      <GlassTabs
        ariaLabel="邮件配置分区"
        value={tab}
        onChange={setTab}
        items={[
          { value: "smtp", label: "发信设置", icon: <Server className="h-3.5 w-3.5" /> },
          {
            value: "templates",
            label: unsavedDraftCount > 0 ? `邮件模板 · ${unsavedDraftCount}` : "邮件模板",
            icon: <FileText className="h-3.5 w-3.5" />,
          },
        ]}
      />

      {loading && !smtp && <PageLoading />}
      {tab === "smtp" && smtp && (
        <div className="space-y-5">
          {lastSmtpError && (
            <InfoCallout tone="danger" title="SMTP 错误诊断">
              {lastSmtpError}
            </InfoCallout>
          )}

          <GlassCard material="frosted" className="space-y-5">
            <div className="flex flex-wrap items-center justify-between gap-2">
              <h2 className="text-base font-bold text-[var(--ink-primary)]">发信服务器参数</h2>
              <div className="flex flex-wrap items-center gap-1.5">
                <GlassBadge tone={smtp.enabled ? "success" : "neutral"}>
                  {smtp.enabled ? "发信已启用" : "发信未启用"}
                </GlassBadge>
                {smtp.password_set && <GlassBadge tone="accent">已保存授权码</GlassBadge>}
                {smtpDirty && <GlassBadge tone="warning">有未保存修改</GlassBadge>}
              </div>
            </div>

            <form onSubmit={saveSmtp}>
              <fieldset disabled={smtpBusy || testBusy} className="min-w-0 space-y-4">
                <div className="rounded-2xl glass-surface-subtle px-3 py-4 sm:px-4">
                  <GlassSwitch
                    checked={smtp.enabled}
                    disabled={smtp.registration_email_required}
                    onChange={(enabled) => setSmtp({ ...smtp, enabled })}
                    label="启用邮件发送服务"
                    description={
                      smtp.registration_email_required
                        ? "如需停用发信，请先关闭注册邮箱验证。"
                        : "用于发送验证码、反馈回复和会员到期提醒。"
                    }
                  />
                  <div className="mt-4 border-t border-[var(--glass-border-subtle)] pt-4">
                    <GlassSwitch
                      checked={Boolean(smtp.registration_email_required)}
                      disabled={!smtp.enabled}
                      onChange={(registration_email_required) =>
                        setSmtp({ ...smtp, registration_email_required })
                      }
                      label="注册时验证邮箱"
                      description={
                        smtp.enabled
                          ? "注册时须填写用户名、密码并验证邮箱，成功后自动绑定。仅限邀请时还需邀请码。"
                          : "先启用邮件发送服务，即可开启注册邮箱验证。"
                      }
                    />
                  </div>
                  {smtp.email_filter && (
                    <EmailFilterFields
                      filter={smtp.email_filter}
                      error={filterError}
                      onChange={(email_filter) => setSmtp({ ...smtp, email_filter })}
                    />
                  )}
                </div>

                <div className="grid grid-cols-[repeat(auto-fit,minmax(min(100%,15rem),1fr))] gap-4">
                  <GlassInput
                    label="发件人邮箱（From）"
                    type="email"
                    placeholder="noreply@example.com"
                    required={smtp.enabled}
                    maxLength={254}
                    value={smtp.from_address}
                    onChange={(e) => setSmtp({ ...smtp, from_address: e.target.value })}
                  />
                  <GlassInput
                    label="SMTP 服务器主机"
                    placeholder="smtp.example.com"
                    required={smtp.enabled}
                    maxLength={253}
                    value={smtp.host}
                    onChange={(e) => setSmtp({ ...smtp, host: e.target.value })}
                  />
                  <GlassInput
                    label="端口"
                    hint={smtp.security === "tls" ? "隐式 TLS 常用 465" : "STARTTLS 常用 587"}
                    type="number"
                    min={1}
                    max={65535}
                    value={smtp.port || ""}
                    required
                    onChange={(e) => setSmtp({ ...smtp, port: Number(e.target.value) })}
                  />
                  <GlassSelect
                    label="传输加密方式"
                    value={smtp.security}
                    onChange={(e) =>
                      setSmtp({ ...smtp, security: e.target.value as SmtpSettings["security"] })
                    }
                  >
                    <option value="tls">隐式 TLS</option>
                    <option value="starttls">STARTTLS</option>
                  </GlassSelect>
                  <GlassInput
                    label="SMTP 授权码 / 密码"
                    type="password"
                    autoComplete="new-password"
                    hint={smtp.password_set ? "已加密保存，留空表示保持现有密码不变" : "开启 SMTP 认证时必填"}
                    value={smtpPass}
                    disabled={clearPass || !smtp.auth}
                    onChange={(e) => setSmtpPass(e.target.value)}
                  />
                  <GlassInput
                    label="认证用户名（选填）"
                    hint="留空时自动使用上方发件人邮箱"
                    disabled={!smtp.auth}
                    value={smtp.username}
                    onChange={(e) => setSmtp({ ...smtp, username: e.target.value })}
                  />
                </div>

                <div className="flex flex-wrap items-center gap-5 pt-1">
                  <GlassSwitch
                    checked={smtp.auth}
                    onChange={(auth) => {
                      setSmtp({ ...smtp, auth });
                      if (!auth) setSmtpPass("");
                    }}
                    label="需要 SMTP 账号密码认证"
                  />
                  {smtp.password_set && (
                    <GlassSwitch
                      checked={clearPass}
                      onChange={(value) => {
                        setClearPass(value);
                        if (value) setSmtpPass("");
                      }}
                      label="保存时清除已保存的授权码"
                    />
                  )}
                </div>

                <div className="flex flex-wrap items-center gap-2 pt-2">
                  <GlassButton
                    type="submit"
                    variant="tinted"
                    loading={smtpBusy}
                    disabled={!smtpDirty || !!filterError}
                  >
                    <Save className="h-4 w-4" />
                    保存 SMTP 配置
                  </GlassButton>
                  {smtpDirty && (
                    <GlassButton
                      onClick={() => {
                        setSmtp(JSON.parse(savedSmtpJson) as SmtpSettings);
                        setSmtpPass("");
                        setClearPass(false);
                        setLastSmtpError(null);
                      }}
                    >
                      撤销修改
                    </GlassButton>
                  )}
                </div>
              </fieldset>
            </form>
          </GlassCard>

          {/* Test Email Card */}
          <GlassCard material="frosted" className="space-y-3">
            <h3 className="text-sm font-bold text-[var(--ink-primary)]">连通性测试</h3>
            {smtpDirty && (
              <InfoCallout tone="warning">
                您有尚未保存的 SMTP 参数修改。为避免测试旧配置，请先点击上方「保存 SMTP
                配置」后再发送测试邮件。
              </InfoCallout>
            )}
            <form onSubmit={sendTestMail} className="flex flex-wrap items-end gap-3">
              <div className="min-w-0 flex-[1_1_16rem] max-w-sm">
                <GlassInput
                  label="收件人测试邮箱"
                  hint="后端将真实连接已保存的 SMTP 服务器并投递一封测试邮件（超时 20 秒）"
                  type="email"
                  required
                  placeholder="test@example.com"
                  disabled={!smtp.enabled || smtpDirty}
                  value={testTo}
                  onChange={(e) => setTestTo(e.target.value)}
                />
              </div>
              <GlassButton
                type="submit"
                variant="glass"
                disabled={!smtp.enabled || smtpDirty}
                loading={testBusy}
              >
                <Send className="h-4 w-4" />
                发送测试邮件
              </GlassButton>
            </form>
          </GlassCard>
        </div>
      )}

      {tab === "templates" && activeTemplate && (
        <div className="mail-columns grid gap-5 items-start">
          {/* Template Editor */}
          <GlassCard material="frosted" className="space-y-4">
            <div className="flex flex-wrap items-center justify-between gap-2">
              <div className="flex flex-wrap items-center gap-2">
                <h2 className="text-base font-bold text-[var(--ink-primary)]">编辑邮件模板</h2>
                <GlassBadge tone={activeTemplate.customized ? "accent" : "neutral"}>
                  {activeTemplate.customized ? "已自定义" : "系统默认"}
                </GlassBadge>
                {isKindDirty(activeTemplate) && <GlassBadge tone="warning">草稿未保存</GlassBadge>}
              </div>
              <GlassButton variant="subtle" size="sm" onClick={() => setShowPreview((v) => !v)}>
                <Eye className="h-3.5 w-3.5" />
                {showPreview ? "隐藏预览" : "显示预览"}
              </GlassButton>
            </div>

            <form onSubmit={saveTemplate} className="space-y-4">
              <div className="max-w-sm">
                <GlassSelect
                  label="邮件类型"
                  value={selectedKind}
                  disabled={tplBusy}
                  onChange={(e) => setSelectedKind(e.target.value)}
                >
                  {templates.map((t) => (
                    <option key={t.kind} value={t.kind}>
                      {t.label}
                      {isKindDirty(t) ? " *（有未保存草稿）" : t.customized ? "（已自定义）" : ""}
                    </option>
                  ))}
                </GlassSelect>
              </div>

              {(activeTemplate.kind === "verify" || activeTemplate.kind === "signup") && (
                <InfoCallout>
                  验证邮件正文中必须包含 <code>{"{{code}}"}</code>，发送时会替换为一次性验证码。
                </InfoCallout>
              )}

              <label className="grid gap-1.5 text-sm">
                <span className="text-xs font-medium text-[var(--ink-secondary)]">邮件标题</span>
                <input
                  ref={subjectRef}
                  aria-label="邮件标题"
                  maxLength={160}
                  disabled={tplBusy}
                  required
                  value={currentSubject}
                  onFocus={() => {
                    lastFieldRef.current = "subject";
                  }}
                  onChange={(e) => setCurrentDraft({ subject: e.target.value })}
                  className="w-full h-11 rounded-2xl px-3.5 text-sm bg-[var(--input-bg)] border border-[var(--input-border)] text-[var(--ink-primary)]"
                />
              </label>

              <label className="grid gap-1.5 text-sm">
                <span className="text-xs font-medium text-[var(--ink-secondary)]">邮件正文</span>
                <textarea
                  ref={bodyRef}
                  aria-label="邮件正文"
                  maxLength={4000}
                  disabled={tplBusy}
                  required
                  rows={8}
                  value={currentBody}
                  onFocus={() => {
                    lastFieldRef.current = "body";
                  }}
                  onChange={(e) => setCurrentDraft({ body: e.target.value })}
                  className="w-full rounded-2xl p-3.5 text-sm bg-[var(--input-bg)] border border-[var(--input-border)] text-[var(--ink-primary)] leading-relaxed"
                />
              </label>

              {activeTemplate.variables.length > 0 && (
                <div className="space-y-1.5">
                  <p className="text-xs text-[var(--ink-muted)]">点击变量可插入标题或正文的光标处。</p>
                  <div className="flex flex-wrap gap-1.5">
                    {activeTemplate.variables.map((v) => (
                      <GlassButton
                        key={v}
                        variant="subtle"
                        size="sm"
                        disabled={tplBusy}
                        onClick={() => insertVarAtCursor(v)}
                      >
                        {VAR_LABELS[v] ?? v} <code className="font-mono text-[11px]">{`{{${v}}}`}</code>
                      </GlassButton>
                    ))}
                  </div>
                </div>
              )}

              <div className="flex flex-wrap items-center gap-2 pt-2">
                {templateError && (
                  <p role="alert" className="w-full text-sm text-[var(--danger)]">
                    {templateError}
                  </p>
                )}
                <GlassButton
                  type="submit"
                  variant="tinted"
                  loading={tplBusy}
                  disabled={!!templateError || !isKindDirty(activeTemplate)}
                >
                  <Save className="h-4 w-4" />
                  保存当前模板
                </GlassButton>
                {isKindDirty(activeTemplate) && (
                  <GlassButton
                    variant="ghost"
                    size="sm"
                    onClick={() =>
                      setDrafts((prev) => {
                        const next = { ...prev };
                        delete next[activeTemplate.kind];
                        return next;
                      })
                    }
                  >
                    撤销未保存草稿
                  </GlassButton>
                )}
                <GlassButton
                  variant="subtle"
                  size="sm"
                  disabled={!activeTemplate.customized || tplBusy}
                  onClick={() => setRestoreOpen(true)}
                >
                  <RotateCcw className="h-3.5 w-3.5" />
                  恢复系统默认
                </GlassButton>
              </div>
            </form>
          </GlassCard>

          {/* Live HTML Email Preview */}
          {showPreview && (
            <GlassCard material="frosted" className="mail-preview space-y-3">
              <div className="flex items-center justify-between gap-2">
                <h3 className="text-sm font-bold text-[var(--ink-primary)]">渲染效果预览（示例数据）</h3>
                {verifyMissingCode && (
                  <span className="text-xs text-[var(--danger)] flex items-center gap-1">
                    <AlertTriangle className="h-3.5 w-3.5" />
                    缺少验证码变量
                  </span>
                )}
              </div>
              <div className="mail-preview-stage">
                <div className="mail-paper">
                  <div className="px-6 pt-6 pb-4 text-center text-base font-bold text-sky-400 tracking-wide">
                    Audnext
                  </div>
                  <div className="px-6 pb-6 space-y-3">
                    <h4 className="text-lg font-bold text-slate-100 leading-snug">
                      {renderSample(currentSubject) || "（未填写标题）"}
                    </h4>
                    <div className="text-sm leading-relaxed text-slate-300 whitespace-pre-wrap break-words">
                      {renderSample(currentBody) || "（未填写正文）"}
                    </div>
                  </div>
                  <div className="border-t border-slate-800 px-6 py-4 text-center text-[11px] text-slate-400">
                    此邮件由 Audnext 自动发送，请勿直接回复。
                  </div>
                </div>
              </div>
            </GlassCard>
          )}
        </div>
      )}
      <GlassModal
        open={restoreOpen}
        onClose={() => setRestoreOpen(false)}
        title="恢复默认模板"
        size="sm"
        footer={
          <>
            <GlassButton onClick={() => setRestoreOpen(false)}>取消</GlassButton>
            <GlassButton variant="danger" onClick={restoreTemplate}>
              确认恢复
            </GlassButton>
          </>
        }
      >
        <p className="text-sm leading-7">
          「{activeTemplate?.label}」将恢复为系统默认标题和正文，本次草稿会清除。
        </p>
      </GlassModal>
    </div>
  );
}
