import { ApiError, request, type Page } from "./api.js";
import { adminMailActions } from "./mail.js";
import { adminMembershipActions, type MembershipTerm, termLabel } from "./membership.js";

function element<T extends HTMLElement = HTMLElement>(id: string): T {
  return document.getElementById(id) as T;
}

function form(id: string): HTMLFormElement {
  return element<HTMLFormElement>(id);
}

function select(parent: HTMLFormElement, name: string): HTMLSelectElement {
  return parent.elements.namedItem(name) as HTMLSelectElement;
}

function button(label: string, operation: () => void): HTMLButtonElement {
  const node = document.createElement("button");
  node.type = "button";
  node.textContent = label;
  node.addEventListener("click", operation);
  return node;
}

let accountGeneration = 0;

type AccountRequest = <T>(path: string, method?: string, data?: object, key?: string, signal?: AbortSignal) => Promise<T>;
interface Library { library_id: string; name: string }
interface ExportStatus { state: string; export_id?: string; page_number?: number; has_more?: boolean }

const quotaNames: Record<string, string> = {
  devices: "设备数，请撤销旧设备后重试", active_playback: "活跃播放，请结束其他播放后重试",
  active_downloads: "同时下载，请等待下载完成或租约到期", sync_batch: "同步批次，请缩小批次后重试",
  export_queue: "导出队列已满，请稍后重试",
  admin_batch: "管理批次超出上限，请缩小本次选择",
  batch_previews: "预览次数已达上限，请等待旧预览到期",
  batch_queue: "批量任务队列已满，请等待任务完成或取消不用的任务",
  scan_queue: "扫描队列已满，请等待任务完成，或检查非关键队列是否暂停",
  transcode_queue: "当前转换队列已满，请稍后重试",
  notification_queue: "外发通知队列已满，请等待积压减轻后再试",
  authentication_rate: "认证频率过高，请稍后重试",
};

export function describeError(error: unknown): string {
  if (!(error instanceof ApiError)) return "连接失败，请稍后重试";
  return quotaNames[error.reason] || error.message;
}

function action(target: HTMLElement, parent: HTMLElement, run: () => Promise<string>): void {
  if (parent.getAttribute("aria-busy") === "true") return;
  const generation = accountGeneration;
  parent.setAttribute("aria-busy", "true");
  target.dataset.error = "false";
  target.textContent = "正在处理…";
  void run().then(message => { if (accountGeneration === generation || parent.id === "password-form") target.textContent = message; }, error => {
    if (accountGeneration === generation) {
      target.dataset.error = "true";
      target.textContent = describeError(error);
    }
  }).finally(() => parent.removeAttribute("aria-busy"));
}

function submit(id: string, status: HTMLElement, execute: (data: FormData) => Promise<string>): void {
  const node = form(id);
  node.addEventListener("submit", event => {
    event.preventDefault();
    const data = new FormData(node);
    node.querySelectorAll<HTMLInputElement>('input[type="password"]').forEach(input => { input.value = ""; });
    action(status, node, () => execute(data));
  });
}

function on(id: string, status: HTMLElement, execute: () => Promise<string>): void {
  const control = element(id);
  control.addEventListener("click", () => action(status, control, execute));
}

interface Site {
  version: number;
  name: string;
  announcement: string;
  help: string;
  contact: string;
  registration: "open" | "invite" | "closed";
  maintenance: boolean;
  web_playback: false;
}

type RegistrationMode = Site["registration"] | "maintenance" | "unavailable";
type RegistrationSession = "unknown" | "guest" | "account" | "renewal";

interface Preferences { theme: "system" | "light" | "dark"; font_size: number }
interface Profile {
  username: string;
  administrator: boolean;
  can_scan: boolean;
  can_operate: boolean;
  preferences: Preferences;
  closure_requested_at: string | null;
  closure_decided_at: string | null;
}
interface Grant {
  library_id: string;
  can_read: boolean;
  can_play: boolean | null;
  can_download: boolean;
  download_group_member: boolean;
  can_edit: boolean | null;
  can_manage: boolean;
  can_publish: boolean | null;
}
interface Member extends Partial<MembershipTerm> {
  user_id: string;
  username: string;
  administrator: boolean;
  disabled_at: string | null;
  closure_requested_at: string | null;
  closure_decided_at: string | null;
  devices: number;
  active_playback: number;
  active_downloads: number;
  grants: Grant[];
}
interface IssuedInvite {
  code: string;
  expires_at: string;
  membership_days?: number | null;
}
interface Invite {
  invite_id: string;
  status?: InviteStatus;
  library_id: string | null;
  can_download: boolean;
  expires_at: string;
  membership_days?: number | null;
  created_by: string;
  uses: number;
  max_uses: number;
  revoked_at: string | null;
}
type InviteStatus = "active" | "expired" | "exhausted" | "revoked";
interface Redemption { user_id: string; username: string | null; redeemed_at: string }
interface Audit { event_id: number; action: string; occurred_at: string; subject: string | null; actor: string | null; details: Record<string, unknown> }

type RuleValue = number | string | boolean | null;
const rights = ["read", "play", "edit", "manage", "publish"] as const;
const formatTime = (iso: string) => new Date(iso).toLocaleString();

export async function showSite(signal?: AbortSignal): Promise<RegistrationMode> {
  const site = await request<Site>("/site", "GET", undefined, undefined, signal);
  signal?.throwIfAborted();
  const brand = element("site-name").textContent;
  document.title = site.name && site.name !== brand ? `${site.name} · ${brand}` : brand;
  document.documentElement.dataset.webPlayback = site.web_playback === false ? "disabled" : "unconfirmed";
  for (const key of ["announcement", "help", "contact"] as const) {
    const node = element(`site-${key}`);
    const value = site[key];
    node.textContent = value;
    if (key !== "announcement" && /^(https:\/\/|mailto:)/i.test(value)) {
      const link = document.createElement("a");
      link.href = value;
      link.rel = "noopener noreferrer";
      link.textContent = key === "help" ? "帮助" : "联系站点";
      node.replaceChildren(link);
    }
    node.hidden = !value;
  }
  element("site-support").hidden = !site.help && !site.contact;
  element("site-maintenance").hidden = !site.maintenance;
  return site.maintenance ? "maintenance" : site.registration;
}

const registrationSummary: Partial<Record<RegistrationMode, string>> = {
  closed: "书库暂未开放注册。",
  maintenance: "维护期间暂停注册。",
  unavailable: "暂时无法读取注册状态，请刷新页面后重试。",
};

function registrationError(error: unknown, usedInvite: boolean, usedEmail: boolean): string {
  if (!(error instanceof ApiError)) return "暂时无法确认注册结果。请先尝试登录，或重新提交。";
  if (error.status === 401 || error.status === 409) {
    return usedInvite
      ? "无法创建账号。邀请码可能无效、已过期或已用完。请核对邀请码和账号名，再输入密码重试。"
      : "无法创建账号。请核对注册信息后重试，或联系书库管理员。";
  }
  if (error.status === 403) return "注册规则可能已更新，请核对后重试。";
  if (error.status === 400 || error.status === 422) {
    return usedEmail ? "请核对账号名、密码和邮箱后重试。" : "请核对账号名和密码后重试。";
  }
  if (error.status === 429) return "提交次数过多，请稍后重试。";
  return "暂时无法确认注册结果。请先尝试登录，或重新提交。";
}

function validRegistrationField(value: string, min: number, max: number): boolean {
  // Match the service's Unicode character counts instead of counting UTF-16 code units.
  const size = [...value].length;
  return size >= min && size <= max && !/[\0\r\n]/.test(value);
}

