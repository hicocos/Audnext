import { accountActions, clearIssuedInvites, describeError, registrationActions, resetAccountTools, showProfile, showSite } from "./account.js";
import { ApiError, authorized, identityKey, identityScope, refreshIdentity, request, sameIdentity, type Identity, type Page } from "./api.js";
import { CatalogEditor } from "./catalog-editor.js";
import { Collections } from "./collections.js";
import { FeedbackView } from "./feedback.js";
import { readerEmailActions } from "./mail.js";
import { PluginCenter } from "./plugins.js";
import { Operations } from "./operations.js";
import { Player } from "./player.js";
import { Sync } from "./sync.js";
import type { Timeline } from "./session.js";
import { duration, showProgress, type Position } from "./progress.js";
import { attachmentFiles, downloadAttachment } from "./downloads.js";
import { exportDrafts, legacyProgress, retireLegacyPlayback } from "./legacy.js";
import { itemQuery, libraryViews, readRoute, routeHref, type EntityFilter, type LibraryRoute, type View } from "./library-route.js";
import { lookupGrace, readerMembershipActions } from "./membership.js";

interface Library {
  library_id: string;
  name: string;
  availability: "online" | "degraded" | "offline" | "unknown";
}

interface Device {
  device_id: string;
  name: string;
  revoked_at: string | null;
}

function element<T extends HTMLElement>(id: string): T {
  return document.getElementById(id) as T;
}

const login = element<HTMLFormElement>("login");
const gracePanel = element("grace-panel");
const account = element("account");
const accountMenu = element<HTMLDetailsElement>("account-menu");
const loginOptions = element<HTMLDetailsElement>("login-options");
const secondFactorInput = login.elements.namedItem("second_factor") as HTMLInputElement;
const statusLine = element("status");
const fieldset = login.querySelector("fieldset")!;
const refresh = element<HTMLButtonElement>("refresh");
const logout = element<HTMLButtonElement>("logout");
const deviceList = element("devices");
const moreDevices = element<HTMLButtonElement>("more-devices");
const availability = { online: "在线", degraded: "部分可用", offline: "离线", unknown: "状态未知" };
const reviewPreview = document.querySelector('meta[name="review-preview"]')?.getAttribute("content") === "true";
let deviceCursor: string | null = null;
let deviceListEpoch = 0;

let identity: Identity | undefined;
let player: Player | undefined;
let playbackSync: Sync | undefined;
let sleepTimer: number | undefined;

function clearSleepTimer(): void {
  clearTimeout(sleepTimer);
  sleepTimer = undefined;
  player?.showSleep("", false);
}

function listen(book: BookDetail): void {
  if (!identity || !book.permissions.play || !book.timeline?.tracks?.length) return;
  if (player?.item !== book.item_id) {
    player?.dispose();
    clearSleepTimer();
    playbackSync ??= new Sync(identity, (item, message) => {
      if (item === player?.item) player.syncNotice(message);
    });
    player = new Player(element("player-host"), book.item_id, book.timeline, playbackSync, book.title, clearSleepTimer, {
      start(minutes) {
        clearSleepTimer();
        player?.showSleep(`将在 ${minutes} 分钟后暂停`, true);
        sleepTimer = window.setTimeout(() => {
          clearSleepTimer();
          player?.sleepExpired();
        }, minutes * 60_000);
      },
      cancel: clearSleepTimer,
    }, (item, version, error) => feedback.open({ source: "player", item_id: item, media_version_id: version, ...error }, book.title));
  }
  player.resumePlaying();
  element("player-host").querySelector<HTMLButtonElement>('[data-player="toggle"]')?.focus();
  element("player-host").scrollIntoView({block: "start"});
}
let accountLoad: AbortController | undefined;
const pendingLogout = "audiobook:pending-logout";
const authTransition = "audiobook-auth-transition";
let selection = 0;
let detailLoad: AbortController | undefined;

function bindIdentity(next: Identity): void {
  if (identity && !sameIdentity(identity, next)) showAccount(false, false);
  localStorage.setItem(identityKey, identityScope(next));
  identity ??= next;
}

function notice(message: string, error = false): void {
  statusLine.textContent = message;
  statusLine.dataset.error = String(error);
}

function showAccount(visible: boolean, confirmedGuest = true): void {
  const wasSignedIn = !account.hidden;
  membership.closeGrace();
  element("sign-in-help").hidden = false;
  login.hidden = visible;
  account.hidden = !visible;
  element("sign-in").hidden = visible;
  element("guest-dock").hidden = visible;
  element("account-dock").hidden = !visible;
  element("signed-out-tools").hidden = visible || reviewPreview;
  element("session-loading").hidden = true;
  accountMenu.hidden = !visible;
  element(visible ? "account-status" : "login-status").append(statusLine);
  if (!visible) {
    accountMenu.open = false;
    if (wasSignedIn) {
      loginOptions.open = false;
      element("login-heading").focus();
    }
    clearSleepTimer();
    player?.dispose(false);
    player = undefined;
    playbackSync?.dispose();
    playbackSync = undefined;
    accountLoad?.abort();
    accountLoad = undefined;
    clearLibraryViews();
    element("download-list").replaceChildren();
    element("download-list").hidden = true;
    collections.clear();
    catalogEditor.clear();
    feedback.clear();
    operations.clear();
    plugins.close();
    element<HTMLDetailsElement>("featured-books").open = false;
    element("featured-list").replaceChildren();
    element("more-featured").hidden = true;
    identity = undefined;
    nextPresence = 0;
    deviceList.replaceChildren();
    moreDevices.hidden = true;
    deviceCursor = null;
    scanEpoch++;
    scanPending = null;
    scanLibrary.replaceChildren();
    scanResult.textContent = "";
    membership.personal.reset();
    element<HTMLButtonElement>("reload-home").disabled = false;
    element("account-data-status").textContent = "";
    go("home");
    resetAccountTools();
  }
  registration.setSession(visible ? "account" : confirmedGuest ? "guest" : "unknown");
}

const designDomain = Boolean(document.documentElement.dataset.design);
element("public-browse").hidden = !designDomain;
if (reviewPreview) {
  element("standard-login-help").hidden = true;
  element("preview-login-help").hidden = false;
  loginOptions.querySelector("summary")!.textContent = "设备选项";
  element("login-second-factor").hidden = true;
  secondFactorInput.disabled = true;
}
element("site-home").addEventListener("click", event => {
  if (designDomain || account.hidden || event.metaKey || event.ctrlKey || event.shiftKey || event.altKey) return;
  event.preventDefault();
  element("open-home").click();
});
document.addEventListener("click", event => {
  if (event.target instanceof Node && !accountMenu.contains(event.target)) accountMenu.open = false;
});
accountMenu.addEventListener("keydown", event => {
  if (event.key === "Escape" && accountMenu.open) {
    event.preventDefault();
    accountMenu.open = false;
    element("account-menu-toggle").focus();
  }
});
document.addEventListener("invalid", event => {
  if (!(event.target instanceof HTMLElement)) return;
  let disclosure = event.target.closest("details");
  while (disclosure) {
    disclosure.open = true;
    disclosure = disclosure.parentElement?.closest("details") ?? null;
  }
}, true);

function append(list: HTMLElement, rows: string[], empty: string, first: boolean): void {
  if (first) list.replaceChildren();
  for (const text of first && rows.length === 0 ? [empty] : rows) {
    const item = document.createElement("li");
    item.textContent = text;
    if (!rows.length) item.className = "list-message";
    list.append(item);
  }
}

function pagePath(path: string, cursor: string | null): string {
  return cursor ? `${path}?cursor=${encodeURIComponent(cursor)}` : path;
}

