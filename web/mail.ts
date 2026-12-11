import { ApiError } from "./api.js";

type MailRequest = <T>(path: string, method?: string, data?: object, key?: string, signal?: AbortSignal) => Promise<T>;

function element<T extends HTMLElement = HTMLElement>(id: string): T {
  return document.getElementById(id) as T;
}

function control<T extends HTMLInputElement | HTMLSelectElement | HTMLTextAreaElement = HTMLInputElement>(
  form: HTMLFormElement, name: string,
): T {
  return form.elements.namedItem(name) as T;
}

function report(target: HTMLElement, message: string, error = false): void {
  target.textContent = message;
  target.dataset.error = String(error);
}

function mailError(error: unknown, fallback: string, messages: Record<string, string> = {}): string {
  if (!(error instanceof ApiError)) return fallback;
  if (Object.hasOwn(messages, error.code)) return messages[error.code];
  if (error.status === 429) return "操作过于频繁，请稍后重试。";
  return fallback;
}

function panelActions(panel: HTMLDetailsElement, status: HTMLElement, render: (busy: boolean) => void) {
  let operation: AbortController | undefined;
  return {
    get busy() { return Boolean(operation); },
    reset() {
      operation?.abort();
      operation = undefined;
      panel.removeAttribute("aria-busy");
      report(status, "");
      render(false);
    },
    async run(progress: string, execute: (signal: AbortSignal) => Promise<string>,
        failure: (error: unknown) => string): Promise<boolean> {
      if (operation || !panel.open || panel.closest("[hidden]")) return false;
      const run = new AbortController();
      operation = run;
      const active = document.activeElement;
      panel.setAttribute("aria-busy", "true");
      report(status, progress);
      render(true);
      try {
        const result = await execute(run.signal);
        if (run.signal.aborted) return false;
        report(status, result);
        return true;
      } catch (error) {
        if (!run.signal.aborted) report(status, failure(error), true);
        return false;
      } finally {
        if (operation === run) {
          operation = undefined;
          panel.removeAttribute("aria-busy");
          render(false);
          if (active instanceof HTMLElement && panel.contains(active) && document.activeElement === document.body
              && active.getClientRects().length) active.focus({ preventScroll: true });
        }
      }
    },
  };
}

interface SmtpSettings {
  enabled: boolean;
  from_address: string;
  host: string;
  port: number;
  security: "tls" | "starttls";
  auth: boolean;
  username: string;
  password_set: boolean;
}

const smtpErrors: Record<string, string> = {
  SMTP_PASSWORD_REQUIRED: "启用 SMTP 认证需要授权码。请填写授权码后再保存。",
  SMTP_KEY_UNAVAILABLE: "服务端暂无法保存或读取授权码，请检查服务配置。",
  SMTP_DISABLED: "已保存的 SMTP 设置未启用。请重新打开 SMTP 发信并核对设置。",
  SMTP_CONFIGURATION: "已保存的 SMTP 设置不完整，请核对后重试。",
  SMTP_AUTH_FAILED: "SMTP 认证失败，请检查用户名和授权码。",
  SMTP_TLS_FAILED: "SMTP 加密连接失败，请检查服务器、端口和加密方式。",
  SMTP_STARTTLS_REQUIRED: "SMTP 服务器未提供 STARTTLS，请核对加密方式和端口。",
  SMTP_PROTOCOL_ERROR: "SMTP 服务器响应异常，请检查服务器、端口和加密方式。",
  SMTP_REJECTED: "SMTP 服务器拒绝了邮件，请检查发件邮箱、收件邮箱和服务商策略。",
  SMTP_TEMPORARY_REJECTION: "SMTP 服务器暂时拒绝请求，请稍后重试。",
  SMTP_CONNECTION_FAILED: "无法连接 SMTP 服务器，请检查服务器、端口和网络。",
  SMTP_TIMEOUT: "等待 SMTP 服务器确认超时，请核对收件箱后再试。",
  INVALID_REQUEST: "请核对填写的 SMTP 信息后重试。",
  VALIDATION_FAILED: "请核对填写的邮箱或 SMTP 设置后重试。",
};

