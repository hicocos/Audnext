import { ApiError, request } from "./api.js";

type MembershipStatus = "permanent" | "active" | "grace" | "expired";
export interface MembershipTerm {
  membership_status: MembershipStatus;
  membership_expires_at: string | null;
  grace_ends_at: string | null;
}
interface Policy {
  enabled: boolean;
  points_per_day: number;
}
interface Receipt {
  idempotency_key: string;
  kind: "adjust" | "renew" | "extend";
  delta: number;
  balance_after: number;
  days: number | null;
  reason: string | null;
  membership_expires_at: string | null;
  grace_ends_at: string | null;
  created_at: string;
}
interface Membership extends Policy, MembershipTerm {
  balance: number;
  items: Receipt[];
}
interface Credentials { username: string; password: string }
interface Quote { days: number; max_points: number }

type MembershipRequest = <T>(path: string, method?: string, data?: object, key?: string, signal?: AbortSignal) => Promise<T>;

const day = 86_400_000;
const termDate = new Intl.DateTimeFormat("zh-CN", { dateStyle: "medium", timeStyle: "short" });
const points = new Intl.NumberFormat("zh-CN");

function element<T extends HTMLElement = HTMLElement>(id: string): T {
  return document.getElementById(id) as T;
}

function control<T extends HTMLInputElement | HTMLSelectElement = HTMLInputElement>(form: HTMLFormElement, name: string): T {
  return form.elements.namedItem(name) as T;
}

function date(iso: string): string {
  return termDate.format(new Date(iso));
}

export function termLabel(term: Partial<MembershipTerm>): string {
  return term.membership_expires_at ? date(term.membership_expires_at) : "长期";
}

function report(target: HTMLElement, message: string, error = false): void {
  target.textContent = message;
  target.dataset.error = String(error);
}

const messages: Record<string, string> = {
  POINTS_DISABLED: "积分已关闭。需要续期时，请联系书库管理员手动办理。",
  INSUFFICIENT_POINTS: "积分余额不足。请减少续期天数，或联系书库管理员。",
  POINTS_PRICE_CHANGED: "兑换标准已变更，请核对新标准后重新确认。",
  POINTS_BALANCE_LIMIT: "调整后将超过积分余额上限。",
  IDEMPOTENCY_KEY_REUSED: "操作内容已变更，请刷新后重试。",
  STATE_CONFLICT: "账号当前无法办理此操作，请刷新账号状态。",
};

function membershipError(error: unknown, fallback: string): string {
  if (!(error instanceof ApiError)) return fallback;
  if (Object.hasOwn(messages, error.code)) return messages[error.code];
  if (error.status === 401) return "验证未通过。请核对密码和账号状态。";
  if (error.status === 429) return "操作过于频繁，请稍后重试。";
  return fallback;
}

// Keep the original key when a response is lost. A successful response or a
// definitive rejection ends that operation. Keys and form values stay in memory.
function mutationKeys() {
  const keys = new Map<string, string>();
  return {
    clear: () => keys.clear(),
    async send(path: string, data: object, send: (key: string) => Promise<Receipt>): Promise<Receipt> {
      const signature = path + JSON.stringify(data);
      const key = keys.get(signature) ?? crypto.randomUUID();
      keys.set(signature, key);
      try {
        const receipt = await send(key);
        keys.delete(signature);
        return receipt;
      } catch (error) {
        if (error instanceof ApiError && error.status < 500 && error.status !== 429) keys.delete(signature);
        throw error;
      }
    },
  };
}

function withReceipt(membership: Membership, receipt: Receipt): Membership {
  if (membership.items.some(item => item.kind === receipt.kind && item.idempotency_key === receipt.idempotency_key)) return membership;
  const expires = receipt.membership_expires_at;
  return {
    ...membership,
    balance: receipt.balance_after,
    membership_status: expires ? "active" : membership.membership_status,
    membership_expires_at: expires ?? membership.membership_expires_at,
    grace_ends_at: receipt.grace_ends_at ?? membership.grace_ends_at,
    items: [receipt, ...membership.items],
  };
}