async function listDevices(cursor: string | null, signal?: AbortSignal): Promise<void> {
  const subject = identity;
  const epoch = ++deviceListEpoch;
  const page = await accountRequest<Page<Device>>(pagePath("/devices", cursor), "GET", undefined, undefined, signal);
  if (subject !== identity || epoch !== deviceListEpoch) return;
  if (cursor === null) append(deviceList, [], page.items.length ? "" : "暂无设备", true);
  if (cursor === null && page.items.length) deviceList.replaceChildren();
  for (const device of page.items) {
    const row = document.createElement("li");
    const current = identity?.device.device_id === device.device_id;
    row.textContent = device.name + (device.revoked_at ? " · 已撤销 " : current ? " · 当前设备 " : " ");
    if (!device.revoked_at) {
      const revoke = document.createElement("button");
      revoke.type = "button";
      revoke.textContent = "撤销设备";
      revoke.addEventListener("click", () => void perform(async () => {
        await accountRequest(`/devices/${device.device_id}/revoke`, "POST");
        if (current) clearIdentity();
        else await listDevices(null);
        notice("设备已撤销");
      }));
      row.append(revoke);
    }
    deviceList.append(row);
  }
  deviceCursor = page.next_cursor;
  moreDevices.hidden = page.next_cursor === null;
}

let nextPresence = 0;
function sendPresence(): void {
  if (!identity || account.hidden || document.visibilityState !== "visible" || performance.now() < nextPresence) return;
  nextPresence = performance.now() + 55_000;
  // Presence expires naturally if this page goes into the background or loses its credential.
  void request("/me/presence", "PUT").catch(() => undefined);
}
document.addEventListener("visibilitychange", sendPresence);
window.setInterval(sendPresence, 60_000);

function signedIn(): void {
  const subject = identity;
  if (!subject) return;
  accountLoad?.abort();
  const load = new AbortController();
  accountLoad = load;
  const { signal } = load;
  localStorage.removeItem(pendingLogout);
  catalogLayout = localStorage.getItem(`audiobook:catalog-layout:${subject.user_id}`) === "list" ? "list" : "covers";
  const profile = showProfile(<T>(path: string) => accountRequest<T>(path, "GET", undefined, undefined, signal));
  libraries = undefined;
  libraryError = false;
  loadedProfile = false;
  showAccount(true);
  history.scrollRestoration = "manual";
  void renderRoute();
  sendPresence();
  void loadAccountData(signal, profile).finally(() => {
    if (accountLoad === load) accountLoad = undefined;
  });
}

async function loadAccountData(signal: AbortSignal, profile: Promise<void>): Promise<void> {
  const status = element("account-data-status");
  status.dataset.error = "false";
  status.textContent = "正在读取书库和账号信息…";
  const loadLibraries = listLibraries(signal).catch(error => {
    if (!signal.aborted) libraryError = true;
    throw error;
  }).finally(() => {
    if (!signal.aborted && (route.item || libraryViews.some(view => view === route.view))) {
      void renderRoute(history.state?.libraryPosition);
    }
  });
  const loadProfile = profile.finally(() => {
    if (signal.aborted) return;
    loadedProfile = true;
    if (route.view === "operations" || route.view === "plugins") void renderRoute();
  });
  const results = await Promise.allSettled([
    loadProfile, loadLibraries, listDevices(null, signal), showSite(signal),
  ]);
  if (signal.aborted) return;
  if (!element("scan-section").hidden) results.push(...await Promise.allSettled([loadScanLibraries(signal)]));
  if (signal.aborted) return;
  const unavailable = results.some(result => result.status === "rejected");
  status.dataset.error = String(unavailable);
  status.textContent = unavailable ? "部分账号或书库信息暂不可用，可刷新会话后重试" : "";
}

async function accountRequest<T>(path: string, method = "GET", data?: object, key?: string,
    signal?: AbortSignal, ifMatch?: string): Promise<T> {
  const subject = identity;
  if (!subject) throw new ApiError(401, "UNAUTHENTICATED", "请重新登录", 0);
  try {
    return await authorized<T>(subject, path, method, data, key, signal, undefined, ifMatch);
  } catch (error) {
    if (!signal?.aborted && unauthorized(error) && identity === subject) {
      if (localStorage.getItem(identityKey) === identityScope(subject)) clearIdentity();
      else showAccount(false, false);
      notice("会话已失效，请重新登录", true);
    }
    throw error;
  }
}

function unauthorized(error: unknown): boolean {
  return error instanceof ApiError && error.status === 401;
}

async function perform(action: () => Promise<void>): Promise<void> {
  const controls = [fieldset, refresh, logout, moreDevices, submitScan];
  controls.forEach(control => control.disabled = true);
  notice("正在处理…");
  let focus: HTMLElement | undefined;
  try {
    await action();
    if (statusLine.textContent === "正在处理…") notice("");
  } catch (error) {
    if (unauthorized(error)) showAccount(false);
    if (error instanceof ApiError && error.code === "SECOND_FACTOR_REQUIRED") {
      if (reviewPreview) {
        notice("请使用审阅账号登录。", true);
      } else {
        loginOptions.open = true;
        notice("请重新输入密码并填写当前管理员验证码。", true);
        focus = login.elements.namedItem("password") as HTMLInputElement;
      }
    } else if (reviewPreview && error instanceof ApiError && error.code === "PREVIEW_API_UNAVAILABLE") {
      notice("演示登录暂不可用，请稍后重试。", true);
    } else {
      notice(describeError(error), true);
    }
  } finally {
    controls.forEach(control => control.disabled = false);
    focus?.focus();
  }
}

login.addEventListener("submit", event => {
  event.preventDefault();
  if (fieldset.disabled || !gracePanel.hidden) return;
  const data = new FormData(login);
  const input = login.elements.namedItem("password") as HTMLInputElement;
  input.value = "";
  secondFactorInput.value = "";
  void perform(() => navigator.locks.request<void>(authTransition, async () => {
    const username = String(data.get("username"));
    const device = localStorage.getItem(`audiobook:device:${username}`);
    const secondFactor = data.get("second_factor");
    const credentials = { username, password: String(data.get("password")) };
    data.delete("password");
    data.delete("second_factor");
    const attempt = new AbortController();
    const abort = () => attempt.abort();
    window.addEventListener("pagehide", abort, { once: true });
    try {
      const next = await request<Identity>("/auth/login", "POST", {
        ...credentials, device_name: data.get("device"), transport: "web",
        ...(!data.has("fresh_device") && device ? { device_id: device } : {}),
        ...(secondFactor ? { second_factor: secondFactor } : {}),
      }, undefined, attempt.signal);
      attempt.signal.throwIfAborted();
      localStorage.setItem(`audiobook:device:${username}`, next.device.device_id);
      (login.elements.namedItem("fresh_device") as HTMLInputElement).checked = false;
      bindIdentity(next);
      resetAccountTools();
      signedIn();
      focusView();
    } catch (error) {
      if (attempt.signal.aborted) return;
      if (reviewPreview || !(error instanceof ApiError) || error.code !== "MEMBERSHIP_EXPIRED") throw error;
      // An expired login has no account session. Read the limited status with
      // these credentials and discard the password as soon as the lookup ends.
      try {
        const status = await lookupGrace(credentials, attempt.signal);
        if (attempt.signal.aborted) return;
        if (status.membership_status === "active") {
          notice("服务期限已更新，请重新登录。");
          return;
        }
        registration.setSession("renewal");
        element("sign-in-help").hidden = element("guest-dock").hidden = true;
        membership.showGrace(username, status);
      } catch {
        if (!attempt.signal.aborted) notice("账号已到期，暂时无法打开续期页。请重新登录或联系书库管理员。", true);
      }
    } finally {
      window.removeEventListener("pagehide", abort);
    }
  }));
});

refresh.addEventListener("click", () => void perform(async () => {
  accountMenu.open = false;
  element("account-menu-toggle").focus();
  bindIdentity(await refreshIdentity());
  signedIn();
  notice("会话已刷新");
}));
function clearIdentity(): void {
  localStorage.removeItem(identityKey);
  showAccount(false);
}

window.addEventListener("audiobook-identity-invalid", event => {
  if (identity && (event as CustomEvent<string>).detail === identityScope(identity)
      && localStorage.getItem(identityKey) === identityScope(identity)) {
    void clearIdentity();
    notice("会话已失效，请重新登录", true);
  }
});