export function registrationActions(
  reviewPreview: boolean,
  joined: (username: string, hasEmail: boolean) => void,
  signedInInvite: () => void,
) {
  const loginPanel = element("login-panel");
  const entry = element("registration-entry");
  const summary = element("registration-summary");
  const openButton = element<HTMLButtonElement>("open-registration");
  const panel = element("registration-panel");
  const heading = element("registration-heading");
  const joinForm = form("join-form");
  const fields = joinForm.querySelector("fieldset")!;
  const submitButton = joinForm.querySelector("button")!;
  const invite = element<HTMLInputElement>("registration-invite");
  const username = element<HTMLInputElement>("registration-username");
  const password = element<HTMLInputElement>("registration-password");
  const email = element<HTMLInputElement>("registration-email");
  const status = element("registration-status");
  let mode: RegistrationMode | undefined;
  let session: RegistrationSession = "unknown";
  let submission: AbortController | undefined;

  function report(message: string, error = false): void {
    status.dataset.error = String(error);
    status.textContent = message;
  }

  function busy(value: boolean): void {
    fields.disabled = submitButton.disabled = value;
    if (value) joinForm.setAttribute("aria-busy", "true");
    else joinForm.removeAttribute("aria-busy");
  }

  function clearForm(): void {
    submission?.abort();
    submission = undefined;
    busy(false);
    joinForm.reset();
    for (const input of [invite, username, password, email]) input.removeAttribute("aria-invalid");
    report("");
  }

  function clearRegistrationHistory(): void {
    if (!history.state?.guestRegistration) return;
    const { guestRegistration, ...state } = history.state;
    history.replaceState(Object.keys(state).length ? state : null, "");
  }

  function sync(): void {
    const allowed = !reviewPreview && session === "guest" && (mode === "open" || mode === "invite");
    const code = reviewPreview || session === "account" || (session === "guest" && mode) ? takeInviteLink() : undefined;
    if (session === "account" && code !== undefined && !reviewPreview) signedInInvite();
    if (allowed && code !== undefined) {
      // The secret entry is already scrubbed. Mark this same history entry for the form.
      history.replaceState({ ...history.state, guestRegistration: true }, "");
    }

    entry.hidden = reviewPreview || session !== "guest" || !mode;
    summary.textContent = mode ? registrationSummary[mode] ?? "" : "";
    summary.hidden = !summary.textContent;
    openButton.hidden = !allowed;
    openButton.textContent = mode === "invite" ? "使用邀请码注册" : "创建账号";

    const wasOpen = !panel.hidden;
    const open = allowed && history.state?.guestRegistration === true;
    panel.hidden = !open;
    loginPanel.hidden = open || session === "renewal";
    if (!open) {
      if (wasOpen) clearForm();
      if (reviewPreview || session === "account" || (session === "guest" && mode && !allowed)) clearRegistrationHistory();
      return;
    }

    heading.textContent = mode === "invite" ? "邀请注册" : "创建账号";
    invite.required = mode === "invite";
    element("registration-invite-label").textContent = invite.required ? "邀请码" : "邀请码（选填）";
    if (code !== undefined) {
      clearForm();
      invite.value = code;
      if (code) {
        report("邀请码已填入，请设置账号名和密码。");
        username.focus();
      } else {
        report("邀请链接格式有误，请手动输入邀请码。", true);
        invite.focus();
      }
    } else if (!wasOpen) {
      (invite.required ? invite : heading).focus();
    }
  }

  function returnToLogin(): void {
    clearRegistrationHistory();
    sync();
    element("login-heading").focus();
  }

  function setMode(next: RegistrationMode): void {
    mode = next;
    const wasOpen = !panel.hidden;
    sync();
    if (wasOpen && panel.hidden && session === "guest") element("login-heading").focus();
  }

  openButton.addEventListener("click", () => {
    if (openButton.hidden || !panel.hidden) return;
    history.pushState({ ...history.state, guestRegistration: true }, "");
    sync();
  });
  element("return-to-login").addEventListener("click", returnToLogin);
  element("guest-login-link").addEventListener("click", event => {
    if (panel.hidden || event.metaKey || event.ctrlKey || event.shiftKey || event.altKey) return;
    event.preventDefault();
    returnToLogin();
  });
  window.addEventListener("audiobook-invite-link", sync);
  window.addEventListener("pageshow", sync);
  window.addEventListener("popstate", () => {
    const wasOpen = !panel.hidden;
    sync();
    if (wasOpen && panel.hidden && !openButton.hidden && !location.hash) openButton.focus();
  });
  window.addEventListener("pagehide", clearForm);
  joinForm.addEventListener("input", event => {
    if (event.target instanceof HTMLInputElement) event.target.removeAttribute("aria-invalid");
  });

  function invalid(input: HTMLInputElement, message: string): void {
    report(message, true);
    input.setAttribute("aria-invalid", "true");
    input.focus();
  }

  async function submitRegistration(): Promise<void> {
    if (panel.hidden || submission) return;
    const code = invite.value.trim();
    const name = username.value;
    const secret = password.value;
    const address = email.value.trim();
    if ((invite.required || code) && !inviteCodeFormat.test(code)) {
      return invalid(invite, code ? "请输入完整的 43 位邀请码。" : "请输入邀请码。");
    }
    if (!validRegistrationField(name, 1, 128)) return invalid(username, "请输入 1 至 128 个字符的账号名。");
    if (!validRegistrationField(secret, 12, 1024)) return invalid(password, "密码须包含 12 至 1024 个字符。");
    if (!email.validity.valid) return invalid(email, "请输入有效的邮箱地址，或留空。");

    const run = new AbortController();
    submission = run;
    const { signal } = run;
    password.value = "";
    busy(true);
    report("正在创建账号…");
    try {
      await request("/auth/join", "POST", { username: name, password: secret,
        ...(code ? { invite: code } : {}), ...(address ? { email: address } : {}) }, undefined, signal);
      if (signal.aborted) return;
      clearRegistrationHistory();
      sync();
      joined(name, Boolean(address));
    } catch (error) {
      if (signal.aborted) return;
      if (error instanceof ApiError && error.code === "SITE_MAINTENANCE") {
        element("site-maintenance").hidden = false;
        setMode("maintenance");
        return;
      }
      if (error instanceof ApiError && error.status === 403) {
        const latest = await showSite(signal).catch(() => undefined);
        if (signal.aborted) return;
        if (latest) setMode(latest);
        if (signal.aborted) return;
      }
      busy(false);
      report(registrationError(error, Boolean(code), Boolean(address)), true);
      if (document.activeElement === document.body) password.focus();
    } finally {
      if (submission === run) {
        submission = undefined;
        busy(false);
      }
    }
  }

  joinForm.addEventListener("submit", event => {
    event.preventDefault();
    void submitRegistration();
  });

  return {
    setMode,
    setSession(next: RegistrationSession) {
      session = next;
      sync();
    },
  };
}

function applyPreferences(value: Preferences): void {
  document.documentElement.dataset.theme = value.theme;
  document.documentElement.style.fontSize = `${value.font_size}%`;
}

function list(target: string, values: string[], empty: string, append = false): void {
  const node = element(target);
  if (!append) node.replaceChildren();
  for (const value of !append && values.length === 0 ? [empty] : values) {
    const row = document.createElement("li");
    row.textContent = value;
    node.append(row);
  }
}

let resetAdminState: (() => void) | undefined;
let issuanceView = 0;

export function clearIssuedInvites(): void {
  issuanceView++;
  element("invite-codes").replaceChildren();
  element("invite-issued").hidden = true;
  element("invite-issue-status").replaceChildren();
}