function smtpActions(send: MailRequest) {
  const panel = element<HTMLDetailsElement>("admin-smtp");
  const form = element<HTMLFormElement>("smtp-form");
  const fields = form.querySelector("fieldset")!;
  const test = element("smtp-test");
  const testForm = element<HTMLFormElement>("smtp-test-form");
  const testFields = testForm.querySelector("fieldset")!;
  const to = control(testForm, "to");
  const status = element("smtp-status");
  const testStatus = element("smtp-test-status");
  const retry = element<HTMLButtonElement>("reload-smtp");
  const enabled = control(form, "enabled");
  const from = control(form, "from_address");
  const host = control(form, "host");
  const port = control(form, "port");
  const security = control<HTMLSelectElement>(form, "security");
  const auth = control(form, "auth");
  const username = control(form, "username");
  const password = control(form, "password");
  const clear = control(form, "clear_password");
  let current: SmtpSettings | undefined;

  function settings(): Omit<SmtpSettings, "password_set"> {
    return { enabled: enabled.checked, from_address: from.value.trim(), host: host.value.trim(),
      port: port.valueAsNumber, security: security.value as SmtpSettings["security"], auth: auth.checked,
      username: username.value.trim() };
  }

  function dirty(): boolean {
    return Boolean(password.value || clear.checked) || Object.entries(settings())
      .some(([name, value]) => value !== current?.[name as keyof SmtpSettings]);
  }

  function render(busy: boolean): void {
    form.hidden = test.hidden = !current;
    fields.disabled = busy || !current;
    retry.hidden = Boolean(current) || busy;
    from.required = host.required = enabled.checked;
    password.disabled = clear.checked;
    username.disabled = !auth.checked;
    element("smtp-clear-password").hidden = !current?.password_set;
    element("smtp-password-help").textContent = current?.password_set
      ? "已保存授权码。留空会保留，输入新值可替换。"
      : "尚未设置授权码。启用 SMTP 认证时需要填写。";
    const changed = dirty();
    testFields.disabled = busy || !current?.enabled || changed;
    element("smtp-test-help").textContent = changed ? "请先保存 SMTP 设置。"
      : current?.enabled ? "使用已保存的设置，发往下面指定的邮箱。" : "启用并保存 SMTP 设置后可发送测试邮件。";
  }

  const actions = panelActions(panel, status, render);
  const testActions = panelActions(panel, testStatus, render);

  function apply(settings: SmtpSettings): void {
    current = settings;
    enabled.checked = settings.enabled;
    from.value = settings.from_address;
    host.value = settings.host;
    port.value = String(settings.port);
    security.value = settings.security;
    auth.checked = settings.auth;
    username.value = settings.username;
    password.value = "";
    clear.checked = false;
  }

  function load(): void {
    void actions.run("正在读取 SMTP 设置…", async signal => {
      const result = await send<SmtpSettings>("/admin/smtp", "GET", undefined, undefined, signal);
      signal.throwIfAborted();
      apply(result);
      if (!result.auth || result.username) element<HTMLDetailsElement>("smtp-advanced").open = true;
      return "";
    }, () => "暂时无法读取 SMTP 设置，请重试。");
  }

  form.addEventListener("input", () => {
    if (clear.checked) password.value = "";
    report(testStatus, "");
    render(actions.busy || testActions.busy);
  });
  form.addEventListener("submit", event => {
    event.preventDefault();
    if (!current || actions.busy || testActions.busy) return;
    const next = settings();
    const secret = password.value;
    const clearPassword = clear.checked;
    if (next.enabled && next.auth && !secret && (!current.password_set || clearPassword)) {
      report(status, clearPassword ? "请先关闭邮件发送或 SMTP 认证，再清除授权码。"
        : "启用 SMTP 认证需要授权码。", true);
      (clearPassword ? clear : password).focus();
      return;
    }
    password.value = "";
    report(testStatus, "");
    void actions.run("正在保存 SMTP 设置…", async signal => {
      const result = await send<SmtpSettings>("/admin/smtp", "PUT", {
        ...next, ...(clearPassword ? { password: null } : secret ? { password: secret } : {}),
      }, undefined, signal);
      signal.throwIfAborted();
      apply(result);
      return clearPassword ? "SMTP 设置已保存，授权码已清除。" : "SMTP 设置已保存。";
    }, error => mailError(error, "无法确认 SMTP 设置是否保存，请重新打开设置核对。", smtpErrors)
      + (secret ? "再次保存前，请重新输入授权码。" : ""));
  });

  testForm.addEventListener("submit", event => {
    event.preventDefault();
    if (testFields.disabled || !to.value.trim()) return;
    const address = to.value.trim();
    void testActions.run("正在发送测试邮件…", async signal => {
      await send("/admin/smtp/test", "POST", { to: address }, undefined, signal);
      signal.throwIfAborted();
      to.value = "";
      return "SMTP 服务器已接受测试邮件。请到收件箱或垃圾邮件中查看。";
    }, error => mailError(error, "无法确认 SMTP 服务器是否已接受邮件，请核对收件箱后再试。", smtpErrors));
  });

  function reset(): void {
    panel.open = false;
    current = undefined;
    form.reset();
    testForm.reset();
    element<HTMLDetailsElement>("smtp-advanced").open = false;
    actions.reset();
    testActions.reset();
  }

  retry.onclick = load;
  panel.addEventListener("toggle", () => { if (panel.open) load(); else reset(); });
  return { reset };
}