async function logoutOnline(scope: string): Promise<void> {
  try {
    await request("/auth/logout", "POST");
  } catch (error) {
    if (!unauthorized(error)) throw error;
    const refreshed = await refreshIdentity().catch(failure => {
      if (unauthorized(failure)) return undefined;
      throw failure;
    });
    if (refreshed && identityScope(refreshed) === scope) await request("/auth/logout", "POST");
  }
}

logout.addEventListener("click", () => void perform(() => navigator.locks.request<void>(authTransition, async () => {
  const current = identity;
  if (!current || localStorage.getItem(identityKey) !== identityScope(current)) return;
  const scope = identityScope(current);
  if (identity !== current || localStorage.getItem(identityKey) !== scope) return;
  await player?.flushBeforeLogout();
  if (identity !== current || localStorage.getItem(identityKey) !== scope) return;
  localStorage.setItem(pendingLogout, scope);
  clearIdentity();
  history.replaceState(null, "", location.pathname);
  try {
    await logoutOnline(scope);
    localStorage.removeItem(pendingLogout);
    notice("已退出登录");
  } catch {
    notice("已退出本机。连接恢复后可确认服务器会话退出；未同步草稿留在原账号。");
  }
})));
window.addEventListener("storage", event => {
  if (event.key === identityKey && identity && event.newValue !== identityScope(identity)) {
    showAccount(false, !event.newValue);
    notice("浏览器中的登录身份已变化");
  }
});
moreDevices.addEventListener("click", () => void perform(() => listDevices(deviceCursor)));

interface Book {
  item_id: string;
  library_id: string;
  title: string;
  duration_ms: number | null;
  cover: { url: string } | null;
  availability: "available" | "processing" | "unavailable";
}
interface Entity { id: string; name: string; volume?: number | null }
interface BookDetail extends Book {
  revision: number;
  work_id: string;
  description: string | null;
  media_version_id: string | null;
  timeline: Timeline | null;
  status_reason: string;
  favorite: boolean;
  permissions: { play: boolean; download: boolean; edit: boolean; publish: boolean };
  authors: Entity[];
  narrators: Entity[];
  series: Entity[];
  aliases: string[];
  tags: string[];
}
interface Recent { item_id: string; title: string; position: Position; revision: number }
interface RecentlyAdded extends Book { authors: Entity[]; first_media_version_at: string }
interface ContinueSeries extends Book {
  authors: Entity[];
  series_id: string;
  series_name: string;
  series_volume: number;
}
interface LibraryHome {
  library_id: string | null;
  counts: { readable_items: number; in_progress_items: number; completed_items: number };
  recently_added: RecentlyAdded[];
  continue_series: ContinueSeries[];
}
interface ScanJob {
  job_id: string;
  state: string;
  progress: { processed: number; total: number | null };
  newest_error_code: string | null;
}

type ShellView = "home" | "catalog" | "entities" | "collection" | "operations" | "plugins" | "downloads" | "personal";
const views: Record<ShellView, HTMLElement> = {
  home: element("listening-home"), catalog: element("catalog-view"), entities: element("entity-view"),
  plugins: element("plugins-view"), collection: element("collection-view"), operations: element("operations-view"),
  downloads: element("download-view"), personal: element("personal-view"),
};
const viewControls: Partial<Record<View, string>> = {
  home: "open-home", catalog: "open-catalog", search: "open-search", collection: "open-collection",
  plugins: "open-plugins", downloads: "open-downloads", operations: "open-operations", personal: "open-personal",
};
const homeList = element("continue-list");
const homeBooks = element("home-books");
const homeSeriesBooks = element("home-series-books");
const homeStatus = element("home-status");
const browseView = element("browse-view");
const libraryScope = element("library-scope");
const libraryTabs = element("library-tabs");
const searchLibrary = element<HTMLSelectElement>("search-library");
const query = element<HTMLInputElement>("query");
const books = element("books");
const entities = element("entities");
const bookDetail = element("book-detail");
const scanForm = element<HTMLFormElement>("scan");
const scanLibrary = element<HTMLSelectElement>("scan-library");
const scanMode = element<HTMLSelectElement>("scan-mode");
const submitScan = element<HTMLButtonElement>("submit-scan");
const scanResult = element("scan-result");
const searchForm = element<HTMLFormElement>("search");
const searchFilters = element<HTMLDialogElement>("search-filters");
const filterButton = element<HTMLButtonElement>("search-filter-summary");
const catalogTools = element("catalog-tools");
const catalogStatus = element("catalog-status");
const activeFilters = element("catalog-filters-active");
const searchAvailability = element<HTMLSelectElement>("search-availability");
const searchSort = element<HTMLSelectElement>("search-sort");
const filters = {
  author_id: element<HTMLSelectElement>("search-author"),
  narrator_id: element<HTMLSelectElement>("search-narrator"),
  series_id: element<HTMLSelectElement>("search-series"),
};
const kinds = [
  ["authors", "author_id", "作者"], ["narrators", "narrator_id", "演播者"], ["series", "series_id", "系列"],
] as const;
type EntityKind = typeof kinds[number];
interface EntityRow { entity_id: string; name: string; item_count: number }
const shelfViews = ["catalog", "series", "authors", "narrators"] as const;
const viewLabels = { catalog: "全部书目", series: "系列", authors: "作者", narrators: "演播者" };
const entityNames = new Map<string, string>();
let filterOptions: Map<EntityFilter, EntityRow[]> = new Map();
let filterOptionsLoad: Promise<void> | undefined;
let catalogLayout: "covers" | "list";
let scanEpoch = 0;
let scanPending: { signature: string; key: string } | null = null;
let route = readRoute(location.search);
let libraries: Library[] | undefined;
let libraryError = false;
let loadedProfile = false;
let contentLoad: AbortController | undefined;
let detailLibrary = "";
type NavigationPosition = { top: number; focus?: string };

const collections = new Collections(element("collection-content"), accountRequest, notice, openBook);
const catalogEditor = new CatalogEditor(element("catalog-editor"), accountRequest, notice);
const feedback = new FeedbackView(accountRequest);
const readerEmail = readerEmailActions(accountRequest);
const operationsContent = element("operations-content");
const operations = new Operations(operationsContent, element("operations-heading"), accountRequest);
const plugins = new PluginCenter(accountRequest);
window.addEventListener("audiobook-admin-access-lost", () => {
  operations.clear();
  plugins.close();
  if (route.view === "plugins") navigate(viewRoute("home"));
});

function button(label: string, action: (button: HTMLButtonElement) => void): HTMLButtonElement {
  const button = document.createElement("button");
  button.type = "button";
  button.textContent = label;
  button.onclick = () => action(button);
  return button;
}

function mediaDuration(ms: number): string {
  return ms > 0 && ms < 1000 ? "不足 1 秒" : duration(ms);
}

function shellView(next: LibraryRoute): ShellView {
  if (next.item || next.view === "search") return "catalog";
  if (next.view === "series" || next.view === "authors" || next.view === "narrators") return "entities";
  return next.view;
}

function go(view: ShellView, selected: View = "home"): void {
  if (account.dataset.view === "operations" && view !== "operations") {
    clearIssuedInvites();
    adminMail.reset();
  }
  if (account.dataset.view === "plugins" && view !== "plugins") plugins.close();
  if (account.dataset.view === "personal" && view !== "personal") readerEmail.reset();
  for (const [name, node] of Object.entries(views)) node.hidden = name !== view;
  operationsContent.hidden = view !== "operations";
  account.dataset.view = view;
  const active = view === "entities" || !viewControls[selected] ? "catalog" : selected;
  for (const [name, id] of Object.entries(viewControls)) {
    const control = element(id);
    if (name === active) control.setAttribute("aria-current", "page");
    else control.removeAttribute("aria-current");
  }
}

function href(next: LibraryRoute): string {
  return routeHref(location.pathname, next);
}

function focusView(): void {
  const view = shellView(route);
  const target = route.item ? bookDetail.querySelector("h1") : views[view].querySelector("h1");
  (target as HTMLElement | null)?.focus({ preventScroll: true });
}