function resetAdminTools(): void {
  resetAdminState?.();
  clearIssuedInvites();
  const tools = element<HTMLDetailsElement>("admin-tools");
  tools.hidden = true;
  element("admin-shortcuts").hidden = true;
  element("open-plugins").hidden = true;
  tools.open = false;
  tools.querySelectorAll("details").forEach(panel => { panel.open = false; });
  tools.querySelectorAll("[aria-busy]").forEach(node => node.removeAttribute("aria-busy"));
  tools.removeAttribute("aria-busy");
  for (const id of ["issued-reset", "admin-status", "invite-stats", "invite-scope", "invite-list-status", "invite-list",
    "admin-user-status", "admin-users", "audit-events", "grant-result", "registration-result", "download-group-result"]) {
    element(id).replaceChildren();
  }
  for (const id of ["invite-form", "account-search-form", "grant-form", "download-group-form", "registration-form", "rules-form"]) {
    form(id).reset();
    form(id).querySelectorAll<HTMLSelectElement>("select[name=library_id], select[name=user_id], select[name=default_library]")
      .forEach(menu => menu.replaceChildren());
  }
  for (const id of ["invite-form", "registration-form"]) {
    form(id).querySelector("select")!.disabled = true;
    form(id).querySelector("button")!.disabled = true;
  }
  (form("download-group-form").elements.namedItem("enabled") as HTMLInputElement).disabled = true;
  form("download-group-form").querySelector("button")!.disabled = true;
  element("download-group-status").textContent = "请选择账号和书库";
  element("invite-registration").textContent = "正在读取注册模式…";
  element<HTMLSelectElement>("invite-filter").value = "";
  element<HTMLInputElement>("audit-action").value = "";
  element<HTMLInputElement>("audit-object").value = "";
  for (const id of ["more-invites", "more-users", "more-audit", "clear-account-search", "open-registration-settings",
    "more-download-group-users", "more-admin-libraries"]) element(id).hidden = true;
  for (const id of ["more-invites", "more-users"]) element<HTMLButtonElement>(id).disabled = false;
}

function loseAdminTools(): void {
  resetAdminTools();
  window.dispatchEvent(new Event("audiobook-admin-access-lost"));
}

export function resetAccountTools(): void {
  accountGeneration++;
  resetAdminTools();
  for (const id of ["enrollment-result", "security-events", "feedback-list", "export-state", "personal-account",
    "account-menu-name", "signed-out-status", "notification-list"]) element(id).replaceChildren();
  document.querySelectorAll<HTMLDetailsElement>("#personal-view details, #signed-out-tools details, #scan-section")
    .forEach(panel => { panel.open = false; });
  for (const id of ["password-form", "preferences-form", "feedback-form"]) form(id).reset();
  element<HTMLAnchorElement>("export-link").removeAttribute("href");
  element("open-operations").hidden = true;
  element("reader-email").hidden = true;
  element("scan-section").hidden = true;
  element("close-account").hidden = true;
  element("export-link").hidden = true;
  element("export-next").hidden = true;
  element("account-menu-name").hidden = true;
  element("more-feedback").hidden = true;
  element("more-notifications").hidden = true;
  applyPreferences({ theme: "system", font_size: 100 });
}

export async function showProfile(authenticated: AccountRequest): Promise<void> {
  const generation = accountGeneration;
  const profile = await authenticated<Profile>("/me");
  if (generation !== accountGeneration) return;
  element("personal-account").textContent = profile.username;
  const accountName = element("account-menu-name");
  accountName.textContent = profile.username;
  accountName.hidden = false;
  element("scan-section").hidden = !profile.can_scan;
  if (!profile.administrator && !element("admin-tools").hidden) loseAdminTools();
  element("admin-tools").hidden = !profile.administrator;
  element("admin-shortcuts").hidden = !profile.administrator;
  element("open-plugins").hidden = !profile.administrator;
  element("open-operations").hidden = !profile.can_operate && !profile.administrator;
  element("reader-email").hidden = profile.administrator;
  element<HTMLButtonElement>("close-account").hidden = profile.administrator;
  element("closure-state").textContent = profile.closure_requested_at
    ? profile.closure_decided_at ? "上次注销申请已处理，账号仍可使用" : "注销申请待管理员处理"
    : "暂无注销申请";
  applyPreferences(profile.preferences);
  const fields = form("preferences-form").elements;
  (fields.namedItem("theme") as HTMLSelectElement).value = profile.preferences.theme;
  (fields.namedItem("font_size") as HTMLInputElement).value = String(profile.preferences.font_size);
}

export function accountActions(authenticated: AccountRequest, loggedOut: () => void, reloadDevices: () => Promise<void>,
    siteChanged: (mode: RegistrationMode) => void) {
  const status = element("status");
  const signedOutStatus = element("signed-out-status");
  const mail = adminActions(authenticated, siteChanged);
  let exportId: string | undefined;

  submit("recover-form", signedOutStatus, async data => {
    await request("/auth/recover", "POST", Object.fromEntries(["username", "password", "code"].map(key => [key, data.get(key)])));
    return "密码已重设，请重新登录";
  });
  submit("enroll-form", signedOutStatus, async data => {
    type Enrollment = { seed: string; recovery_codes: string[] };
    element("enrollment-result").replaceChildren();
    const result = await request<Enrollment>("/auth/enroll", "POST",
      Object.fromEntries(["username", "password", "code"].map(key => [key, data.get(key)])));
    element("enrollment-result").textContent = `验证器密钥（SHA-1，6 位，30 秒）\n${result.seed}\n一次性恢复码\n${result.recovery_codes.join("\n")}`;
    return "请把密钥添加到验证器，并安全保存恢复码";
  });
  submit("password-form", status, async data => {
    await authenticated("/me/password", "POST", { current_password: data.get("current_password"), new_password: data.get("new_password") });
    loggedOut();
    return "密码已更新，请重新登录";
  });
  on("logout-others", status, async () => {
    await authenticated("/me/logout-others", "POST");
    await reloadDevices();
    return "其他设备已撤销";
  });
  submit("preferences-form", status, async data => {
    applyPreferences(await authenticated<Preferences>("/me/preferences", "PUT",
      { theme: data.get("theme"), font_size: Number(data.get("font_size")) }));
    return "偏好已保存";
  });
  on("close-account", status, async () => {
    await authenticated("/me/closure", "POST");
    await showProfile(authenticated);
    return "注销申请已提交";
  });
  async function exportState(): Promise<string> {
    const reply = await authenticated<ExportStatus>("/me/export");
    const link = element<HTMLAnchorElement>("export-link");
    exportId = reply.export_id;
    link.hidden = reply.state !== "ready";
    link.href = reply.state === "ready" ? `/api/v1/me/export/${exportId}` : "#";
    element("export-next").hidden = reply.state !== "ready" || !reply.has_more;
    return ({ none: "暂无导出请求", queued: "导出排队中，可以稍后查询",
      ready: `第 ${reply.page_number ?? 1} 卷已完成${reply.has_more ? "，保存本卷后可生成下一卷" : ""}`,
      failed: "一条记录超过导出上限" })[reply.state] ?? "导出状态未知";
  }
  on("export-request", element("export-state"), async () => {
    await authenticated("/me/export", "POST");
    return exportState();
  });
  on("export-refresh", element("export-state"), exportState);
  on("export-next", element("export-state"), async () => {
    if (!exportId) return "请选择要继续的导出";
    await authenticated(`/me/export/${exportId}/next`, "POST");
    return exportState();
  });
  const exportLink = element<HTMLAnchorElement>("export-link");
  exportLink.addEventListener("click", event => {
    event.preventDefault();
    if (!exportId) return;
    const path = `/me/export/${exportId}`;
    action(element("export-state"), exportLink, async () => {
      await authenticated(path, "HEAD");
      const download = document.createElement("a");
      download.href = `/api/v1${path}`;
      download.download = "";
      download.click();
      return "已开始下载本卷";
    });
  });
  on("load-events", status, async () => {
    const rows = await authenticated<Audit[]>("/me/security-events");
    list("security-events", rows.map(row => `${formatTime(row.occurred_at)} · ${row.action}`), "暂无安全事件");
    return "已读取安全事件";
  });
  return mail;
}