interface TemplateContent { subject: string; body: string }
interface MailTemplate extends TemplateContent {
  kind: string;
  label: string;
  default_subject: string;
  default_body: string;
  customized: boolean;
  variables: string[];
  samples: Record<string, string>;
}

const variableNames: Record<string, string> = {
  username: "账号名", code: "验证码", days: "续期天数",
  expires_at: "服务截止时间", grace_ends_at: "宽限期截止时间",
};

function templateActions(send: MailRequest) {
  const panel = element<HTMLDetailsElement>("admin-mail-templates");
  const form = element<HTMLFormElement>("mail-template-form");
  const fields = form.querySelector("fieldset")!;
  const kind = element<HTMLSelectElement>("mail-template-kind");
  const subject = control(form, "subject");
  const body = control<HTMLTextAreaElement>(form, "body");
  const variables = element<HTMLDetailsElement>("mail-template-variables");
  const variableButtons = element("mail-variable-buttons");
  const preview = element<HTMLDetailsElement>("mail-template-preview");
  const confirmation = element("restore-mail-confirm");
  const restore = element<HTMLButtonElement>("restore-mail-template");
  const cancel = element<HTMLButtonElement>("cancel-mail-restore");
  const retry = element<HTMLButtonElement>("reload-mail-templates");
  const status = element("mail-template-status");
  const templates = new Map<string, MailTemplate>();
  const drafts = new Map<string, TemplateContent>();
  let lastField: HTMLInputElement | HTMLTextAreaElement = body;

  function render(busy: boolean): void {
    form.hidden = !templates.size;
    fields.disabled = busy;
    retry.hidden = busy || Boolean(templates.size);
    const item = templates.get(kind.value);
    if (!item) return;
    const draft = drafts.get(item.kind);
    const changed = Boolean(draft && (draft.subject !== item.subject || draft.body !== item.body));
    element("mail-template-state").textContent = changed ? "有未保存的修改。" : item.customized
      ? "正在使用自定义模板。" : "正在使用默认模板。";
    restore.disabled = !changed && !item.customized;
    const sample = (token: string, key: string) => Object.hasOwn(item.samples, key) ? item.samples[key] : token;
    element("mail-preview-subject").textContent = subject.value.replace(/\{\{(\w+)\}\}/g, sample);
    const fragment = document.createDocumentFragment();
    let offset = 0;
    for (const match of body.value.matchAll(/\{\{(\w+)\}\}/g)) {
      fragment.append(body.value.slice(offset, match.index));
      const key = match[1];
      const value = sample(match[0], key);
      if (Object.hasOwn(item.samples, key) && ["code", "expires_at", "grace_ends_at"].includes(key)) {
        const emphasis = document.createElement("strong");
        emphasis.className = key === "code" ? "mail-paper-code" : "mail-paper-date";
        emphasis.textContent = value;
        fragment.append(emphasis);
      } else {
        fragment.append(value);
      }
      offset = match.index + match[0].length;
    }
    fragment.append(body.value.slice(offset));
    element("mail-preview-body").replaceChildren(fragment);
  }

  const actions = panelActions(panel, status, render);

  function draftChanged(): void {
    drafts.set(kind.value, { subject: subject.value, body: body.value });
    render(actions.busy);
  }

  function show(item: MailTemplate): void {
    const content = drafts.get(item.kind) ?? item;
    subject.value = content.subject;
    body.value = content.body;
    lastField = body;
    confirmation.hidden = true;
    element("mail-template-code-help").hidden = item.kind !== "verify";
    variables.hidden = !item.variables.length;
    const buttons = item.variables.map(name => {
      const token = "{{" + name + "}}";
      const button = document.createElement("button");
      button.type = "button";
      button.textContent = Object.hasOwn(variableNames, name) ? variableNames[name] : name;
      button.title = token;
      button.onclick = () => {
        lastField.setRangeText(token, lastField.selectionStart ?? lastField.value.length,
          lastField.selectionEnd ?? lastField.value.length, "end");
        lastField.focus();
        draftChanged();
      };
      return button;
    });
    variableButtons.replaceChildren(...buttons);
    render(actions.busy);
  }

  function load(): void {
    void actions.run("正在读取邮件模板…", async signal => {
      const { items } = await send<{ items: MailTemplate[] }>("/admin/mail-templates", "GET", undefined, undefined, signal);
      signal.throwIfAborted();
      if (!items.length) throw new Error("Missing mail templates");
      for (const item of items) templates.set(item.kind, item);
      kind.replaceChildren(...items.map(item => new Option(item.label, item.kind)));
      show(items[0]);
      return "";
    }, () => "暂时无法读取邮件模板，请重试。");
  }

  function write(method: "PUT" | "DELETE", data?: TemplateContent): void {
    const selected = kind.value;
    if (!templates.has(selected)) return;
    void actions.run(method === "PUT" ? "正在保存邮件模板…" : "正在恢复默认模板…", async signal => {
      const item = await send<MailTemplate>("/admin/mail-templates/" + encodeURIComponent(selected),
        method, data, undefined, signal);
      signal.throwIfAborted();
      templates.set(item.kind, item);
      drafts.delete(item.kind);
      show(item);
      return method === "PUT" ? "邮件模板已保存。" : "已恢复默认模板。";
    }, error => {
      if (error instanceof ApiError && (error.status === 400 || error.status === 422)) {
        return selected === "verify" ? "请检查标题和正文，使用列表中的变量，并在正文保留验证码。"
          : "请检查标题和正文，变量须从列表选取。";
      }
      return mailError(error, "暂时无法确认模板更新，请重试。");
    }).then(done => {
      if (done && method === "DELETE" && panel.open) status.focus();
    });
  }

  for (const input of [subject, body]) {
    input.addEventListener("focus", () => { lastField = input; });
    input.addEventListener("input", draftChanged);
  }
  kind.onchange = () => {
    const item = templates.get(kind.value);
    if (!item) return;
    report(status, "");
    show(item);
  };
  form.addEventListener("submit", event => {
    event.preventDefault();
    write("PUT", { subject: subject.value, body: body.value });
  });
  restore.onclick = () => { confirmation.hidden = false; cancel.focus(); };
  cancel.onclick = () => { confirmation.hidden = true; restore.focus(); };
  element("confirm-mail-restore").onclick = () => write("DELETE");
  retry.onclick = load;
  panel.addEventListener("toggle", () => { if (panel.open && !templates.size) load(); });

  return {
    reset() {
      panel.open = false;
      templates.clear();
      drafts.clear();
      kind.replaceChildren();
      form.reset();
      variables.open = preview.open = false;
      confirmation.hidden = true;
      variableButtons.replaceChildren();
      element("mail-preview-subject").textContent = element("mail-preview-body").textContent = "";
      actions.reset();
    },
  };
}