function navigate(next: LibraryRoute, trigger?: HTMLElement, focus = true): void {
  const url = href(next);
  if (url !== location.pathname + location.search) {
    const source = trigger ?? document.activeElement;
    const position: NavigationPosition = { top: window.scrollY, focus: source?.id || undefined };
    history.replaceState({ ...history.state, libraryPosition: position }, "");
    history.pushState({ libraryDetailBack: Boolean(next.item) }, "", url);
    window.scrollTo(0, 0);
  }
  void renderRoute(undefined, focus);
}

function routeLink(label: string, next: LibraryRoute, id?: string): HTMLAnchorElement {
  const link = document.createElement("a");
  if (id) link.id = id;
  link.href = href(next);
  link.textContent = label;
  link.onclick = event => {
    if (event.button || event.metaKey || event.ctrlKey || event.shiftKey || event.altKey) return;
    if (account.hidden) return;
    event.preventDefault();
    navigate(next, link);
  };
  return link;
}

function viewRoute(view: View): LibraryRoute {
  const library = detailLibrary || route.library;
  const keepCatalog = (view === "catalog" || view === "search") && route.view === view && library === route.library;
  return { view, library, filters: keepCatalog ? route.filters : new URLSearchParams() };
}

window.addEventListener("popstate", () => {
  if (!account.hidden) void renderRoute(history.state?.libraryPosition, true);
});

function clearLibraryViews(): void {
  libraries = undefined;
  libraryError = false;
  loadedProfile = false;
  entityNames.clear();
  contentLoad?.abort();
  contentLoad = undefined;
  detailLoad?.abort();
  detailLoad = undefined;
  detailLibrary = "";
  selection++;
  libraryScope.hidden = true;
  libraryTabs.hidden = true;
  libraryTabs.replaceChildren();
  searchForm.reset();
  for (const node of [homeList, homeBooks, homeSeriesBooks, books, entities, bookDetail,
    homeStatus, element("home-total"), element("home-in-progress"), element("home-completed"),
    activeFilters, catalogStatus, element("catalog-pagination"), element("entity-pagination")]) {
    node.replaceChildren();
  }
  bookDetail.hidden = true;
  searchFilters.close();
  filterOptions.clear();
  for (const select of Object.values(filters)) select.options.length = 1;
  browseView.hidden = false;
}

function showDownloads(): void {
  const subject = identity;
  const list = element("download-list");
  list.replaceChildren();
  list.hidden = true;
  if (subject) {
    const drafts = legacyProgress(subject);
    if (drafts.length) {
      list.hidden = false;
      const row = document.createElement("li");
      const control = button(`导出本设备的历史进度草稿（${drafts.length}）`, () => {
        if (identity === subject) exportDrafts(legacyProgress(subject));
      });
      control.id = "download-export";
      row.append(control);
      list.append(row);
    }
  }
}

function openSearch(trigger: HTMLElement): void {
  navigate(viewRoute("search"), trigger, false);
  if (!searchForm.hidden) query.focus({ preventScroll: true });
  else focusView();
}

for (const [view, id] of Object.entries(viewControls)) {
  const control = element(id);
  control.onclick = () => {
    accountMenu.open = false;
    if (view === "search") openSearch(control);
    else navigate(viewRoute(view as View), control);
  };
}
element("manage-plugins").onclick = () => navigate(viewRoute("plugins"));
element("plugins-back").onclick = () => navigate(viewRoute("operations"));
element("home-search").onclick = () => openSearch(element("home-search"));
element("download-browse").onclick = element("home-browse").onclick = () => navigate(viewRoute("catalog"));
element("reload-home").onclick = () => { if (contentLoad) void renderHome(route, contentLoad.signal); };

async function listLibraries(signal: AbortSignal): Promise<void> {
  const loaded = new Map<string, Library>();
  let cursor: string | null = null;
  do {
    const page: Page<Library> = await accountRequest(pagePath("/libraries", cursor), "GET", undefined, undefined, signal);
    signal.throwIfAborted();
    for (const library of page.items) loaded.set(library.library_id, library);
    cursor = page.next_cursor;
  } while (cursor);
  libraries = [...loaded.values()];
}

function scopeKey(): string {
  return `audiobook:library:${identity!.user_id}`;
}

function canBrowse(library: string): boolean {
  return Boolean(libraries?.length && (library === "all" || libraries.some(row => row.library_id === library)));
}

function scopeMessage(library: string): string {
  if (libraryError) return "暂时无法读取授权书库，可刷新会话后重试";
  if (!libraries) return "正在读取授权书库…";
  return libraries.length && library ? "此书库不存在或当前账号无权访问" : "暂无可访问的书库";
}

function syncLibraryScope(show: boolean): void {
  libraryScope.hidden = !show;
  const showTabs = show && !route.item && shelfViews.some(view => view === route.view);
  libraryTabs.hidden = !showTabs;
  if (!show) return;
  const selected = detailLibrary || route.library;
  const options = libraries?.length ? [
    new Option("全部授权书库", "all"),
    ...libraries.map(row => new Option(`${row.name} · ${availability[row.availability]}`, row.library_id)),
  ] : [new Option(scopeMessage(selected), "")];
  if (libraries?.length && !canBrowse(selected)) {
    const unavailable = new Option(scopeMessage(selected), selected);
    unavailable.disabled = true;
    options.unshift(unavailable);
  }
  searchLibrary.replaceChildren(...options);
  searchLibrary.value = libraries?.length ? selected : "";
  searchLibrary.disabled = !libraries?.length;
  if (!showTabs) return;
  libraryTabs.replaceChildren(...shelfViews.map(view => {
    const link = routeLink(viewLabels[view], viewRoute(view), `library-tab-${view}`);
    if (route.view === view && !route.item) link.setAttribute("aria-current", "page");
    return link;
  }));
}

searchLibrary.onchange = () => {
  const library = searchLibrary.value;
  localStorage.setItem(scopeKey(), library);
  const next = viewRoute(route.item && route.view !== "search" ? "catalog" : route.view);
  const filters = new URLSearchParams(next.filters);
  for (const [, field] of kinds) filters.delete(field);
  if (filters.get("sort") === "volume") filters.delete("sort");
  navigate({ ...next, library, filters }, searchLibrary, false);
};

async function renderRoute(position?: NavigationPosition, focus = false): Promise<void> {
  if (!identity || account.hidden) return;
  const next = readRoute(location.search);
  if (!next.library && libraries?.length) {
    const last = localStorage.getItem(scopeKey()) ?? "";
    next.library = canBrowse(last) ? last : libraries[0].library_id;
    // Keep an item-only link independent of the last-used library until the item is resolved.
    if (!next.item) history.replaceState(history.state, "", href(next));
  }
  route = next;
  searchFilters.close();
  filterOptions = new Map();
  filterOptionsLoad = undefined;
  contentLoad?.abort();
  detailLoad?.abort();
  contentLoad = new AbortController();
  detailLoad = undefined;
  detailLibrary = "";
  selection++;
  const { signal } = contentLoad;
  const view = shellView(next);
  const isLibrary = view === "home" || view === "catalog" || view === "entities";
  if (view === "plugins" && !loadedProfile) {
    go("home");
    return;
  }
  syncLibraryScope(isLibrary);
  browseView.hidden = Boolean(next.item);
  bookDetail.hidden = !next.item;
  bookDetail.replaceChildren();
  go(view, next.view);
  if (view === "entities") element("entity-heading").textContent = viewLabels[next.view as EntityKind[0]];
  if (view === "catalog") element("catalog-heading").textContent = next.view === "search" ? "搜索" : "书架";
  if (focus && !position && !next.item) focusView();
  if (next.item) {
    await loadBook(next, !position);
  } else if (view === "catalog") {
    await renderCatalog(next, signal);
  } else if (view === "entities") {
    const kind = kinds.find(([name]) => name === next.view)!;
    await renderEntities(next, kind, signal);
  } else if (view === "home") {
    await renderHome(next, signal);
  } else if (view === "collection") {
    await collections.show();
  } else if (view === "downloads") {
    showDownloads();
  } else if (view === "personal") {
    void membership.personal.load();
  } else if (view === "plugins" && loadedProfile) {
    if (element("open-plugins").hidden) {
      history.replaceState(history.state, "", href(viewRoute("home")));
      await renderRoute(position, focus);
      return;
    }
    await plugins.open();
  } else if (view === "operations" && loadedProfile) {
    if (element("open-operations").hidden) {
      const home = viewRoute("home");
      history.replaceState(history.state, "", href(home));
      void renderRoute(position, focus);
      return;
    }
    operations.open();
  }
  if (position && !signal.aborted) {
    const trigger = position.focus ? document.getElementById(position.focus) : null;
    if (trigger && !trigger.closest("[hidden]")) trigger.focus({ preventScroll: true });
    else if (position.focus?.startsWith("continue-") && view === "home" && !element("continue-panel").hidden) {
      element("continue-heading").focus({ preventScroll: true });
    } else if (focus) focusView();
    window.scrollTo(0, position.top);
  }
}