function renewalView(root: HTMLElement, options: {
  grace: boolean;
  reload: (password: string, signal: AbortSignal) => Promise<Membership>;
  renew: (quote: Quote, password: string, key: string, signal: AbortSignal) => Promise<Receipt>;
  renewed?: (message: string) => void;
}) {
  root.append(element<HTMLTemplateElement>("membership-renewal-template").content.cloneNode(true));
  const find = <T extends HTMLElement = HTMLElement>(selector: string) => root.querySelector<T>(selector)!;
  const details = find("dl");
  const expiryValue = find("[data-expiry]");
  const balanceValue = find("[data-balance]");
  const graceRow = find("[data-grace-row]");
  const graceValue = find("[data-grace-end]");
  const rateValue = find("[data-rate]");
  const guidance = find("[data-guidance]");
  const status = find("[data-status]");
  const quoteForm = find<HTMLFormElement>("[data-quote]");
  const confirmForm = find<HTMLFormElement>("[data-confirm]");
  const confirmFields = confirmForm.querySelector("fieldset")!;
  const daysInput = control(quoteForm, "days");
  const passwordInput = control(confirmForm, "password");
  const quoteDetails = find("[data-quote-details]");
  const keys = mutationKeys();
  let current: Membership | undefined;
  let quote: Quote | undefined;
  let operation: AbortController | undefined;

  find("[data-password]").hidden = !options.grace;
  passwordInput.disabled = !options.grace;
  passwordInput.required = options.grace;

  function render(): void {
    details.hidden = !current;
    confirmForm.hidden = !quote;
    const renewable = current?.membership_status === "active" || current?.membership_status === "grace";
    quoteForm.hidden = !renewable || !current?.enabled || Boolean(quote);
    if (!quote) quoteDetails.textContent = "";
    if (!current) {
      for (const value of [expiryValue, balanceValue, graceValue, rateValue]) value.textContent = "";
      graceRow.hidden = true;
      guidance.textContent = "";
      return;
    }
    const graceDate = current.grace_ends_at;
    expiryValue.textContent = termLabel(current);
    balanceValue.textContent = `${points.format(current.balance)} 分`;
    rateValue.textContent = `${points.format(current.points_per_day)} 分 = 1 天`;
    graceRow.hidden = !graceDate;
    graceValue.textContent = graceDate ? date(graceDate) : "";
    const graceNote = graceDate
      ? current.membership_status === "grace"
        ? "服务到期后有 7 天宽限期。请在上方注销日期前续期。"
        : "服务截止后有 7 天宽限期，未续期的账号将在宽限期结束时注销。"
      : "";
    const disabledNote = current.enabled ? "" : current.membership_status === "grace"
      ? "积分已关闭。请在上方注销日期前联系书库管理员手动延期。"
      : renewable ? messages.POINTS_DISABLED : "积分已关闭。";
    guidance.textContent = [graceNote, disabledNote].filter(Boolean).join(" ");
  }

  function show(membership: Membership): void {
    current = membership;
    quote = undefined;
    render();
  }

  function reset(): void {
    operation?.abort();
    operation = undefined;
    current = quote = undefined;
    confirmFields.disabled = false;
    quoteForm.reset();
    confirmForm.reset();
    keys.clear();
    report(status, "");
    render();
  }

  async function load(): Promise<void> {
    if (operation) return;
    const run = new AbortController();
    operation = run;
    report(status, "正在读取服务期限与积分…");
    try {
      const membership = await options.reload("", run.signal);
      if (run.signal.aborted) return;
      show(membership);
      report(status, "");
    } catch (error) {
      if (!run.signal.aborted) report(status, membershipError(error, "暂时无法读取服务期限与积分，请刷新重试。"), true);
    } finally {
      if (operation === run) operation = undefined;
    }
  }

  quoteForm.addEventListener("submit", event => {
    event.preventDefault();
    if (operation || !current?.enabled || quoteForm.hidden) return;
    const days = daysInput.valueAsNumber;
    if (!Number.isInteger(days) || days < 1 || days > 3650) return;
    const cost = days * current.points_per_day;
    if (cost > current.balance) {
      report(status, `续期 ${days} 天需要 ${points.format(cost)} 分，余额不足（现有 ${points.format(current.balance)} 分）。`, true);
      return;
    }
    const now = Date.now();
    const expiry = current.membership_expires_at ? Date.parse(current.membership_expires_at) : now;
    const next = new Date(Math.max(expiry, now) + days * day).toISOString();
    quote = { days, max_points: cost };
    quoteDetails.textContent =
      `续期 ${days} 天，最多扣除 ${points.format(cost)} 分。预计服务截止 ${date(next)}。`;
    report(status, "");
    render();
    find("[data-confirm-heading]").focus();
  });

  find("[data-cancel]").addEventListener("click", () => {
    if (operation) return;
    confirmForm.reset();
    quote = undefined;
    report(status, "");
    render();
    daysInput.focus();
  });

  async function redeem(confirmed: Quote, password: string): Promise<void> {
    const run = new AbortController();
    operation = run;
    confirmFields.disabled = true;
    report(status, "正在办理积分续期…");
    try {
      const receipt = await keys.send("renew", confirmed, key => options.renew(confirmed, password, key, run.signal));
      if (run.signal.aborted || !current) return;
      const updated = withReceipt(current, receipt);
      const message = `续期成功，扣除 ${points.format(-receipt.delta)} 分。服务截止 ${termLabel(updated)}。`;
      if (options.renewed) {
        options.renewed(message + "请重新登录。");
        return;
      }
      show(updated);
      report(status, message);
      daysInput.focus();
    } catch (error) {
      if (run.signal.aborted) return;
      const message = membershipError(error, "暂时无法确认续期结果。可重试同一次续期。");
      if (error instanceof ApiError && ["POINTS_DISABLED", "INSUFFICIENT_POINTS", "POINTS_PRICE_CHANGED", "STATE_CONFLICT"].includes(error.code)) {
        const latest = await options.reload(password, run.signal).catch(() => undefined);
        if (run.signal.aborted) return;
        if (latest) show(latest);
        else if (error.code === "POINTS_DISABLED" && current) show({ ...current, enabled: false });
        else {
          quote = undefined;
          render();
        }
      }
      report(status, message, true);
    } finally {
      if (operation === run) {
        operation = undefined;
        confirmFields.disabled = false;
      }
    }
  }

  confirmForm.addEventListener("submit", event => {
    event.preventDefault();
    if (operation || !quote || confirmForm.hidden) return;
    const password = passwordInput.value;
    passwordInput.value = "";
    void redeem(quote, password);
  });
  return { load, show, reset };
}