export function adminMailActions(send: MailRequest) {
  const smtp = smtpActions(send);
  const templates = templateActions(send);
  const reset = () => { smtp.reset(); templates.reset(); };
  window.addEventListener("pagehide", reset);
  return { reset };
}

interface ReaderEmail {
  email: string | null;
  pending_email: string | null;
  enabled: boolean;
  delivery_available: boolean;
}

export function readerEmailActions(send: MailRequest) {
  const panel = element<HTMLDetailsElement>("reader-email");
  const content = element("reader-email-content");
  const state = element("reader-email-state");
  const status = element("reader-email-status");
  const bind = element<HTMLFormElement>("reader-email-bind");
  const bindFields = bind.querySelector("fieldset")!;
  const address = control(bind, "email");
  const verification = element("reader-email-verification");
  const verificationHeading = element("reader-email-verify-heading");
  const verify = element<HTMLFormElement>("reader-email-verify");
  const verifyFields = verify.querySelector("fieldset")!;
  const code = control(verify, "code");
  const resend = element<HTMLButtonElement>("reader-email-resend");
  const toggle = element<HTMLButtonElement>("reader-email-toggle");
  const remove = element<HTMLButtonElement>("reader-email-remove");
  const confirmation = element("reader-email-remove-confirm");
  const confirm = element<HTMLButtonElement>("reader-email-confirm-remove");
  const cancel = element<HTMLButtonElement>("reader-email-cancel-remove");
  const reload = element<HTMLButtonElement>("reload-reader-email");
  let current: ReaderEmail | undefined;

  function render(busy: boolean): void {
    content.hidden = !current;
    reload.hidden = busy || Boolean(current?.delivery_available);
    reload.textContent = current ? "刷新发送状态" : "重试读取邮箱状态";
    element("reader-current-email").textContent = current?.email ?? "未绑定";
    element("reader-pending-email").textContent = current?.pending_email ?? "";
    element("reader-pending-email-row").hidden = !current?.pending_email;
    element("reader-email-notifications-row").hidden = !current?.email;
    element("reader-email-notifications").textContent = current?.enabled ? "接收中" : "已停收";
    element("reader-email-availability").hidden = current?.delivery_available !== false;
    element("reader-email-label").textContent = current?.email || current?.pending_email ? "新邮箱地址" : "邮箱地址";
    bindFields.disabled = resend.disabled = busy || !current?.delivery_available;
    verifyFields.disabled = busy || !current?.pending_email;
    verification.hidden = !current?.pending_email;
    element("reader-email-actions").hidden = !current?.email && !current?.pending_email;
    toggle.hidden = !current?.email;
    toggle.textContent = current?.enabled ? "停收邮件通知" : "恢复邮件通知";
    toggle.disabled = remove.disabled = confirm.disabled = cancel.disabled = busy;
    remove.textContent = current?.email ? "移除邮箱" : "取消待验证邮箱";
  }

  const actions = panelActions(panel, status, render);

  async function get(signal: AbortSignal): Promise<ReaderEmail> {
    const result = await send<ReaderEmail>("/me/email", "GET", undefined, undefined, signal);
    signal.throwIfAborted();
    return result;
  }

  async function update(signal: AbortSignal, email: string | null, enabled: boolean): Promise<ReaderEmail> {
    const result = await send<ReaderEmail>("/me/email", "PUT", { email, enabled }, undefined, signal);
    signal.throwIfAborted();
    return result;
  }

  function load(): void {
    void actions.run("正在读取邮箱状态…", async signal => {
      current = await get(signal);
      return "";
    }, () => "暂时无法读取邮箱状态，请重试。");
  }

  function focus(target: HTMLElement): void {
    if (panel.open && target.getClientRects().length) target.focus();
  }

  function sendError(error: unknown): string {
    if (error instanceof ApiError && error.status === 429) {
      return error.retryAfter ? `请在 ${error.retryAfter} 秒后再申请验证码。` : "申请验证码过于频繁，请稍后重试。";
    }
    return mailError(error, "暂时无法确认验证码发送请求，请先查看邮箱，稍后可重试。", {
      VALIDATION_FAILED: "请核对邮箱地址。",
      SMTP_DISABLED: "书库暂无法发送邮件，请稍后刷新发送状态。",
    });
  }

  bind.addEventListener("submit", event => {
    event.preventDefault();
    if (!current || bindFields.disabled) return;
    const value = address.value.trim();
    const at = value.lastIndexOf("@") + 1;
    const next = value.slice(0, at) + value.slice(at).toLowerCase();
    if (next === current.pending_email) {
      report(status, "此邮箱已在等待验证。如需新验证码，请选择重发验证码。");
      focus(verificationHeading);
      return;
    }
    if (next === current.email) {
      report(status, "此邮箱已经验证，请填写其他邮箱地址。", true);
      focus(address);
      return;
    }
    const enabled = current.email || current.pending_email ? current.enabled : true;
    void actions.run("正在申请发送验证码…", async signal => {
      current = await update(signal, next, enabled);
      address.value = code.value = "";
      code.removeAttribute("aria-invalid");
      return current.delivery_available ? "已申请发送验证码，请查收邮件。"
        : "待验证邮箱已保存。书库恢复发送后，可重发验证码。";
    }, sendError).then(done => { if (done) focus(verificationHeading); });
  });

  resend.onclick = () => {
    if (resend.disabled) return;
    void actions.run("正在申请新的验证码…", async signal => {
      try {
        await send("/me/email/resend", "POST", undefined, undefined, signal);
      } catch (error) {
        if (error instanceof ApiError && error.status === 409) {
          current = await get(signal);
          code.value = "";
          code.removeAttribute("aria-invalid");
          return current.pending_email ? "待验证邮箱已更新，请核对后重试。" : "当前没有待验证的邮箱。";
        }
        throw error;
      }
      signal.throwIfAborted();
      code.value = "";
      code.removeAttribute("aria-invalid");
      return "已申请发送新验证码，请使用最新收到的验证码。";
    }, sendError).then(done => { if (done) focus(current?.pending_email ? code : state); });
  };

  code.addEventListener("input", () => code.removeAttribute("aria-invalid"));
  verify.addEventListener("submit", event => {
    event.preventDefault();
    if (verifyFields.disabled) return;
    const value = code.value;
    code.value = "";
    let invalid = false;
    void actions.run("正在验证邮箱…", async signal => {
      await send("/me/email/verify", "POST", { code: value }, undefined, signal);
      signal.throwIfAborted();
      current = undefined;
      try {
        current = await get(signal);
        return "邮箱已验证。";
      } catch {
        signal.throwIfAborted();
        return "邮箱已验证。请重新读取邮箱状态。";
      }
    }, error => {
      invalid = error instanceof ApiError && error.code === "EMAIL_VERIFICATION_INVALID";
      return invalid ? "验证码错误、过期或已失效。请核对验证码，或申请新的验证码。"
        : mailError(error, "暂时无法确认验证结果，请重新打开邮箱设置核对。");
    }).then(done => {
      if (done) focus(current ? state : reload);
      if (invalid) {
        code.setAttribute("aria-invalid", "true");
        focus(code);
      }
    });
  });

  toggle.onclick = () => {
    if (!current?.email) return;
    // Reusing the pending address updates the preference without clearing its challenge.
    const email = current.pending_email ?? current.email;
    const enabled = !current.enabled;
    void actions.run("正在保存邮件通知设置…", async signal => {
      current = await update(signal, email, enabled);
      return current.enabled ? "已恢复接收邮件通知。" : "已停收邮件通知，邮箱仍保留。";
    }, error => mailError(error, "暂时无法确认邮件通知设置是否保存，请重新打开邮箱设置核对。"));
  };

  remove.onclick = () => { confirmation.hidden = false; focus(cancel); };
  cancel.onclick = () => { confirmation.hidden = true; focus(remove); };
  confirm.onclick = () => {
    void actions.run("正在移除邮箱…", async signal => {
      current = await update(signal, null, false);
      confirmation.hidden = true;
      address.value = code.value = "";
      code.removeAttribute("aria-invalid");
      return "邮箱已移除。";
    }, error => mailError(error, "暂时无法确认邮箱是否移除，请重新打开邮箱设置核对。"))
      .then(done => { if (done) focus(state); });
  };

  function reset(): void {
    panel.open = false;
    current = undefined;
    confirmation.hidden = true;
    bind.reset();
    verify.reset();
    code.removeAttribute("aria-invalid");
    actions.reset();
  }

  reload.onclick = load;
  panel.addEventListener("toggle", () => {
    if (panel.open) load();
    else reset();
  });
  window.addEventListener("pagehide", reset);
  return { reset };
}