const featuredPanel = element<HTMLDetailsElement>("featured-books");
const featuredForm = element<HTMLFormElement>("featured-filter");
const featuredList = element("featured-list");
const moreFeatured = element<HTMLButtonElement>("more-featured");
let featuredPage: string | undefined;
let featuredTopic = "";
let featuredEpoch = 0;
async function loadFeatured(after?: string): Promise<void> {
  const subject = identity;
  const epoch = ++featuredEpoch;
  const params = new URLSearchParams();
  if (after) params.set("after", after);
  if (featuredTopic) params.set("topic", featuredTopic);
  featuredList.textContent = "正在读取精选…";
  moreFeatured.hidden = true;
  try {
    const items = await accountRequest<{ title: string; item_id: string; topic: string }[]>(`/featured?${params}`);
    if (subject !== identity || epoch !== featuredEpoch) return;
    featuredList.textContent = items.length ? "" : "暂无精选书目";
    for (const item of items) {
      const row = document.createElement("li");
      const open = button(item.title, control => openBook(item.item_id, control));
      row.append(open, ` · ${item.topic}`);
      featuredList.append(row);
    }
    featuredPage = items.at(-1)?.item_id;
    moreFeatured.hidden = items.length < 50;
  } catch (error) {
    if (subject === identity && epoch === featuredEpoch) featuredList.textContent = describeError(error);
  }
}
featuredPanel.ontoggle = () => { if (featuredPanel.open && identity) void loadFeatured(); };
featuredForm.onsubmit = event => {
  event.preventDefault();
  featuredTopic = String(new FormData(featuredForm).get("topic") ?? "").trim();
  void loadFeatured();
};
moreFeatured.onclick = () => void loadFeatured(featuredPage);

async function loadScanLibraries(signal: AbortSignal): Promise<void> {
  const subject = identity;
  const rows = await accountRequest<{ library_id: string; name: string; manage: boolean }[]>(
    "/operations/libraries", "GET", undefined, undefined, signal);
  if (subject !== identity) return;
  scanLibrary.replaceChildren(...rows.filter(row => row.manage).map(row => new Option(row.name, row.library_id)));
}

function entityPath(kind: EntityKind, next: LibraryRoute, cursor?: string): string {
  const params = new URLSearchParams({ kind: kind[0] });
  if (next.library !== "all") params.set("library_id", next.library);
  const state = next.filters.get("availability");
  if (state) params.set("availability", state);
  if (cursor) params.set("cursor", cursor);
  return `/discovery/entities?${params}`;
}

function entityRoute(library: string, field: EntityFilter, id: string, availability?: string | null): LibraryRoute {
  const filters = new URLSearchParams({ [field]: id });
  if (field === "series_id") filters.set("sort", "volume");
  if (availability) filters.set("availability", availability);
  return { view: "catalog", library, filters };
}

function pagination(target: HTMLElement, next: LibraryRoute, nextPage?: string | null): void {
  target.replaceChildren();
  if (next.cursor) target.append(routeLink("返回第一页", { ...next, cursor: undefined }, target.id + "-first"));
  if (nextPage) target.append(routeLink("下一页", { ...next, cursor: nextPage }, target.id + "-next"));
}

async function renderEntities(next: LibraryRoute, kind: EntityKind, signal: AbortSignal): Promise<void> {
  const [, field, label] = kind;
  const pages = element("entity-pagination");
  pages.replaceChildren();
  if (!canBrowse(next.library)) {
    append(entities, [], scopeMessage(next.library), true);
    return;
  }
  append(entities, [], `正在读取${label}…`, true);
  try {
    const { items, next_cursor } = await accountRequest<Page<EntityRow>>(
      entityPath(kind, next, next.cursor), "GET", undefined, undefined, signal);
    if (signal.aborted) return;
    entities.replaceChildren();
    if (!items.length) append(entities, [], `暂无${label}`, true);
    for (const entity of items) {
      entityNames.set(entity.entity_id, entity.name);
      const row = document.createElement("li");
      const link = routeLink(entity.name, entityRoute(next.library, field, entity.entity_id, next.filters.get("availability")),
        `entity-${entity.entity_id}`);
      const count = document.createElement("span");
      count.textContent = `${entity.item_count} 本`;
      row.append(link, count);
      entities.append(row);
    }
    pagination(pages, next, next_cursor);
  } catch (error) {
    if (signal.aborted) return;
    append(entities, [], describeError(error), true);
    pagination(pages, next);
  }
}

function syncCatalogFilters(next: LibraryRoute): void {
  searchAvailability.value = next.filters.get("availability") ?? "";
  searchSort.value = next.filters.get("sort") ?? "title";
  for (const [, field, label] of kinds) {
    setFilterOptions(field, label, next.filters.get(field), filterOptions.get(field));
  }
}

function showActiveFilters(next: LibraryRoute): void {
  const values = kinds.flatMap(([, field, label]) => {
    const id = next.filters.get(field);
    return id ? [entityNames.get(id) ?? `已选${label}`] : [];
  });
  const state = next.filters.get("availability");
  if (state) values.push(Array.from(searchAvailability.options).find(option => option.value === state)!.text);
  const sort = next.filters.get("sort");
  if (sort) values.push(`按${Array.from(searchSort.options).find(option => option.value === sort)!.text}排序`);
  filterButton.textContent = values.length ? `筛选与排序（${values.length}）` : "筛选与排序";
  activeFilters.textContent = values.join(" · ");
  activeFilters.hidden = !values.length;
}

function setFilterOptions(field: EntityFilter, label: string, selected: string | null, items: EntityRow[] = []): void {
  const select = filters[field];
  const options = [new Option(`全部${label}`, ""), ...items.map(row => new Option(row.name, row.entity_id))];
  if (selected && !items.some(row => row.entity_id === selected)) {
    options.push(new Option(entityNames.get(selected) ?? `已选${label}`, selected));
  }
  select.replaceChildren(...options);
  select.value = selected ?? "";
}

function loadFilterOptions(next: LibraryRoute, signal: AbortSignal): Promise<void> {
  const options = { ...next, filters: new URLSearchParams() };
  return filterOptionsLoad ??= Promise.allSettled(kinds.map(async kind => {
    const [, field, label] = kind;
    const page = await accountRequest<Page<EntityRow>>(entityPath(kind, options), "GET", undefined, undefined, signal);
    if (signal.aborted) return;
    filterOptions.set(field, page.items);
    for (const entity of page.items) entityNames.set(entity.entity_id, entity.name);
    setFilterOptions(field, label, filters[field].value || null, page.items);
  })).then(results => {
    if (signal.aborted) return;
    showActiveFilters(next);
    element("filter-status").textContent = results.some(result => result.status === "rejected")
      ? "部分筛选项暂不可用，关闭后可重试。" : "";
    if (results.some(result => result.status === "rejected")) filterOptionsLoad = undefined;
  });
}

const monthDay = new Intl.DateTimeFormat("zh-CN", { month: "long", day: "numeric" });

function dateLabel(value: string): string {
  const date = new Date(value);
  return Number.isNaN(date.getTime()) ? "" : monthDay.format(date);
}