export function readerMembershipActions(authenticated: MembershipRequest, returnToLogin: (message?: string) => void) {
  const personal = renewalView(element("personal-renewal"), {
    grace: false,
    reload: (_, signal) => authenticated<Membership>("/me/membership-points", "GET", undefined, undefined, signal),
    renew: (quote, _, key, signal) => authenticated<Receipt>("/me/renew-membership", "POST", quote, key, signal),
  });
  const panel = element("grace-panel");
  let username = "";
  const grace = renewalView(element("grace-renewal"), {
    grace: true,
    reload: (password, signal) => lookupGrace({ username, password }, signal),
    renew: (quote, password, key, signal) => request<Receipt>("/auth/renew-membership", "POST",
      { username, password, ...quote }, key, signal),
    renewed: returnToLogin,
  });
  element("reload-personal-membership").onclick = () => void personal.load();
  element("leave-grace").onclick = () => returnToLogin();
  return {
    personal,
    closeGrace() {
      grace.reset();
      username = "";
      panel.hidden = true;
    },
    showGrace(name: string, membership: Membership) {
      username = name;
      grace.show(membership);
      panel.hidden = false;
      element("grace-heading").focus();
    },
  };
}

export function lookupGrace(credentials: Credentials, signal: AbortSignal): Promise<Membership> {
  return request<Membership>("/auth/membership-points", "POST", credentials, undefined, signal);
}

interface Member {
  user_id: string;
  username: string;
  administrator: boolean;
  disabled_at: string | null;
}