const registrationModes: Record<Site["registration"], string> = {
  closed: "关闭注册",
  invite: "仅限邀请",
  open: "开放注册",
};
const inviteStates: Record<InviteStatus, string> = {
  active: "可领取", expired: "已过期", exhausted: "已用完", revoked: "已撤销",
};
const noLibrary = "-";
const pageSize = 50;

function adminActions(authenticated: AccountRequest, siteChanged: (mode: RegistrationMode) => void) {
  const adminTools = element<HTMLDetailsElement>("admin-tools");
  const invitePanel = element<HTMLDetailsElement>("admin-invites");
  const accountPanel = element<HTMLDetailsElement>("admin-access");
  const rulesPanel = element<HTMLDetailsElement>("admin-rules");
  const pointsPanel = element<HTMLDetailsElement>("admin-points-policy");
  const adminStatus = element("admin-status");
  const inviteForm = form("invite-form");
  const inviteLibrary = select(inviteForm, "library_id");
  const inviteTerm = select(inviteForm, "membership_term");
  const inviteDays = element("invite-membership-days");
  const inviteDaysInput = inviteDays.querySelector("input")!;
  const issueStatus = element("invite-issue-status");
  const inviteFilter = element<HTMLSelectElement>("invite-filter");
  const inviteList = element("invite-list");
  const inviteListStatus = element("invite-list-status");
  const moreInvites = element<HTMLButtonElement>("more-invites");
  const grantForm = form("grant-form");
  const downloadGroupForm = form("download-group-form");
  const registrationForm = form("registration-form");
  const registration = select(registrationForm, "registration");
  const ruleForm = form("rules-form");
  const accountSearch = form("account-search-form");
  const accountQuery = accountSearch.elements.namedItem("q") as HTMLInputElement;
  const accountStatus = element("admin-user-status");
  const userList = element("admin-users");
  const moreUsers = element<HTMLButtonElement>("more-users");
  const groupStatus = element("download-group-status");
  const groupInput = downloadGroupForm.elements.namedItem("enabled") as HTMLInputElement;
  const groupSubmit = downloadGroupForm.querySelector("button")!;

  let session = new AbortController();
  const busy = new WeakMap<HTMLElement, AbortSignal>();
  const libraries = new Map<string, string>();
  const inviteLibraryNames = new Map<string, string>();
  let libraryCursor: string | null = null;
  let libraryLoad = 0;
  let rulesLoad = 0;
  let rulesVersion = 0;
  let currentRegistration: Site["registration"] | undefined;
  let members: Member[] = [];
  const selectedMembers = new Map<HTMLFormElement, Member>();
  let userAfter: string | undefined;
  let userLoad = 0;
  let searchLoad = 0;
  let searchQuery = "";
  let searchAfter: string | undefined;
  let inviteAfter: string | undefined;
  let inviteLoad = 0;
  let auditBefore: number | undefined;
  let auditFilter = new URLSearchParams();

  const membership = adminMembershipActions(adminRequest);
  const mail = adminMailActions(adminRequest);

  function showInviteTerm(): void {
    inviteDays.hidden = inviteDaysInput.disabled = inviteTerm.value !== "limited";
  }
  inviteTerm.addEventListener("change", showInviteTerm);

  resetAdminState = () => {
    session.abort();
    session = new AbortController();
    libraries.clear();
    inviteLibraryNames.clear();
    libraryCursor = null;
    libraryLoad++;
    rulesLoad++;
    rulesVersion = 0;
    currentRegistration = undefined;
    members = [];
    selectedMembers.clear();
    userAfter = searchAfter = inviteAfter = undefined;
    userLoad++;
    searchLoad++;
    inviteLoad++;
    searchQuery = "";
    auditBefore = undefined;
    auditFilter = new URLSearchParams();
    membership.reset();
    mail.reset();
    inviteDays.hidden = inviteDaysInput.disabled = true;
  };

  function message(node: HTMLElement, value = "", error = false): void {
    node.dataset.error = String(error);
    node.textContent = value;
  }

  async function adminRequest<T>(path: string, method = "GET", data?: object, key?: string,
      operation?: AbortSignal): Promise<T> {
    const signal = operation ? AbortSignal.any([operation, session.signal]) : session.signal;
    if (adminTools.hidden) throw new DOMException("Administrator view closed", "AbortError");
    try {
      const result = await authenticated<T>(path, method, data, key, signal);
      signal.throwIfAborted();
      return result;
    } catch (error) {
      // These collections are administrator-only. A forbidden response means the
      // current workbench can no longer show private records or issuance results.
      if (!signal.aborted && error instanceof ApiError && error.status === 403
          && /^\/admin\/(?:(?:rules|libraries|users|invites|events)(?:\?|$|\/[^/]+\/(?:redemptions|points|extend-membership)$)|membership-points\/policy$|(?:smtp|mail-templates)(?:\/|$))/.test(path)) {
        loseAdminTools();
        message(element("status"), "当前账号没有管理员权限", true);
      }
      signal.throwIfAborted();
      throw error;
    }
  }

  function run(parent: HTMLElement, target: HTMLElement, operation: (signal: AbortSignal) => Promise<string>): void {
    const { signal } = session;
    if (adminTools.hidden || busy.get(parent) === signal) return;
    busy.set(parent, signal);
    parent.setAttribute("aria-busy", "true");
    message(target, "正在处理…");
    void operation(signal).then(result => {
      if (!signal.aborted) message(target, result);
    }, error => {
      if (!signal.aborted) message(target, describeError(error), true);
    }).finally(() => {
      if (busy.get(parent) === signal) {
        busy.delete(parent);
        parent.removeAttribute("aria-busy");
      }
    });
  }

  function bindSubmit(node: HTMLFormElement, target: HTMLElement,
      operation: (data: FormData, signal: AbortSignal) => Promise<string>,
      parent: HTMLElement = node): void {
    node.addEventListener("submit", event => {
      event.preventDefault();
      run(parent, target, signal => operation(new FormData(node), signal));
    });
  }

  function bindClick(id: string, target: HTMLElement, operation: () => Promise<string>): void {
    const control = element(id);
    control.addEventListener("click", () => run(control, target, operation));
  }

  function openPanel(panel: HTMLDetailsElement, focus: HTMLElement = panel.querySelector("summary")!): void {
    if (adminTools.hidden) return;
    adminTools.open = true;
    panel.open = true;
    focus.focus();
  }

  element("open-invites").onclick = () => openPanel(invitePanel);
  element("open-account-management").onclick = () => openPanel(accountPanel, accountQuery);
  element("open-points-policy").onclick = () => openPanel(pointsPanel);
  element("open-smtp").onclick = () => openPanel(element<HTMLDetailsElement>("admin-smtp"));
  element("open-mail-templates").onclick = () => openPanel(element<HTMLDetailsElement>("admin-mail-templates"));
  element("open-download-group").onclick = () => openPanel(element<HTMLDetailsElement>("admin-download-group"));
  element("open-registration-settings").onclick = () => openPanel(rulesPanel, registration);

  function showInviteScope(): void {
    const name = libraries.get(inviteLibrary.value);
    const scope = name ? `授予「${name}」的浏览及 App 播放权限。` : "请选择书库，也可签发不带书库权限的邀请。";
    element("invite-scope").textContent = inviteLibrary.value === noLibrary
      ? "受邀账号将不获得任何书库权限。"
      : scope + " 下载由管理员通过书库下载组另行授权。";
    inviteForm.querySelector("button")!.disabled = !currentRegistration || !inviteLibrary.value;
  }

  function selectLibraries(): void {
    for (const [node, label, emptyValue] of [[inviteLibrary, "请选择书库范围", noLibrary],
      [select(grantForm, "library_id"), "请选择书库", ""],
      [select(downloadGroupForm, "library_id"), "请选择书库", ""],
      [select(ruleForm, "default_library"), "不设默认书库", ""]] as const) {
      const selected = node.value;
      node.replaceChildren(new Option(label, ""));
      if (emptyValue) node.add(new Option("不授予书库", emptyValue));
      for (const [id, name] of libraries) node.add(new Option(name, id));
      if (selected === emptyValue || libraries.has(selected)) node.value = selected;
    }
    inviteLibrary.disabled = false;
    showInviteScope();
    showGrant();
    showDownloadGroup();
  }
  inviteLibrary.addEventListener("change", showInviteScope);

  function showGrant(): void {
    const member = selectedMembers.get(grantForm);
    const grant = member?.grants.find(row => row.library_id === select(grantForm, "library_id").value);
    const values = [grant?.can_read, grant?.can_play ?? grant?.can_read,
      grant?.can_edit ?? grant?.can_manage, grant?.can_manage, grant?.can_publish ?? grant?.can_manage];
    rights.forEach((name, index) => {
      (grantForm.elements.namedItem(name) as HTMLInputElement).checked = values[index] === true;
    });
  }

  function showDownloadGroup(): void {
    const member = selectedMembers.get(downloadGroupForm);
    const library = select(downloadGroupForm, "library_id").value;
    const grant = member?.grants.find(row => row.library_id === library);
    const inGroup = grant?.download_group_member === true;
    const canJoin = grant?.can_read === true && !member?.disabled_at;
    groupInput.checked = inGroup;
    groupInput.disabled = !inGroup && !canJoin;
    groupSubmit.disabled = !member || !library || groupInput.disabled;
    groupStatus.textContent = member && library ? [
      inGroup ? "已加入下载组" : "未加入下载组",
      grant?.can_download === true ? "下载权限已生效" : "无有效下载权限",
      canJoin ? "" : "加入下载组需要正常账号和书库浏览权限",
    ].filter(Boolean).join(" · ") : "请选择账号和书库";
  }

  function showMemberSelectors(): void {
    for (const editor of [grantForm, downloadGroupForm]) {
      const chooser = select(editor, "user_id");
      const selected = selectedMembers.get(editor);
      chooser.replaceChildren(new Option("请选择账号", ""), ...members.map(row => new Option(row.username, row.user_id)));
      if (selected && !members.some(row => row.user_id === selected.user_id)) chooser.add(new Option(selected.username, selected.user_id));
      chooser.value = selected?.user_id ?? "";
    }
    showGrant();
    showDownloadGroup();
  }

  for (const editor of [grantForm, downloadGroupForm]) {
    editor.addEventListener("change", event => {
      if (!(event.target instanceof HTMLSelectElement)) return;
      if (event.target.name === "user_id") {
        const chooser = select(editor, "user_id");
        const previous = selectedMembers.get(editor);
        const picked = members.find(row => row.user_id === chooser.value)
          ?? (previous?.user_id === chooser.value ? previous : undefined);
        if (previous && previous.user_id !== chooser.value && !members.some(row => row.user_id === previous.user_id)) {
          Array.from(chooser.options).find(option => option.value === previous.user_id)?.remove();
        }
        if (picked) selectedMembers.set(editor, picked);
        else selectedMembers.delete(editor);
      }
      if (editor === grantForm) showGrant();
      else showDownloadGroup();
    });
  }

  function editMember(member: Member, editor: HTMLFormElement): void {
    if (selectedMembers.get(editor)?.user_id !== member.user_id) select(editor, "library_id").value = "";
    selectedMembers.set(editor, member);
    showMemberSelectors();
    const panel = editor === grantForm ? accountPanel : element<HTMLDetailsElement>("admin-download-group");
    openPanel(panel, select(editor, "library_id"));
  }

  function memberPath(query: string, after?: string): string {
    const params = new URLSearchParams({ include_membership: "true" });
    if (query) params.set("q", query);
    if (after) params.set("after", after);
    return `/admin/users?${params}`;
  }

  async function findMember(member: Member): Promise<Member | undefined> {
    const { signal } = session;
    let after: string | undefined;
    do {
      const rows = await adminRequest<Member[]>(memberPath(member.username, after));
      signal.throwIfAborted();
      const match = rows.find(row => row.user_id === member.user_id);
      if (match) return match;
      after = rows.length === pageSize ? rows.at(-1)?.user_id : undefined;
    } while (after);
  }

  async function loadUsers(append = false, keepPages = false, changed?: Member): Promise<void> {
    const { signal } = session;
    const load = ++userLoad;
    const minCount = keepPages ? members.length : 0;
    const rows: Member[] = [];
    let after = append ? userAfter : undefined;
    do {
      const page = await adminRequest<Member[]>(memberPath("", after));
      signal.throwIfAborted();
      if (load !== userLoad) return;
      rows.push(...page);
      after = page.length === pageSize ? page.at(-1)?.user_id : undefined;
    } while (after && rows.length < minCount);
    const nextMembers = append ? [...members, ...rows] : rows;
    const changedOutsidePages = changed && !nextMembers.some(row => row.user_id === changed.user_id)
      && [...selectedMembers.values()].some(row => row.user_id === changed.user_id);
    const refreshed = changedOutsidePages ? await findMember(changed) : undefined;
    signal.throwIfAborted();
    if (load !== userLoad) return;
    members = nextMembers;
    userAfter = after;
    element("more-download-group-users").hidden = !userAfter;
    for (const [editor, member] of selectedMembers) {
      const fresh = members.find(row => row.user_id === member.user_id) ?? (changed?.user_id === member.user_id ? refreshed : undefined);
      if (fresh) selectedMembers.set(editor, fresh);
      else if (changed?.user_id === member.user_id) selectedMembers.delete(editor);
    }
    showMemberSelectors();
    if (!searchQuery) {
      renderUsers(members);
      moreUsers.hidden = !userAfter;
    }
  }

  function renderUsers(rows: Member[], append = false): void {
    if (!append) userList.replaceChildren();
    if (!append && !rows.length) list("admin-users", [], searchQuery ? "没有匹配的账号" : "暂无账号");
    for (const member of rows) {
      const row = document.createElement("li");
      const name = document.createElement("strong");
      name.textContent = member.username;
      const details = document.createElement("p");
      details.className = "secondary-text";
      const updateTerm = (next: Partial<MembershipTerm>) => {
        const state = next.membership_status;
        const status = member.administrator ? "管理员" : member.disabled_at ? "已禁用"
          : state === "grace" ? "宽限期" : state === "expired" ? "已超宽限期" : "正常";
        const term = state === "permanent" ? " · 长期" : state ? ` · 服务截止 ${termLabel(next)}` : "";
        details.textContent = `${status}${term} · 设备 ${member.devices} / 播放 ${member.active_playback} / 下载 ${member.active_downloads}`;
      };
      updateTerm(member);
      const actions = document.createElement("div");
      actions.className = "actions";
      actions.append(button("书库权限", () => editMember(member, grantForm)),
        button("下载组", () => editMember(member, downloadGroupForm)),
        button("积分与续期", () => membership.select(member, next => {
          member.membership_status = next.membership_status;
          member.membership_expires_at = next.membership_expires_at;
          member.grace_ends_at = next.grace_ends_at;
          updateTerm(next);
        })));
      if (!member.administrator) {
        actions.append(button(member.disabled_at ? "恢复账号" : "禁用账号", () => run(row, accountStatus, async signal => {
          await adminRequest(`/admin/users/${member.user_id}/state`, "PUT", { disabled: !member.disabled_at });
          signal.throwIfAborted();
          await refreshMembers(member);
          return member.disabled_at ? "账号已恢复" : "账号已禁用，旧会话已失效";
        })), button("签发密码恢复码", () => run(row, accountStatus, async signal => {
          const value = await adminRequest<{code: string}>(`/admin/users/${member.user_id}/recovery`, "POST");
          signal.throwIfAborted();
          element("issued-reset").textContent = value.code;
          return "恢复码有效 30 分钟，请通过受控渠道交给本人";
        })), button("撤销全部设备", () => {
          if (!window.confirm(`撤销 ${member.username} 的全部设备并退出旧会话？`)) return;
          run(row, accountStatus, async signal => {
            await adminRequest(`/admin/users/${member.user_id}/revoke-devices`, "POST");
            signal.throwIfAborted();
            await refreshMembers(member);
            return "设备已撤销，该账号可登记新设备";
          });
        }));
      }
      if (member.closure_requested_at && !member.closure_decided_at) {
        for (const erase of [false, true]) {
          actions.append(button(erase ? "处理并清理个人数据" : "驳回注销", () => {
            if (erase && !window.confirm(`永久清理 ${member.username} 的个人数据？`)) return;
            run(row, accountStatus, async signal => {
              await adminRequest(`/admin/users/${member.user_id}/closure`, "POST", { erase });
              signal.throwIfAborted();
              await refreshMembers(member);
              return erase ? "注销已处理，个人数据已清理" : "注销申请已驳回";
            });
          }));
        }
      }
      row.append(name, details, actions);
      userList.append(row);
    }
  }

  async function searchUsers(query: string, append = false): Promise<void> {
    if (adminTools.hidden) return;
    const load = ++searchLoad;
    const { signal } = session;
    searchQuery = query;
    element("clear-account-search").hidden = !query;
    if (!append) {
      searchAfter = undefined;
      userList.replaceChildren();
      moreUsers.hidden = true;
    }
    moreUsers.disabled = true;
    message(accountStatus, "正在查找账号…");
    try {
      if (!query) {
        await loadUsers(append);
        if (signal.aborted || load !== searchLoad) return;
      } else {
        const rows = await adminRequest<Member[]>(memberPath(query, append ? searchAfter : undefined));
        if (signal.aborted || load !== searchLoad) return;
        searchAfter = rows.length === pageSize ? rows.at(-1)?.user_id : undefined;
        renderUsers(rows, append);
        moreUsers.hidden = !searchAfter;
      }
      message(accountStatus);
    } catch (error) {
      if (!signal.aborted && load === searchLoad) message(accountStatus, describeError(error), true);
    } finally {
      if (!signal.aborted && load === searchLoad) moreUsers.disabled = false;
    }
  }

  async function refreshMembers(changed?: Member): Promise<void> {
    const { signal } = session;
    await loadUsers(false, true, changed);
    signal.throwIfAborted();
    if (searchQuery) await searchUsers(searchQuery);
  }

  accountSearch.addEventListener("submit", event => {
    event.preventDefault();
    void searchUsers(accountQuery.value);
  });
  element("clear-account-search").onclick = () => {
    accountQuery.value = "";
    accountQuery.focus();
    void searchUsers("");
  };
  moreUsers.onclick = () => void searchUsers(searchQuery, true);
  bindClick("more-download-group-users", element("download-group-result"), async () => {
    await loadUsers(true);
    return userAfter ? "已读取更多账号" : "已读取最后一页账号";
  });

  function showRedemptions(invite: Invite): HTMLDetailsElement {
    const panel = document.createElement("details");
    panel.className = "admin-redemptions";
    const summary = document.createElement("summary");
    summary.textContent = "领取记录";
    const note = document.createElement("p");
    note.className = "secondary-text";
    note.textContent = "最多显示近 180 天内仍留存的领取记录，累计领取次数可能更多。";
    const status = document.createElement("p");
    status.className = "admin-message";
    status.setAttribute("role", "status");
    const rows = document.createElement("ul");
    rows.className = "admin-records";
    let next: string | null = null;
    let loaded = false;
    const more = button("更多领取记录", () => load(true));
    more.hidden = true;
    panel.append(summary, note, status, rows, more);

    function load(append: boolean): void {
      run(panel, status, async () => {
        const query = append && next ? "?" + new URLSearchParams({ after: next }) : "";
        const data = await adminRequest<{items: Redemption[]; next_after: string | null}>(
          `/admin/invites/${invite.invite_id}/redemptions${query}`);
        if (!panel.isConnected) return "";
        next = data.next_after;
        loaded = true;
        more.hidden = !next;
        if (!append) rows.replaceChildren();
        for (const redemption of data.items) {
          const line = document.createElement("li");
          const name = document.createElement("span");
          name.textContent = redemption.username ?? "已注销账号";
          const time = document.createElement("time");
          time.dateTime = redemption.redeemed_at;
          time.textContent = formatTime(redemption.redeemed_at);
          line.append(name, time);
          rows.append(line);
        }
        return !rows.childElementCount ? "暂无可显示的领取记录" : "";
      });
    }
    const retry = button("刷新领取记录", () => load(false));
    panel.append(retry);
    panel.addEventListener("toggle", () => {
      if (panel.open && !loaded) load(false);
    });
    return panel;
  }

  function renderInvites(rows: Invite[], asOf: number, append: boolean): void {
    if (!append && !rows.length) list("invite-list", [], "暂无符合条件的邀请");
    for (const invite of rows) {
      const row = document.createElement("li");
      const heading = document.createElement("div");
      heading.className = "admin-record-heading";
      const scope = document.createElement("strong");
      if (invite.library_id) scope.dataset.invitedLibrary = invite.library_id;
      scope.textContent = invite.library_id ? libraries.get(invite.library_id) ?? inviteLibraryNames.get(invite.library_id)
        ?? `书库编号 ${invite.library_id}` : "无书库授权";
      const state = invite.status ?? (invite.revoked_at ? "revoked" : Date.parse(invite.expires_at) <= asOf ? "expired"
        : invite.uses >= invite.max_uses ? "exhausted" : "active");
      const badge = document.createElement("span");
      badge.className = "admin-invite-state";
      badge.dataset.state = state;
      badge.textContent = inviteStates[state];
      heading.append(scope, badge);
      const uses = document.createElement("p");
      uses.className = "secondary-text";
      uses.textContent = `剩余 ${Math.max(0, invite.max_uses - invite.uses)} / ${invite.max_uses} 次 · 已领取 ${invite.uses} 次 · ${invite.can_download ? "含下载" : "无下载权限"}`;
      const expires = document.createElement("p");
      expires.className = "secondary-text";
      const time = document.createElement("time");
      time.dateTime = invite.expires_at;
      time.textContent = formatTime(invite.expires_at);
      expires.append("注册码截止 ", time);
      const accountTerm = document.createElement("p");
      accountTerm.className = "secondary-text";
      accountTerm.textContent = inviteTermLabel(invite.membership_days);
      row.append(heading, uses, expires, accountTerm);
      if (state === "active") {
        const actions = document.createElement("div");
        actions.className = "actions";
        actions.append(button("撤销邀请", () => {
          if (!window.confirm("撤销后，该邀请将无法继续领取。确认撤销？")) return;
          run(row, inviteListStatus, async signal => {
            await adminRequest(`/admin/invites/${invite.invite_id}/revoke`, "POST");
            signal.throwIfAborted();
            return await loadInvites() ? "邀请已撤销" : "邀请已撤销，列表刷新失败";
          });
        }));
        row.append(actions);
      }
      row.append(showRedemptions(invite));
      inviteList.append(row);
    }
  }

  function updateInviteScopeNames(): void {
    inviteList.querySelectorAll<HTMLElement>("[data-invited-library]").forEach(scope => {
      const id = scope.dataset.invitedLibrary!;
      const name = libraries.get(id) ?? inviteLibraryNames.get(id);
      if (name) scope.textContent = name;
    });
  }

  async function resolveInviteScopeNames(rows: Invite[], load: number): Promise<void> {
    const { signal } = session;
    const missing = [...new Set(rows.flatMap(row => row.library_id ? [row.library_id] : []))]
      .filter(id => !libraries.has(id) && !inviteLibraryNames.has(id));
    for (let start = 0; start < missing.length && load === inviteLoad && !signal.aborted; start += 6) {
      await Promise.allSettled(missing.slice(start, start + 6).map(async id => {
        const library = await adminRequest<Library>(`/admin/libraries/${id}`);
        if (!signal.aborted) inviteLibraryNames.set(id, library.name);
      }));
      if (!signal.aborted) updateInviteScopeNames();
    }
  }

  async function loadInvites(append = false): Promise<boolean> {
    if (adminTools.hidden) return false;
    const { signal } = session;
    const load = ++inviteLoad;
    const query = new URLSearchParams({ include_membership: "true" });
    if (inviteFilter.value) query.set("status", inviteFilter.value);
    if (append && inviteAfter) query.set("after", inviteAfter);
    if (!append) {
      inviteAfter = undefined;
      inviteList.replaceChildren();
      moreInvites.hidden = true;
    }
    moreInvites.disabled = true;
    message(inviteListStatus, "正在读取邀请…");
    try {
      const result = await adminRequest<{items: Invite[]; statistics: {
        invitations: number; committed_redemptions: number; as_of?: string;
      }}>(`/admin/invites?${query}`);
      if (signal.aborted || load !== inviteLoad) return true;
      inviteAfter = result.items.length === pageSize ? result.items.at(-1)?.invite_id : undefined;
      moreInvites.hidden = !inviteAfter;
      const stats = result.statistics;
      renderInvites(result.items, stats.as_of ? Date.parse(stats.as_of) : Date.now(), append);
      void resolveInviteScopeNames(result.items, load);
      element("invite-stats").textContent = `全站累计签发 ${stats.invitations} 份 · 已领取 ${stats.committed_redemptions} 次`;
      message(inviteListStatus);
      return true;
    } catch (error) {
      if (!signal.aborted && load === inviteLoad) message(inviteListStatus, describeError(error), true);
      return false;
    } finally {
      if (!signal.aborted && load === inviteLoad) moreInvites.disabled = false;
    }
  }

  moreInvites.onclick = () => void loadInvites(true);
  element("refresh-invites").onclick = () => void loadInvites();
  inviteFilter.addEventListener("change", () => void loadInvites());
  invitePanel.addEventListener("toggle", () => {
    if (invitePanel.open && adminTools.open) void loadInvites();
    else clearIssuedInvites();
  });
  window.addEventListener("pagehide", clearIssuedInvites);
  element("dismiss-invite-codes").onclick = () => {
    clearIssuedInvites();
    inviteForm.querySelector("button")!.focus();
  };

  function inviteTermLabel(days?: number | null): string {
    return days ? `注册后账号有效期：从注册起 ${days} 天` : "注册后账号有效期：长期";
  }

  function showIssuedInvites(created: IssuedInvite[]): void {
    const output = element("invite-codes");
    const issued = element("invite-issued");
    for (const { code, expires_at, membership_days } of created) {
      const row = document.createElement("li");
      const raw = document.createElement("code");
      raw.textContent = code;
      const time = document.createElement("time");
      time.dateTime = expires_at;
      time.textContent = `注册码截止 ${formatTime(expires_at)}`;
      const accountTerm = document.createElement("p");
      accountTerm.className = "secondary-text";
      accountTerm.textContent = inviteTermLabel(membership_days);
      const actions = document.createElement("div");
      actions.className = "actions";
      const feedback = document.createElement("p");
      feedback.className = "admin-message";
      feedback.setAttribute("role", "status");
      const manual = document.createElement("label");
      const manualLabel = document.createElement("span");
      const value = document.createElement("input");
      value.type = "text";
      value.readOnly = true;
      value.autocomplete = "off";
      value.spellcheck = false;
      manual.append(manualLabel, value);
      manual.hidden = true;
      let copyAttempt = 0;
      for (const [label, text] of [["邀请码", code], ["邀请链接", location.origin + "/app/#invite=" + code]]) {
        actions.append(button(`复制${label}`, async () => {
          const attempt = ++copyAttempt;
          try {
            await navigator.clipboard.writeText(text);
            if (!row.isConnected || attempt !== copyAttempt) return;
            manual.hidden = true;
            value.value = "";
            message(feedback, `${label}已复制`);
          } catch {
            if (!row.isConnected || attempt !== copyAttempt) return;
            manualLabel.textContent = label;
            value.value = text;
            manual.hidden = false;
            value.focus();
            value.select();
            message(feedback, `自动复制失败，请手动复制${label}。`, true);
          }
        }));
      }
      row.append(raw, time, accountTerm, actions, feedback, manual);
      output.append(row);
    }
    issued.hidden = false;
    element("invite-issue-heading").focus();
  }

  bindSubmit(inviteForm, issueStatus, async data => {
    const activeView = issuanceView;
    element("invite-codes").replaceChildren();
    element("invite-issued").hidden = true;
    const library = data.get("library_id");
    const membershipDays = data.get("membership_days");
    const created = await adminRequest<IssuedInvite[]>("/admin/invites", "POST", {
      library_id: library === noLibrary ? null : library, can_download: false,
      hours: Number(data.get("hours")), uses: Number(data.get("uses")), quantity: Number(data.get("quantity")),
      ...(membershipDays === null ? {} : { membership_days: Number(membershipDays) }),
    });
    if (activeView === issuanceView && adminTools.open && invitePanel.open && !element("operations-view").hidden) {
      showIssuedInvites(created);
      void loadInvites();
      return `已签发 ${created.length} 份邀请`;
    }
    return `已签发 ${created.length} 份邀请，已关闭本次邀请码显示`;
  });

  function showRegistration(value: Site["registration"], maintenance: boolean): void {
    if (!Object.hasOwn(registrationModes, value)) return;
    currentRegistration = value;
    registration.value = value;
    registration.disabled = false;
    registrationForm.querySelector("button")!.disabled = false;
    element("invite-registration").textContent = `当前注册模式：${registrationModes[value]}`
      + (maintenance ? " · 维护期间暂停领取" : value === "closed" ? " · 受邀者暂时无法注册" : "");
    element("open-registration-settings").hidden = value !== "closed";
    if (!inviteLibrary.disabled) showInviteScope();
  }

  function showRules(rules: Record<string, RuleValue>): void {
    rulesVersion = Number(rules.version);
    for (const [name, value] of Object.entries(rules)) {
      const control = ruleForm.elements.namedItem(name);
      if (control instanceof HTMLOutputElement) control.value = `当前生效版本 ${value}`;
      else if (control instanceof HTMLInputElement && control.type === "checkbox") control.checked = value === true;
      else if (control instanceof HTMLInputElement || control instanceof HTMLSelectElement || control instanceof HTMLTextAreaElement) {
        control.value = value === null ? "" : String(value);
      }
    }
    showRegistration(rules.registration as Site["registration"], rules.maintenance === true);
    if (typeof rules.admin_batch === "number") {
      (inviteForm.elements.namedItem("quantity") as HTMLInputElement).max = String(rules.admin_batch);
    }
  }

  async function loadLibraries(append = false): Promise<void> {
    const load = ++libraryLoad;
    const params = new URLSearchParams({ limit: "100" });
    if (append && libraryCursor) params.set("cursor", libraryCursor);
    const page = await adminRequest<Page<Library>>(`/admin/libraries?${params}`);
    if (load !== libraryLoad) return;
    if (!append) libraries.clear();
    for (const row of page.items) libraries.set(row.library_id, row.name);
    libraryCursor = page.next_cursor;
    element("more-admin-libraries").hidden = !libraryCursor;
    selectLibraries();
    updateInviteScopeNames();
  }

  async function loadRules(): Promise<void> {
    if (busy.get(rulesPanel) === session.signal) return;
    const load = ++rulesLoad;
    const rules = await adminRequest<Record<string, RuleValue>>("/admin/rules");
    if (load !== rulesLoad) return;
    showRegistration(rules.registration as Site["registration"], rules.maintenance === true);
    const current = rules.default_library;
    if (typeof current === "string" && current && !libraries.has(current)) {
      // The configured library can be outside the first page of selectable libraries.
      const library = await adminRequest<Library>(`/admin/libraries/${current}`).catch(error => {
        if (!(error instanceof ApiError) || error.status !== 404) throw error;
        return { library_id: current, name: `书库编号 ${current}` };
      });
      if (load !== rulesLoad) return;
      libraries.set(library.library_id, library.name);
      selectLibraries();
      updateInviteScopeNames();
    }
    if (load === rulesLoad) showRules(rules);
  }

  async function loadAdmin(): Promise<string> {
    const { signal } = session;
    await Promise.all([loadLibraries().finally(() => {
      signal.throwIfAborted();
      return loadRules();
    }), refreshMembers()]);
    return "已读取运营数据";
  }

  adminTools.addEventListener("toggle", () => {
    if (adminTools.open) run(adminTools, adminStatus, loadAdmin);
    else {
      clearIssuedInvites();
      mail.reset();
    }
  });
  bindClick("refresh-admin", adminStatus, async () => {
    const [result] = await Promise.all([loadAdmin(), invitePanel.open && loadInvites()]);
    return result;
  });
  bindClick("more-admin-libraries", adminStatus, async () => {
    if (libraryCursor) await loadLibraries(true);
    return libraryCursor ? "已读取更多书库" : "已读取最后一页书库";
  });

  async function loadAudit(append: boolean): Promise<string> {
    const { signal } = session;
    if (!append) {
      auditFilter = new URLSearchParams();
      const action = element<HTMLInputElement>("audit-action").value.trim();
      const object = element<HTMLInputElement>("audit-object").value.trim();
      if (action) auditFilter.set("action", action);
      if (object) auditFilter.set("object", object);
    }
    const query = new URLSearchParams(auditFilter);
    if (append && auditBefore) query.set("before", String(auditBefore));
    const rows = await adminRequest<Audit[]>(`/admin/events?${query}`);
    signal.throwIfAborted();
    auditBefore = rows.at(-1)?.event_id;
    element("more-audit").hidden = rows.length < pageSize;
    list("audit-events", rows.map(row => {
      const objects = ["item_id", "job_id", "feedback_id", "library_id", "notification_id", "request_id"]
        .map(key => row.details[key]).filter(value => typeof value === "string");
      return `${formatTime(row.occurred_at)} · ${row.action} · 操作者 ${row.actor ?? "本地运维"}`
        + (objects.length ? ` · ${objects.join(" · ")}` : "");
    }), "暂无运营审计", append);
    return "已读取运营审计";
  }
  bindClick("load-audit", adminStatus, () => loadAudit(false));
  bindClick("more-audit", adminStatus, () => loadAudit(true));

  bindSubmit(grantForm, element("grant-result"), async (data, signal) => {
    const access = { ...Object.fromEntries(rights.map(name => [name, data.has(name)])), download: false };
    const member = selectedMembers.get(grantForm);
    await adminRequest(`/admin/users/${data.get("user_id")}/grants/${data.get("library_id")}`, "PUT", access);
    signal.throwIfAborted();
    await refreshMembers(member);
    return "书库权限已生效";
  });
  bindSubmit(downloadGroupForm, element("download-group-result"), async (data, signal) => {
    const enabled = data.has("enabled");
    const member = selectedMembers.get(downloadGroupForm);
    await adminRequest(`/admin/users/${data.get("user_id")}/download-groups/${data.get("library_id")}`, "PUT", { enabled });
    signal.throwIfAborted();
    await refreshMembers(member);
    return enabled ? "已加入书库下载组" : "已移出书库下载组";
  });

  bindSubmit(registrationForm, element("registration-result"), async (data, signal) => {
    const load = ++rulesLoad;
    const value = data.get("registration") as Site["registration"];
    const latest = await adminRequest<Record<string, RuleValue>>("/admin/rules");
    signal.throwIfAborted();
    let saved = latest;
    try {
      if (latest.registration !== value) {
        saved = await adminRequest<Record<string, RuleValue>>("/admin/rules", "PUT", { ...latest, registration: value });
      }
    } catch (error) {
      if (error instanceof ApiError && error.status === 409) return "规则刚被其他管理员更新，请重新保存注册模式。";
      throw error;
    }
    if (load === rulesLoad) {
      showRegistration(value, saved.maintenance === true);
      // Advance the other editor only if its fields came from this same version.
      if (rulesVersion === latest.version) {
        rulesVersion = Number(saved.version);
        (ruleForm.elements.namedItem("version") as HTMLOutputElement).value = `当前生效版本 ${rulesVersion}`;
      }
    }
    await showSite(signal).then(siteChanged).catch(() => undefined);
    return `注册模式已设为「${registrationModes[value]}」`;
  }, rulesPanel);

  bindSubmit(ruleForm, adminStatus, async (data, signal) => {
    const load = ++rulesLoad;
    const payload: Record<string, RuleValue> = { version: rulesVersion, registration: currentRegistration ?? "closed" };
    for (const field of ["name", "announcement", "help", "contact"]) payload[field] = String(data.get(field));
    payload.default_library = data.get("default_library") ? String(data.get("default_library")) : null;
    payload.default_download = false;
    payload.maintenance = data.has("maintenance");
    for (const field of ["device_limit", "playback_limit", "download_limit", "download_seconds",
      "scan_queue", "transcode_queue", "sync_batch", "admin_batch"]) payload[field] = Number(data.get(field));
    try {
      const saved = await adminRequest<Record<string, RuleValue>>("/admin/rules", "PUT", payload);
      if (load === rulesLoad) showRules(saved);
    } catch (error) {
      if (error instanceof ApiError && error.status === 409) return "规则已被其他管理员更新。刷新运营数据后再提交。";
      throw error;
    }
    await showSite(signal).then(siteChanged).catch(() => undefined);
    return `站点规则版本 ${rulesVersion} 已生效`;
  }, rulesPanel);
  return mail;
}