async function renderHome(next: LibraryRoute, signal: AbortSignal): Promise<void> {
  const authorized = canBrowse(next.library);
  element<HTMLButtonElement>("home-browse").disabled = !authorized;
  element<HTMLButtonElement>("home-search").disabled = !authorized;
  element("continue-panel").hidden = !authorized;
  element("home-library").hidden = !authorized;
  element("home-series").hidden = true;
  element("home-progress").hidden = true;
  featuredPanel.hidden = next.library !== "all" || !authorized;
  if (featuredPanel.hidden) featuredPanel.open = false;
  homeStatus.textContent = authorized ? "正在读取书架…" : scopeMessage(next.library);
  homeBooks.replaceChildren();
  homeList.replaceChildren();
  homeSeriesBooks.replaceChildren();
  if (!authorized) return;

  const retry = element<HTMLButtonElement>("reload-home");
  retry.disabled = true;
  const scope = next.library === "all" ? "" : `?library_id=${next.library}`;
  await Promise.all([
    loadContinue(next, scope, signal),
    accountRequest<LibraryHome>(`/me/library-home${scope}`, "GET", undefined, undefined, signal).then(home => {
      if (signal.aborted) return;
      if (home.library_id !== (scope ? next.library : null)) throw new Error("书库范围不匹配");
      const added = home.recently_added;
      const series = home.continue_series;
      showBookCards(homeBooks, added, next, "暂无入藏记录",
        book => [book.authors.map(author => author.name).join("、"), dateLabel(book.first_media_version_at)]);
      showBookCards(homeSeriesBooks, series, next, "",
        book => [`${book.series_name} · 第 ${book.series_volume} 卷`]);
      element("home-series").hidden = !series.length;
      element("home-total").textContent = String(home.counts.readable_items);
      element("home-in-progress").textContent = String(home.counts.in_progress_items);
      element("home-completed").textContent = String(home.counts.completed_items);
      element("home-progress").hidden = false;
    }).catch(() => {
      if (!signal.aborted) append(homeBooks, [], "暂时无法读取最近入藏", true);
    }),
  ]);
  if (signal.aborted) return;
  homeStatus.textContent = "";
  retry.disabled = false;
}

async function loadContinue(next: LibraryRoute, scope: string, signal: AbortSignal): Promise<void> {
  try {
    const page = await accountRequest<{ items: Recent[]; next_cursor?: string | null }>(
      `/me/continue${scope}`, "GET", undefined, undefined, signal);
    if (signal.aborted) return;
    if (scope && !Object.hasOwn(page, "next_cursor")) {
      append(homeList, [], "暂时无法读取本书库的收听进度", true);
      return;
    }
    const { items } = page;
    if (!items.length) append(homeList, [], "暂无收听进度", true);
    for (const item of items) {
      const row = document.createElement("li");
      row.className = "continue-card";
      const control = routeLink(item.title, { ...next, item: item.item_id }, `continue-${item.item_id}`);
      const progress = document.createElement("span");
      progress.id = `position-${item.item_id}`;
      progress.textContent = `已听至 ${mediaDuration(item.position.book_ms)}`;
      control.setAttribute("aria-describedby", progress.id);
      row.append(control, progress);
      homeList.append(row);
    }
  } catch (error) {
    if (!signal.aborted) append(homeList, [], describeError(error), true);
  }
}

function bookCover(url: string, label: string, className: string): HTMLImageElement {
  const cover = document.createElement("img");
  cover.className = className;
  cover.alt = label;
  cover.width = 120;
  cover.loading = "lazy";
  cover.decoding = "async";
  cover.srcset = [120, 240, 360].map((width, index) => `${url}/${width} ${index + 1}x`).join(", ");
  cover.src = `${url}/120`;
  return cover;
}

function showBookCards<T extends Book>(
  list: HTMLElement, items: T[], next: LibraryRoute, empty: string, metadata?: (book: T) => string[],
): void {
  list.replaceChildren();
  if (!items.length && empty) append(list, [], empty, true);
  for (const book of items) {
    const row = document.createElement("li");
    row.className = "book-card";
    const control = routeLink(book.title, { ...next, item: book.item_id }, `${list.id}-${book.item_id}`);
    control.className = "book-card-button";
    const text = document.createElement("span");
    text.className = "book-card-title";
    text.textContent = book.title;
    const art = document.createElement("span");
    art.className = "book-card-art";
    art.setAttribute("aria-hidden", "true");
    if (book.cover) {
      const cover = bookCover(book.cover.url, "", "book-card-cover");
      cover.addEventListener("error", () => cover.remove(), { once: true });
      art.append(cover);
    }
    control.replaceChildren(art, text);
    row.append(control);
    for (const meta of metadata?.(book).filter(Boolean) ?? []) {
      const line = document.createElement("span");
      line.className = "book-card-meta";
      line.textContent = meta;
      row.append(line);
    }
    // Summaries lack track counts. Detail can distinguish a real short track from a placeholder.
    if (!metadata && book.duration_ms !== null && book.duration_ms >= 1000) {
      const length = document.createElement("span");
      length.className = "book-card-length";
      length.textContent = mediaDuration(book.duration_ms);
      row.append(length);
    }
    if (book.availability !== "available") {
      const state = document.createElement("span");
      state.className = "book-card-status";
      state.textContent = book.availability === "processing" ? "音频处理中" : "音频暂不可用";
      row.append(state);
    }
    list.append(row);
  }
}

async function renderCatalog(next: LibraryRoute, signal: AbortSignal): Promise<void> {
  const pages = element("catalog-pagination");
  pages.replaceChildren();
  const authorized = canBrowse(next.library);
  searchForm.hidden = !authorized || (next.view !== "search" && !next.filters.has("q"));
  catalogTools.hidden = !authorized;
  activeFilters.hidden = true;
  catalogStatus.textContent = "";
  if (!authorized) {
    append(books, [], scopeMessage(next.library), true);
    return;
  }
  query.value = next.filters.get("q") ?? "";
  syncCatalogFilters(next);
  showActiveFilters(next);
  if (kinds.some(([, field]) => next.filters.has(field))) void loadFilterOptions(next, signal);
  setCatalogLayout(catalogLayout);
  books.replaceChildren();
  if (next.view === "search" && !next.filters.size) {
    catalogStatus.textContent = "输入关键词或使用筛选。";
    return;
  }
  catalogStatus.textContent = "正在读取书目…";
  try {
    const page = await accountRequest<Page<Book>>(
      `/items?${itemQuery(next.library, next.filters, next.cursor)}`, "GET", undefined, undefined, signal);
    if (signal.aborted) return;
    const empty = next.filters.size ? "暂无符合条件的书目" : "暂无书目";
    catalogStatus.textContent = next.view === "search" && page.items.length ? `本页 ${page.items.length} 本` : "";
    showBookCards(books, page.items, next, empty);
    pagination(pages, next, page.next_cursor);
  } catch (error) {
    if (signal.aborted) return;
    catalogStatus.textContent = "";
    append(books, [], next.cursor ? describeError(error) : "查询暂不可用，可重新查询", true);
    pagination(pages, next);
  }
}

function openBook(id: string, trigger: HTMLElement): void {
  navigate({ ...route, item: id }, trigger);
}

function detailBack(next: LibraryRoute): HTMLButtonElement {
  const back = button("返回", () => {
    if (history.state?.libraryDetailBack) history.back();
    else navigate({ ...next, item: undefined });
  });
  back.className = "book-back";
  return back;
}

async function loadBook(next: LibraryRoute, focus: boolean): Promise<void> {
  const heading = document.createElement("h1");
  heading.id = "book-detail-title";
  heading.tabIndex = -1;
  heading.textContent = "书目详情";
  const message = document.createElement("p");
  message.setAttribute("role", "status");
  message.textContent = canBrowse(next.library) ? "正在读取书目…" : scopeMessage(next.library);
  bookDetail.replaceChildren(detailBack(next), heading, message);
  if (!canBrowse(next.library)) {
    if (focus) heading.focus({ preventScroll: true });
    return;
  }
  detailLoad = new AbortController();
  const { signal } = detailLoad;
  try {
    const book = await accountRequest<BookDetail>(
      `/items/${next.item}`, "GET", undefined, undefined, signal);
    if (signal.aborted) return;
    detailLibrary = book.library_id;
    if (!new URLSearchParams(location.search).has("library")) {
      route = { ...next, library: book.library_id };
      history.replaceState(history.state, "", href(route));
    }
    syncLibraryScope(true);
    await showBook(book, route, focus);
  } catch (error) {
    if (signal.aborted) return;
    message.textContent = error instanceof ApiError && [403, 404].includes(error.status)
      ? "此书目不存在或当前账号无权访问" : describeError(error);
    if (focus) heading.focus({ preventScroll: true });
  }
}