export function adminMembershipActions(admin: MembershipRequest) {
  const policyPanel = element<HTMLDetailsElement>("admin-points-policy");
  const policyForm = element<HTMLFormElement>("points-policy-form");
  const policyFields = policyForm.querySelector("fieldset")!;
  const policyStatus = element("points-policy-status");
  const reloadPolicy = element<HTMLButtonElement>("reload-points-policy");
  const memberPanel = element("admin-member-points");
  const memberStatus = element("member-points-status");
  const memberNote = element("member-points-note");
  const reloadMember = element<HTMLButtonElement>("reload-member-points");
  const adjustment = element<HTMLFormElement>("adjust-points-form");
  const extension = element<HTMLFormElement>("extend-membership-form");
  const adjustmentFields = adjustment.querySelector("fieldset")!;
  const extensionFields = extension.querySelector("fieldset")!;
  const policyPath = "/admin/membership-points/policy";
  const keys = mutationKeys();
  let generation = 0;
  let savedPolicy: Policy | undefined;
  let policyBusy = false;
  let memberBusy = false;
  let member: Member | undefined;
  let membership: Membership | undefined;
  let onTermChanged: ((term: MembershipTerm) => void) | undefined;

  function showPolicy(next: Policy): void {
    control(policyForm, "enabled").checked = next.enabled;
    control(policyForm, "points_per_day").value = String(next.points_per_day);
  }

  async function runPolicy(next?: Policy): Promise<void> {
    if (policyBusy) return;
    const token = generation;
    policyBusy = reloadPolicy.disabled = policyFields.disabled = true;
    report(policyStatus, next ? "正在保存积分设置…" : "正在读取积分设置…");
    let loaded = false;
    try {
      const policy = await admin<Policy>(policyPath, next ? "PUT" : "GET", next);
      if (generation !== token) return;
      showPolicy(policy);
      if (next) {
        savedPolicy = policy;
        if (membership) showMember({ ...membership, ...policy });
      }
      loaded = true;
      report(policyStatus, next ? "积分设置已保存。" : "");
    } catch (error) {
      if (generation !== token) return;
      report(policyStatus, membershipError(error, "暂时无法确认积分设置，请刷新后重试。"), true);
    } finally {
      if (generation === token) {
        policyBusy = reloadPolicy.disabled = false;
        policyFields.disabled = !loaded;
      }
    }
  }

  policyPanel.addEventListener("toggle", () => { if (policyPanel.open) void runPolicy(); });
  reloadPolicy.onclick = () => void runPolicy();
  policyForm.addEventListener("submit", event => {
    event.preventDefault();
    if (policyFields.disabled) return;
    void runPolicy({ enabled: control(policyForm, "enabled").checked,
      points_per_day: control(policyForm, "points_per_day").valueAsNumber });
  });

  function syncMemberControls(): void {
    adjustmentFields.disabled = memberBusy || !membership?.enabled;
    extensionFields.disabled = memberBusy || !membership;
  }

  function showMember(next: Membership): void {
    membership = next;
    onTermChanged?.(next);
    const longTerm = next.membership_status === "permanent";
    const term = longTerm ? "长期" : `服务截止 ${termLabel(next)}`;
    const grace = next.grace_ends_at ? ` · 宽限期注销日期 ${date(next.grace_ends_at)}` : "";
    element("member-points-summary").textContent =
      `${term}${grace} · 余额 ${points.format(next.balance)} 分 · 积分${next.enabled ? "已开启" : "已关闭"}`;
    const readOnly = member?.administrator ? "管理员账号长期有效。"
      : member?.disabled_at ? "请先恢复账号，再办理积分调整或续期。"
      : next.membership_status === "expired" ? "账号已超过宽限期。" : "";
    memberNote.textContent = readOnly || (next.enabled ? ""
      : "积分已关闭，暂停加分和扣分。仍可查看余额与记录。");
    memberNote.hidden = !memberNote.textContent;
    adjustment.hidden = Boolean(readOnly);
    extension.hidden = adjustment.hidden || longTerm;
    syncMemberControls();
    const rows = next.items.map(receipt => {
      const item = document.createElement("li");
      const time = document.createElement("time");
      time.dateTime = receipt.created_at;
      time.textContent = date(receipt.created_at);
      const transaction = document.createElement("p");
      const label = receipt.kind === "adjust" ? (receipt.delta > 0 ? "增加积分" : "扣除积分")
        : receipt.kind === "renew" ? "积分续期" : "手动延长";
      const days = receipt.days ? ` ${receipt.days} 天` : "";
      const delta = points.format(receipt.delta);
      transaction.textContent = `${label}${days} · ${receipt.delta > 0 ? "+" : ""}${delta} 分 · 余额 ${points.format(receipt.balance_after)} 分`;
      item.append(time, transaction);
      if (receipt.reason) {
        const reason = document.createElement("p");
        reason.textContent = `原因：${receipt.reason}`;
        item.append(reason);
      }
      return item;
    });
    if (!rows.length) {
      const empty = document.createElement("li");
      empty.textContent = "暂无积分或续期记录。";
      rows.push(empty);
    }
    element("member-points-events").replaceChildren(...rows);
  }

  async function runMember(form?: HTMLFormElement, data?: object): Promise<void> {
    if (memberBusy || !member) return;
    const token = generation;
    const policyAtStart = savedPolicy;
    const path = `/admin/users/${member.user_id}`;
    memberBusy = reloadMember.disabled = true;
    syncMemberControls();
    report(memberStatus, form ? "正在处理账号积分与期限…" : "正在读取账号积分与期限…");
    try {
      if (form && data && membership) {
        const endpoint = path + (form === adjustment ? "/points" : "/extend-membership");
        const receipt = await keys.send(endpoint, data, key => admin<Receipt>(endpoint, "POST", data, key));
        if (generation !== token) return;
        showMember(withReceipt(membership, receipt));
        form.reset();
        report(memberStatus, form === adjustment ? "积分已调整。" : `已延长服务至 ${termLabel(membership)}。`);
      } else {
        const next = await admin<Membership>(path + "/points");
        if (generation !== token) return;
        showMember(savedPolicy !== policyAtStart ? { ...next, ...savedPolicy } : next);
        report(memberStatus, "");
      }
    } catch (error) {
      if (generation !== token) return;
      const fallback = form ? "暂时无法确认操作结果。可重试同一次操作。"
        : "暂时无法读取账号积分，请刷新重试。";
      if (error instanceof ApiError && error.code === "POINTS_DISABLED" && membership) {
        showMember({ ...membership, enabled: false });
        report(memberStatus, "积分已关闭，暂时无法调整积分。", true);
        return;
      }
      const message = error instanceof ApiError && error.code === "INSUFFICIENT_POINTS"
        ? "扣除的积分超过当前余额，请刷新后重试。"
        : membershipError(error, fallback);
      report(memberStatus, message, true);
    } finally {
      if (generation === token) {
        memberBusy = reloadMember.disabled = false;
        syncMemberControls();
      }
    }
  }

  function clearMember(): void {
    member = membership = onTermChanged = undefined;
    element("member-points-heading").textContent = "";
    element("member-points-summary").textContent = "";
    element("member-points-events").replaceChildren();
    report(memberStatus, "");
    memberNote.hidden = true;
    memberNote.textContent = "";
    adjustment.reset();
    extension.reset();
    adjustment.hidden = extension.hidden = true;
    syncMemberControls();
  }

  reloadMember.onclick = () => void runMember();
  adjustment.addEventListener("submit", event => {
    event.preventDefault();
    if (memberBusy || !membership?.enabled || adjustment.hidden) return;
    const amount = control(adjustment, "amount").valueAsNumber;
    const reasonInput = control(adjustment, "reason");
    const reason = reasonInput.value.trim();
    const delta = control<HTMLSelectElement>(adjustment, "direction").value === "add" ? amount : -amount;
    if (![...reason].length || [...reason].length > 200) {
      report(memberStatus, "请输入 1 至 200 字的调整原因。", true);
      reasonInput.focus();
      return;
    }
    if (!Number.isSafeInteger(delta) || delta === 0) return;
    if (delta < -membership.balance) {
      report(memberStatus, "扣除的积分超过当前余额。", true);
      return;
    }
    void runMember(adjustment, { delta, reason });
  });
  extension.addEventListener("submit", event => {
    event.preventDefault();
    if (memberBusy || extension.hidden) return;
    const days = control(extension, "days").valueAsNumber;
    if (Number.isInteger(days) && days >= 1 && days <= 3650) void runMember(extension, { days });
  });

  return {
    reset() {
      generation++;
      keys.clear();
      savedPolicy = undefined;
      policyBusy = reloadPolicy.disabled = memberBusy = reloadMember.disabled = false;
      policyForm.reset();
      policyFields.disabled = true;
      report(policyStatus, "");
      clearMember();
      memberPanel.hidden = true;
    },
    select(next: Member, updateTerm: (term: MembershipTerm) => void) {
      if (memberBusy) return;
      clearMember();
      member = next;
      onTermChanged = updateTerm;
      const heading = element("member-points-heading");
      heading.textContent = `${next.username} · 积分与续期`;
      memberPanel.hidden = false;
      heading.focus();
      void runMember();
    },
  };
}