async function showRelated(book: Book, next: LibraryRoute, signal: AbortSignal): Promise<void> {
  const section = document.createElement("section");
  section.className = "related-books";
  section.setAttribute("aria-labelledby", "related-books-heading");
  const heading = document.createElement("h2");
  heading.id = "related-books-heading";
  heading.textContent = "同书库的其他书目";
  const otherBooks = document.createElement("ul");
  otherBooks.id = "related-books";
  otherBooks.className = "book-grid";
  otherBooks.setAttribute("aria-live", "polite");
  const sameLibrary = { ...viewRoute("catalog"), library: book.library_id, filters: new URLSearchParams() };
  section.append(heading, routeLink("浏览此书库", sameLibrary), otherBooks);
  bookDetail.append(section);
  append(otherBooks, [], "正在读取同书库书目…", true);
  const args = itemQuery(book.library_id, new URLSearchParams());
  args.set("limit", "7");
  try {
    const page = await accountRequest<Page<Book>>(`/items?${args}`, "GET", undefined, undefined, signal);
    if (signal.aborted || !section.isConnected) return;
    const others = page.items.filter(item => item.library_id === book.library_id && item.item_id !== book.item_id);
    showBookCards(otherBooks, others.slice(0, 6), next, "暂无其他书目");
  } catch (error) {
    if (!signal.aborted && section.isConnected) append(otherBooks, [], describeError(error), true);
  }
}

async function showBook(book: BookDetail, next: LibraryRoute, focus = true): Promise<void> {
  const heading = document.createElement("h1");
  heading.id = "book-detail-title";
  heading.textContent = book.title;
  heading.tabIndex = -1;
  heading.className = "book-title";
  const back = detailBack(next);
  const tracks = book.timeline?.tracks;
  const noAudio = tracks === null || tracks?.length === 0 || (!book.media_version_id && !book.timeline);
  const overview = document.createElement("div");
  overview.className = "book-overview app-panel";
  const art = document.createElement("div");
  art.className = "book-detail-art";
  art.setAttribute("aria-hidden", "true");
  if (book.cover) {
    const cover = bookCover(book.cover.url, "", "book-cover");
    cover.addEventListener("error", () => cover.remove(), { once: true });
    art.append(cover);
  }
  const metadata = document.createElement("div");
  metadata.className = "book-metadata";
  metadata.append(heading);
  overview.append(art, metadata);
  bookDetail.replaceChildren(back, overview);
  const status: Record<string, string> = {
    available: "媒体可用", processing: "媒体正在处理", invalid: "媒体损坏或无法识别",
    root_offline: "媒体存储暂时离线", missing: "媒体文件缺失", hidden: "书目已隐藏", unavailable: "媒体暂不可用",
    playback_unavailable: "媒体暂不可播放", snapshot_unverified: "历史媒体待核验",
  };
  const info = document.createElement("p");
  info.className = "book-status";
  info.textContent = (noAudio ? [
    "暂无音频",
    ["available", "unavailable"].includes(book.status_reason) ? "" : status[book.status_reason],
  ] : [
    book.duration_ms === null ? "" : mediaDuration(book.duration_ms),
    status[book.status_reason] ?? status.unavailable,
    book.permissions.download === true ? "允许下载" : "下载需要书库下载组权限",
  ]).filter(Boolean).join(" · ");
  metadata.append(info);
  for (const [kind, field, label] of kinds) {
    const entities = book[kind];
    if (!entities.length) continue;
    const row = document.createElement("div");
    row.className = "actions book-entities";
    const name = document.createElement("span");
    name.textContent = label;
    row.append(name);
    for (const entity of entities) {
      entityNames.set(entity.id, entity.name);
      const control = routeLink(entity.volume ? `${entity.name}（第 ${entity.volume} 卷）` : entity.name,
        entityRoute(book.library_id, field, entity.id), `detail-${field}-${entity.id}`);
      control.className = "text-button";
      row.append(control);
    }
    metadata.append(row);
  }
  if (book.aliases.length) {
    const aliases = document.createElement("p");
    aliases.textContent = "书名别称 " + book.aliases.join("、");
    metadata.append(aliases);
  }
  const actions = document.createElement("div");
  actions.className = "actions book-actions";
  if (book.permissions.play && book.availability === "available" && book.timeline?.tracks?.length) {
    actions.append(button("网页播放", () => listen(book)));
  } else if (player?.item === book.item_id) {
    player.dispose();
    player = undefined;
    clearSleepTimer();
  }
  let favorite = book.favorite;
  actions.append(button(favorite ? "取消收藏" : "收藏", control => void perform(async () => {
    control.disabled = true;
    try {
      await accountRequest(`/me/shelf/${book.item_id}`, favorite ? "DELETE" : "PUT");
      favorite = !favorite;
      control.textContent = favorite ? "取消收藏" : "收藏";
      notice(favorite ? "已收藏" : "已取消收藏");
    } finally { control.disabled = false; }
  })));
  const collectionPicker = document.createElement("div");
  collectionPicker.className = "collection-picker actions";
  collectionPicker.setAttribute("aria-live", "polite");
  actions.append(button("加入书单", () => void collections.pick(book.item_id, collectionPicker)));
  actions.append(button("加入 App 收听队列", () => void collections.enqueue(book.item_id)));
  actions.append(button("提交书目反馈", () => feedback.open({
    source: "detail", item_id: book.item_id, media_version_id: book.timeline?.media_version_id,
  }, book.title)));
  const version = book.media_version_id ?? book.timeline?.media_version_id;
  if (!noAudio && book.permissions.download === true && version) {
    const links = document.createElement("ul");
    links.className = "attachment-list";
    const status = document.createElement("p");
    status.setAttribute("role", "status");
    const reveal = button("查看可下载文件", control => void perform(async () => {
      const subject = identity;
      const signal = detailLoad?.signal;
      control.disabled = true;
      links.replaceChildren();
      status.textContent = "正在读取可下载文件…";
      try {
        const manifest = await accountRequest<unknown>(
          `/items/${book.item_id}/media-versions/${version}/download`, "GET", undefined, undefined, signal);
        if (!status.isConnected || signal?.aborted || subject !== identity) return;
        const files = attachmentFiles(manifest, book.item_id, version);
        status.textContent = files.length ? "" : "暂无可下载文件";
        for (const [index, path] of files.entries()) {
          const row = document.createElement("li");
          row.append(button(`下载第 ${index + 1} 轨文件`, control => {
            if (!subject || subject !== identity || signal?.aborted) return;
            control.disabled = true;
            status.textContent = "正在核验下载权限…";
            void downloadAttachment(subject, path, signal).then(() => {
              status.textContent = "已请求下载，请查看浏览器的下载记录";
            }).catch(error => {
              status.textContent = describeError(error);
              if (error instanceof ApiError && [401, 403, 404].includes(error.status)) links.replaceChildren();
            }).finally(() => { control.disabled = false; });
          }));
          links.append(row);
        }
      } catch (error) {
        if (!signal?.aborted) status.textContent = describeError(error);
      } finally { control.disabled = false; }
    }));
    reveal.className = "primary-button";
    actions.prepend(reveal);
    overview.append(actions, status, links, collectionPicker);
  } else {
    overview.append(actions, collectionPicker);
  }
  if (detailLoad) {
    const signal = detailLoad.signal;
    bookDetail.append(showProgress(book.item_id, <T>(path: string, method?: string, data?: object, key?: string) =>
      accountRequest<T>(path, method, data, key, signal), signal));
  }
  if (book.description) {
    const description = document.createElement("section");
    description.className = "book-description app-panel";
    description.setAttribute("aria-labelledby", "book-description-heading");
    const title = document.createElement("h2");
    title.id = "book-description-heading";
    title.textContent = "简介";
    const text = document.createElement("p");
    text.textContent = book.description;
    description.append(title, text);
    bookDetail.append(description);
  }
  if (!noAudio && book.timeline) {
    const version = document.createElement("details");
    version.className = "disclosure";
    const summary = document.createElement("summary");
    summary.textContent = `版本与章节（${book.timeline.chapters.length}）`;
    const identifier = document.createElement("p");
    identifier.textContent = "媒体版本 " + book.timeline.media_version_id;
    const chapters = document.createElement("ol");
    for (const chapter of book.timeline.chapters) {
      const row = document.createElement("li");
      row.textContent = `${chapter.title} · ${duration(chapter.start_ms)}`;
      chapters.append(row);
    }
    version.append(summary, identifier, chapters);
    bookDetail.append(version);
  }
  if (book.permissions.edit) {
    const editor = catalogEditor.detail(book, () => {
      const current = selection;
      const signal = detailLoad?.signal;
      void accountRequest<BookDetail>(`/items/${book.item_id}`, "GET", undefined, undefined, signal).then(updated => {
        if (current === selection && !bookDetail.hidden) return showBook(updated, next);
      }).catch(error => { if (!signal?.aborted) notice(describeError(error), true); });
    });
    editor.classList.add("disclosure");
    bookDetail.append(editor);
  }
  bookDetail.hidden = false;
  if (focus) heading.focus({ preventScroll: true });
  if (detailLoad) await showRelated(book, next, detailLoad.signal);
}

function setCatalogLayout(layout: "covers" | "list"): void {
  catalogLayout = layout;
  books.dataset.layout = layout;
  for (const option of ["covers", "list"] as const) {
    element(`catalog-${option}`).setAttribute("aria-pressed", String(option === layout));
  }
}

for (const layout of ["covers", "list"] as const) {
  element(`catalog-${layout}`).onclick = () => {
    if (!identity) return;
    setCatalogLayout(layout);
    localStorage.setItem(`audiobook:catalog-layout:${identity.user_id}`, layout);
  };
}

function updateVolumeSort(): void {
  const volume = searchSort.querySelector<HTMLOptionElement>('option[value="volume"]')!;
  volume.disabled = !filters.series_id.value;
  if (volume.disabled && searchSort.value === "volume") searchSort.value = "title";
}

function submitCatalog(params: URLSearchParams, trigger?: HTMLElement): void {
  if (!searchForm.hidden) {
    const value = query.value.trim();
    if (value) params.set("q", value);
    else params.delete("q");
  }
  const view = route.view === "search" ? "search" : "catalog";
  navigate({ view, library: route.library, filters: params }, trigger);
}

filterButton.onclick = () => {
  if (!contentLoad || searchFilters.open) return;
  syncCatalogFilters(route);
  updateVolumeSort();
  searchFilters.showModal();
  const status = element("filter-status");
  status.textContent = filterOptions.size ? "" : "正在读取筛选项…";
  void loadFilterOptions(route, contentLoad.signal);
};
filters.series_id.onchange = updateVolumeSort;
element("close-search-filters").onclick = () => searchFilters.close();
element("reset-search-filters").onclick = () => {
  syncCatalogFilters({ ...route, filters: new URLSearchParams() });
  updateVolumeSort();
};
element<HTMLFormElement>("catalog-filter-form").onsubmit = event => {
  event.preventDefault();
  const params = new URLSearchParams();
  for (const [param, select] of Object.entries(filters)) if (select.value) params.set(param, select.value);
  if (searchAvailability.value) params.set("availability", searchAvailability.value);
  if (searchSort.value !== "title") params.set("sort", searchSort.value);
  searchFilters.close();
  submitCatalog(params, filterButton);
};
searchForm.onsubmit = event => {
  event.preventDefault();
  submitCatalog(new URLSearchParams(route.filters), query);
};

function showScan(job: ScanJob): void {
  const states: Record<string, string> = {
    queued: "排队中", running: "扫描中", succeeded: "扫描完成",
    cancel_requested: "正在取消", cancelled: "已取消", failed: "扫描失败", retry_wait: "等待重试",
  };
  scanResult.dataset.state = job.state;
  const total = job.progress.total ?? "未知";
  const issue = job.newest_error_code ? ` · ${job.newest_error_code}` : "";
  scanResult.textContent = `${states[job.state] ?? job.state} · ${job.progress.processed}/${total} 个文件${issue} · ${job.job_id}`;
}

async function observeScan(id: string, epoch: number): Promise<void> {
  try {
    for (let count = 0; count < 60 && epoch === scanEpoch; count++) {
      await new Promise(resolve => setTimeout(resolve, 750));
      if (epoch !== scanEpoch) return;
      const job = await accountRequest<ScanJob>(`/jobs/${id}`);
      if (epoch !== scanEpoch) return;
      showScan(job);
      if (["succeeded", "failed", "cancelled"].includes(job.state)) {
        if (!route.item && (route.view === "catalog" || route.view === "home")) void renderRoute();
        return;
      }
    }
    if (epoch === scanEpoch) scanResult.textContent += " · 已暂停自动查询";
  } catch (error) {
    if (epoch === scanEpoch) {
      scanResult.textContent = error instanceof ApiError ? error.message : "无法查询扫描状态";
    }
  }
}

scanForm.addEventListener("submit", event => {
  event.preventDefault();
  void perform(async () => {
    const body = { type: "scan", library_id: scanLibrary.value, mode: scanMode.value };
    const signature = JSON.stringify(body);
    if (scanPending?.signature !== signature) scanPending = { signature, key: crypto.randomUUID() };
    const job = await accountRequest<ScanJob>("/jobs", "POST", body, scanPending.key);
    scanPending = null;
    showScan(job);
    void observeScan(job.job_id, ++scanEpoch);
  });
});

const registration = registrationActions(reviewPreview, (username, hasEmail) => {
  const loginUsername = login.elements.namedItem("username") as HTMLInputElement;
  const loginPassword = login.elements.namedItem("password") as HTMLInputElement;
  login.reset();
  loginOptions.open = false;
  loginUsername.value = username;
  notice("账号已创建。请输入新账号的密码登录。" + (hasEmail ? "登录后，可在「账户与设备」中验证邮箱。" : ""));
  loginPassword.focus();
}, () => notice("当前已登录。如需注册新账号，请退出后重新打开邀请链接。"));
function returnFromGrace(message?: string): void {
  membership.closeGrace();
  registration.setSession("guest");
  element("sign-in-help").hidden = element("guest-dock").hidden = false;
  notice(message ?? "");
  const password = login.elements.namedItem("password") as HTMLInputElement;
  if (message) password.focus();
  else element("login-heading").focus();
}

const membership = readerMembershipActions(accountRequest, returnFromGrace);
window.addEventListener("pagehide", () => {
  if (!gracePanel.hidden) returnFromGrace();
});
const adminMail = accountActions(accountRequest, clearIdentity, () => listDevices(null), registration.setMode);
async function enter(): Promise<void> {
  const pending = localStorage.getItem(pendingLogout);
  if (pending) {
    await navigator.locks.request<void>(authTransition, async () => {
      if (localStorage.getItem(pendingLogout) !== pending) return;
      showAccount(false, false);
      try {
        const current = await refreshIdentity();
        if (identityScope(current) === pending) await logoutOnline(pending);
        localStorage.removeItem(pendingLogout);
      } catch (error) {
        if (unauthorized(error)) localStorage.removeItem(pendingLogout);
      }
      if (!localStorage.getItem(pendingLogout)) registration.setSession("guest");
    });
    return;
  }
  let next: Identity;
  try {
    next = await refreshIdentity();
  } catch (error) {
    if (unauthorized(error)) {
      clearIdentity();
      return;
    }
    showAccount(false, false);
    throw error;
  }
  bindIdentity(next);
  signedIn();
}

window.addEventListener("online", () => {
  if (gracePanel.hidden && (!identity || localStorage.getItem(pendingLogout))) void perform(enter);
});
void retireLegacyPlayback();
void showSite().then(registration.setMode, () => registration.setMode("unavailable"));
void perform(enter);
