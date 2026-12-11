import { describeError } from "./account.js";
import { categories, feedbackStates, type FeedbackRecord, type OperationRequest } from "./feedback.js";

type OpLibrary = {
  library_id: string; name: string; availability: string; review_new_items: boolean; manage: boolean;
};
type Item = {
  item_id: string; library_id: string; title: string; revision: number; status: string; health: string;
  publication: string; can_edit: boolean; can_publish: boolean; can_manage: boolean;
  fields: Record<string, string | string[] | null>; base_fields: Item["fields"]; base_sources: Record<string, string>;
  overrides: Item["fields"]; missing_fields: string[]; duplicate_candidate: boolean; topic: string | null;
  scan_state: string | null; error_code: string | null; source_reachability: string; scan_coverage: string; media_verified: boolean;
  media_version_id: string | null;
  playback_fault: { error_code: string; request_id: string | null; observed_at: string } | null;
};
type Job = {
  job_id: string; type: string; state: string; newest_error_code: string | null; generation: number;
  progress: { processed: number; total: number | null; unit: string }; started_at: string | null; ended_at: string | null;
  scan_counts: { enumerated: number; probe_calls: number; cache_hits: number; catalog_writes: number };
};
type AdminFeedback = FeedbackRecord & {
  title: string | null; library_id: string | null; job_id: string | null;
};
type Deliveries = {
  items: { notification_id: string; feedback_revision: number; state: string; attempts: number; error_code: string | null }[];
  next_before: number | null;
};
type Preview = {
  preview_id: string; expires_at: string; count: number;
  snapshot: { filter: string | null; targets: Pick<Item, "title" | "item_id" | "revision">[]; tags: string[] };
};
type Batch = {
  job: Job; snapshot: Preview["snapshot"];
  results: { item_id: string; state: string; revision: number | null; generation: number }[];
};
type Diagnostics = {
  root_id: string; generation: number; coverage: string; walked_entries: number; inventory_slices: number;
  reused_entries: number; enumeration_buffer_peak: number;
  files: { path: string; code: string }[]; next_file_after: number | null; more_roots: boolean;
};
type Attempt = { generation: number; outcome: string | null; error_code: string | null; processes_reaped: boolean };
type Overview = {
  as_of: string; content: Record<string, number>; accounts: Record<string, number>; feedback_pending: number;
  scan_roots: { offline: number; interrupted: number };
  paused: boolean; worker_claiming: boolean; schema: number; release: string | null;
  activity: { online: number; active_users: number; active_playback_leases: number; listened_ms: number };
  queues: { kind: string; state: string; count: number; oldest_wait_seconds: number | null }[];
  space: Record<string, { state: string; available_bytes?: number; total_bytes?: number }>;
  backup: { state: string; recoverable_at?: string; checked_at?: string; last_success_at?: string;
    last_restore_verified_at?: string; last_run_id?: string; backup_outcome?: string; restore_outcome?: string };
  requests: { routes: Record<string, { success: number; client_error: number; rejected: number; error: number }> };
};

const states: Record<string, string> = {
  ready: "可发布", pending: "待处理", published: "已发布", hidden: "已隐藏", removed: "已移出书库",
  available: "媒体可用", processing: "媒体处理中", invalid: "处理失败", missing: "文件缺失", root_offline: "来源离线",
  playback_unavailable: "已确认播放故障", snapshot_unverified: "历史媒体待核验",
  queued: "排队", running: "执行中", succeeded: "完成", failed: "失败", retry_wait: "等待重试",
  cancelled: "已取消", cancel_requested: "正在取消", saved: "已保存", revision_conflict: "修订冲突，请重新预览",
  authorization_changed: "操作权限已变更", complete: "已覆盖", interrupted: "未完整覆盖", offline: "离线",
  online: "在线", degraded: "部分可用", unknown: "未知", no_sample: "暂无备份采样", collection_error: "采集失败", unsupported_ledger: "当前账本待备份工具支持",
  stale: "已过期", version_mismatch: "账本不一致", verified: "已校验", unverified: "待恢复验证", delivered: "已发送",
  sending: "发送中", capacity: "投递队列已满",
};
const fields: Record<string, string> = {
  title: "书名", authors: "作者", narrators: "演播者", series: "系列", description: "简介", tags: "标签", aliases: "别名",
};
const sources: Record<string, string> = { directory: "目录", audio_tag: "音频标签", sidecar: "旁车文件", provider: "提供器" };
const types: Record<string, string> = {
  scan: "扫描", catalog_batch: "批量标签", prebuild: "预生成", on_demand: "起播转换", cleanup: "缓存清理",
};
const overviewBookViews = {
  playback: { label: "播放故障", route: "playback-faults" },
  invalid: { label: "扫描失败", route: "scan-anomalies" },
  missing: { label: "确认缺失", route: "scan-anomalies" },
};
type OverviewBookKind = keyof typeof overviewBookViews;
const listFormat = (value: string | string[] | null | undefined) => Array.isArray(value) ? value.join("、") : value ?? "";
const label = (state: string) => states[state] ?? state;
const time = (value?: string | null) => value ? new Date(value).toLocaleString() : "未知";
const uuid = /^[0-9a-f]{8}-(?:[0-9a-f]{4}-){3}[0-9a-f]{12}$/i;

function node<K extends keyof HTMLElementTagNameMap>(tag: K, text?: string): HTMLElementTagNameMap[K] {
  const element = document.createElement(tag);
  if (text) element.textContent = text;
  return element;
}

function control(text: string, run: (button: HTMLButtonElement) => void): HTMLButtonElement {
  const element = node("button", text);
  element.type = "button";
  element.onclick = () => run(element);
  return element;
}

function menu(entries: Record<string, string>, first: string): HTMLSelectElement {
  const select = node("select");
  select.add(new Option(first, ""));
  for (const [value, text] of Object.entries(entries)) select.add(new Option(text, value));
  return select;
}

function field(title: string, input: HTMLElement): HTMLLabelElement {
  const wrapper = node("label", title + " ");
  input.setAttribute("aria-label", title);
  wrapper.append(input);
  return wrapper;
}

function details(title: string): HTMLDetailsElement {
  const section = node("details");
  section.append(node("summary", title));
  return section;
}

export class Operations {
  private epoch = 0;
  private admin = false;
  private status = node("p");
  private body = node("div");
  private selected = new Map<string, Item>();
  private library = menu({}, "选择书库");
  private libraryRows = new Map<string, OpLibrary>();
  private bookList = node("div");
  private batchPreview = node("div");
  private bookDetail = node("section");
  private jobs = node("details");
  private jobDetail = node("section");
  private jobInput = node("input");
  private overview = node("details");
  private overviewBooks = node("section");
  private overviewBookKind?: OverviewBookKind;
  private feedback = node("details");
  private feedbackDetail = node("section");
  private locatePendingFeedback?: () => Promise<string>;
  private filters = { status: "", quality: "" };
  private bookEpoch = 0;
  private bookDetailEpoch = 0;
  private jobEpoch = 0;
  private overviewEpoch = 0;
  private overviewBookEpoch = 0;
  private feedbackDetailEpoch = 0;

  constructor(private readonly host: HTMLElement, private readonly heading: HTMLElement,
    private readonly request: OperationRequest) {}

  clear(): void {
    this.epoch++;
    this.bookEpoch++;
    this.bookDetailEpoch++;
    this.jobEpoch++;
    this.overviewEpoch++;
    this.overviewBookEpoch++;
    this.overviewBookKind = undefined;
    this.feedbackDetailEpoch++;
    this.libraryRows.clear();
    this.selected.clear();
    this.host.replaceChildren();
    this.host.hidden = true;
  }

  open(): void {
    if (this.host.firstChild) {
      this.host.hidden = false;
      this.heading.focus();
      return;
    }
    this.status = node("p");
    this.status.setAttribute("role", "status");
    this.body = node("div");
    this.host.replaceChildren(this.status, this.body);
    this.host.hidden = false;
    this.heading.focus();
    const reload = control("读取运营工作台", button => void this.run(button, () => this.load()));
    this.body.append(reload);
    reload.click();
  }

  private async run(button: HTMLElement, work: () => Promise<string>): Promise<void> {
    if (button.getAttribute("aria-busy") === "true") return;
    const epoch = this.epoch;
    const status = this.status;
    button.setAttribute("aria-busy", "true");
    status.dataset.error = "false";
    status.textContent = "正在处理…";
    try {
      const result = await work();
      if (epoch === this.epoch) status.textContent = result;
    } catch (error) {
      if (epoch === this.epoch) {
        status.dataset.error = "true";
        status.textContent = describeError(error);
      }
    } finally { button.removeAttribute("aria-busy"); }
  }

  private async load(): Promise<string> {
    const epoch = this.epoch;
    const profile = await this.request<{ administrator: boolean }>("/me");
    const rows = await this.request<OpLibrary[]>("/operations/libraries");
    if (epoch !== this.epoch) return "";
    this.admin = profile.administrator;
    this.libraryRows = new Map(rows.map(row => [row.library_id, row]));
    this.library = menu({}, "选择书库");
    for (const row of rows) this.library.add(new Option(`${row.name} · ${label(row.availability)}`, row.library_id));
    this.filters = { status: "", quality: "" };
    this.body.replaceChildren();
    this.overview = details("站点概览");
    this.overview.className = "disclosure";
    this.overviewBooks = node("section");
    this.overviewBookKind = undefined;
    this.feedback = details("反馈处理");
    this.feedback.className = "disclosure";
    this.feedbackDetail = node("section");
    if (this.admin) {
      this.body.append(this.overview, this.feedback);
      this.makeInbox();
      this.overview.append(
        control("读取站点概览", button => void this.run(button, async () => { await this.refreshOverview(); return "概览已更新"; })),
        this.overviewBooks);
    }
    this.makeCatalog(rows);
    this.makeJobs();
    return rows.length || this.admin ? "" : "暂无获授权的运营书库";
  }

  private async refreshOverview(): Promise<void> {
    const kind = this.overviewBookKind;
    await Promise.all([this.loadOverview(), kind ? this.loadOverviewBooks(kind, undefined, false) : undefined]);
  }

  private async loadOverview(): Promise<void> {
    const target = this.overview;
    const request = ++this.overviewEpoch;
    const data = await this.request<Overview>("/admin/operations");
    if (target !== this.overview || request !== this.overviewEpoch) return;
    target.querySelector(".operations-overview-data")?.remove();
    const content = node("div");
    content.className = "operations-overview-data";
    const metrics = node("ul");
    const catalog = node("li", `可播放 ${data.content.playable} · 有已验证版本 ${data.content.verified_versions} · 播放故障 ${data.content.playback_unavailable} · 隐藏 ${data.content.hidden} · 扫描失败 ${data.content.invalid} · 确认缺失 ${data.content.missing}`);
    for (const kind of Object.keys(overviewBookViews) as OverviewBookKind[]) {
      catalog.append(" ", control(`查看${overviewBookViews[kind].label}书目`, button => void this.run(button,
        () => this.loadOverviewBooks(kind))));
    }
    metrics.append(node("li", `采样 ${time(data.as_of)} · 账本 v${data.schema} · 运行版本 ${data.release ?? "未知"}`), catalog);
    for (const line of [
      `来源离线 ${data.scan_roots.offline} 个根 · 扫描未完整覆盖 ${data.scan_roots.interrupted} 个根`,
      `正常账号 ${data.accounts.enabled} · 已禁用 ${data.accounts.disabled} · 待处理反馈 ${data.feedback_pending}`,
      `正在播放额度 ${data.activity.active_playback_leases} · 近 150 秒前台页面在线 ${data.activity.online} 人（按账号去重）`,
      `近 15 分钟（提交时间 UTC）确认收听用户 ${data.activity.active_users} 人，按账号去重。已确认听时 ${data.activity.listened_ms} 毫秒，允许设备间重叠。`,
      `备份 ${label(data.backup.state)} · 上次备份 ${time(data.backup.last_success_at)} · 恢复验证 ${time(data.backup.last_restore_verified_at)} · 恢复点 ${time(data.backup.recoverable_at)}`,
      `worker ${data.worker_claiming ? "已登记" : "未登记"} · 非关键队列 ${data.paused ? "暂停" : "运行"}`,
    ]) metrics.append(node("li", line));
    const spaces: Record<string, string> = {
      track_store: "轨道快照", derived_store: "派生缓存", original_mount: "原始媒体", database_mount: "数据库/WAL", backup_mount: "备份",
    };
    for (const [kind, usage] of Object.entries(data.space)) metrics.append(node("li", `${spaces[kind] ?? kind}空间 · ${usage.state === "measured"
      ? `${usage.available_bytes} / ${usage.total_bytes} 字节可用` : label(usage.state)}`));
    const requests: Record<string, string> = { playback_create: "创建播放", playback_target: "准备媒体", sync: "同步进度" };
    for (const [kind, count] of Object.entries(data.requests.routes)) {
      metrics.append(node("li", `本 API 进程启动以来 · ${requests[kind]} · 成功 ${count.success} · 客户端错误 ${count.client_error} · 限额拒绝 ${count.rejected} · 服务错误 ${count.error}`));
    }
    const queues = node("ul");
    for (const queue of data.queues) {
      const row = node("li", `${types[queue.kind]} · ${label(queue.state)} ${queue.count}${queue.oldest_wait_seconds === null ? "" : ` · 最老等待 ${queue.oldest_wait_seconds} 秒`} `);
      row.append(control("查看任务", button => void this.run(button, () => this.loadJobs(queue.kind, queue.state))));
      queues.append(row);
    }
    if (!data.queues.length) queues.append(node("li", "暂无待处理任务"));
    content.append(metrics,
      control(data.paused ? "恢复非关键队列" : "暂停非关键队列", button => void this.run(button, async () => {
        await this.request("/admin/operations/queue", "PUT", { paused: !data.paused });
        await this.loadOverview();
        return data.paused ? "已恢复非关键队列" : "已暂停领取非关键任务";
      })),
      control("定位待处理反馈", button => void this.run(button, this.locatePendingFeedback!)), queues);
    target.insertBefore(content, this.overviewBooks);
  }

  private async loadOverviewBooks(kind: OverviewBookKind, after?: string, focus = true): Promise<string> {
    const target = this.overviewBooks;
    const request = ++this.overviewBookEpoch;
    if (this.overviewBookKind !== kind) target.replaceChildren();
    this.overviewBookKind = kind;
    const view = overviewBookViews[kind];
    const params = new URLSearchParams();
    if (kind !== "playback") params.set("state", kind);
    if (after) params.set("after", after);
    const query = params.size ? `?${params}` : "";
    const rows = await this.request<{ item_id: string; title: string; library: string }[]>(`/admin/operations/${view.route}${query}`);
    if (target !== this.overviewBooks || request !== this.overviewBookEpoch) return "";
    const heading = node("h4", `${view.label}书目`);
    heading.tabIndex = -1;
    const list = node("ul");
    for (const row of rows) {
      const entry = node("li");
      entry.append(control(row.title, button => void this.run(button, () => this.showItem(row.item_id))), ` · ${row.library}`);
      list.append(entry);
    }
    if (!rows.length) list.append(node("li", `暂无${view.label}书目`));
    target.setAttribute("aria-label", `概览${view.label}结果`);
    target.replaceChildren(heading, list);
    if (after) target.append(control(`${view.label}首页`, button => void this.run(button, () => this.loadOverviewBooks(kind))));
    if (rows.length === 50) target.append(control(`更多${view.label}书目`, button => void this.run(button,
      () => this.loadOverviewBooks(kind, rows.at(-1)!.item_id))));
    if (focus) heading.focus();
    return `已读取 ${rows.length} 条${view.label}书目`;
  }

  private makeCatalog(rows: OpLibrary[]): void {
    const panel = details("书库与内容");
    panel.className = "disclosure";
    const filters = node("form");
    filters.className = "form-grid";
    const statesMenu = menu(Object.fromEntries(["pending", "ready", "published", "hidden", "removed", "playback_unavailable", "snapshot_unverified", "invalid", "missing", "root_offline"].map(key => [key, label(key)])), "所有状态");
    const quality = menu({ missing: "元数据缺失", duplicate: "疑似重复" }, "全部质量状态");
    const query = node("button", "查询运营书目");
    filters.append(field("运营书库", this.library), field("书目状态", statesMenu), field("质量队列", quality), query);
    filters.onsubmit = event => {
      event.preventDefault();
      this.filters = { status: statesMenu.value, quality: quality.value };
      void this.run(query, () => this.loadBooks());
    };
    this.bookList = node("div");
    this.batchPreview = node("div");
    this.bookDetail = node("section");
    const policy = node("div");
    policy.className = "form-grid";
    const updatePolicy = () => {
      const row = this.libraryRows.get(this.library.value);
      policy.replaceChildren();
      if (!row?.manage) return;
      const check = node("input");
      check.type = "checkbox";
      check.checked = row.review_new_items;
      const scanMode = menu({ incremental: "增量", full: "全量" }, "选择扫描模式");
      scanMode.value = "incremental";
      policy.append(field("新发现书目需审核", check),
        control("保存审核规则", button => void this.run(button, async () => {
          await this.request(`/operations/libraries/${row.library_id}/review`, "PUT", { review_new_items: check.checked });
          row.review_new_items = check.checked;
          return "审核规则已保存";
        })),
        field("扫描模式", scanMode), control("启动运营扫描", button => void this.run(button, async () => {
          const job = await this.request<Job>("/jobs", "POST", { type: "scan", library_id: row.library_id, mode: scanMode.value }, crypto.randomUUID());
          const overview = this.overview;
          await this.showJob(job.job_id, 30, async () => {
            if (overview === this.overview && overview.querySelector(".operations-overview-data")) await this.refreshOverview();
          });
          return `扫描已提交 · ${job.job_id}`;
        })));
    };
    this.library.onchange = () => {
      this.bookEpoch++;
      this.bookDetailEpoch++;
      this.selected.clear();
      this.bookList.replaceChildren();
      this.batchPreview.replaceChildren();
      this.bookDetail.replaceChildren();
      updatePolicy();
    };
    if (rows.length) panel.append(filters, policy, this.bookList, this.batchPreview);
    else panel.append(node("p", "暂无可运营的书库"));
    panel.append(this.bookDetail);
    if (rows.length === 100) {
      let after = rows.at(-1)?.library_id;
      panel.append(control("更多运营书库", button => void this.run(button, async () => {
        const next = await this.request<OpLibrary[]>(`/operations/libraries?after=${after}`);
        for (const row of next) {
          this.libraryRows.set(row.library_id, row);
          this.library.add(new Option(`${row.name} · ${label(row.availability)}`, row.library_id));
        }
        after = next.at(-1)?.library_id;
        button.hidden = next.length < 100;
        return next.length ? "运营书库已增加" : "已到最后一页";
      })));
    }
    this.body.append(panel);
  }

  private async loadBooks(after?: string): Promise<string> {
    if (!this.library.value) return "请选择运营书库";
    const epoch = ++this.bookEpoch;
    const params = new URLSearchParams({ library_id: this.library.value });
    for (const [name, value] of Object.entries(this.filters)) if (value) params.set(name, value);
    if (after) params.set("after", after);
    const rows = await this.request<Item[]>(`/operations/items?${params}`);
    if (epoch !== this.bookEpoch) return "";
    const list = node("ul");
    for (const row of rows) {
      const item = node("li");
      if (row.can_edit) {
        const selected = node("input");
        selected.type = "checkbox";
        selected.checked = this.selected.has(row.item_id);
        selected.onchange = () => {
          if (selected.checked) this.selected.set(row.item_id, row);
          else this.selected.delete(row.item_id);
        };
        item.append(field(`选中《${row.title}》`, selected));
      }
      item.append(control(row.title, button => void this.run(button, () => this.showItem(row.item_id))),
        ` · ${label(row.status)} · ${label(row.health)}${row.error_code ? " · " + row.error_code : ""}`);
      if (row.missing_fields.length) item.append(` · 缺 ${row.missing_fields.map(key => fields[key]).join("、")}`);
      if (row.duplicate_candidate) item.append(" · 本库有其他同名记录");
      list.append(item);
    }
    if (!rows.length) list.append(node("li", "没有符合条件的书目"));
    const preview = node("div");
    this.bookList.replaceChildren(list,
      control("对比选中书目的来源", () => {
        preview.replaceChildren();
        for (const book of this.selected.values()) preview.append(node("h4", book.title), this.sourceTable(book));
        if (!this.selected.size) preview.append(node("p", "请选择书目"));
      }),
      control("预览批量标签", () => this.batchForm(this.batchPreview)), preview);
    if (rows.length === 50) this.bookList.prepend(control("下一页运营书目", button => void this.run(button, () => this.loadBooks(rows.at(-1)!.item_id))));
    return `已读取 ${rows.length} 条书目`;
  }

  private sourceTable(book: Item): HTMLUListElement {
    const list = node("ul");
    for (const key of Object.keys(fields)) list.append(node("li",
      `${fields[key]} · 当前 ${listFormat(book.fields[key]) || "空"} · ${sources[book.base_sources?.[key]] ?? "来源未记录"} ${listFormat(book.base_fields?.[key]) || "空"} · ${Object.hasOwn(book.overrides, key) ? "已锁定" : "随来源更新"}`));
    return list;
  }

  private async showItem(id: string, focus = true): Promise<string> {
    const section = this.bookDetail;
    const generation = ++this.bookDetailEpoch;
    const book = await this.request<Item>(`/operations/items/${id}`);
    if (section !== this.bookDetail || generation !== this.bookDetailEpoch) return "";
    const heading = node("h4", book.title);
    heading.tabIndex = -1;
    section.replaceChildren(heading, node("p", `${book.item_id} · 修订 ${book.revision} · ${label(book.status)} · ${label(book.health)}`),
      node("p", `来源 ${label(book.source_reachability)} · 扫描覆盖 ${label(book.scan_coverage)} · ${book.media_verified ? "有已验证版本" : "暂无已验证版本"}`));
    if (book.scan_state) {
      const state = book.scan_state === "missing" ? overviewBookViews.missing.label
        : book.scan_state === "invalid" ? overviewBookViews.invalid.label : label(book.scan_state);
      section.append(node("p", `扫描结果 ${state}${book.error_code ? ` · ${book.error_code}` : ""}`));
    }
    if (book.playback_fault) {
      const fault = book.playback_fault;
      section.append(node("p", `媒体版本 ${book.media_version_id} · ${fault.error_code} · 首次确认 ${time(fault.observed_at)}${fault.request_id ? ` · 请求 ${fault.request_id}` : ""}`));
    }
    const compared = details("元数据来源与字段锁");
    compared.append(this.sourceTable(book));
    if (book.can_edit) compared.append(this.metadataForm(book));
    section.append(compared);
    if (book.can_publish) {
      const actions: Record<string, [string, string][]> = {
        ready: [["publish", "发布书目"], ["remove", "从书库移除"]],
        pending: [["remove", "从书库移除"]],
        published: [["hide", "隐藏书目"], ["remove", "从书库移除"]],
        hidden: [["restore", "恢复发布"], ["remove", "从书库移除"]],
        removed: [["restore", "恢复为待审核书目"]],
      };
      for (const [action, title] of actions[book.status] ?? []) {
        section.append(control(title, button => void this.run(button, async () => {
          if (action === "remove" && !confirm("将此书移出读者书库并保留原始文件和已有收听记录？")) return "已取消移除";
          await this.request(`/items/${id}/publication`, "PUT", { action, revision: book.revision });
          await this.showItem(id);
          return `${title}操作已保存`;
        })));
      }
      const topic = node("input");
      topic.maxLength = 120;
      topic.value = book.topic ?? "";
      section.append(field("精选专题", topic), control("保存精选专题", button => void this.run(button, async () => {
        await this.request(`/operations/items/${id}/feature`, "PUT", { topic: topic.value.trim() || null });
        return topic.value.trim() ? "精选专题已保存" : "已取消精选";
      })));
    }
    if (book.can_manage) section.append(control("重试此书媒体", button => void this.run(button, async () => {
      const job = await this.request<Job>(`/operations/items/${id}/retry`, "POST", undefined, crypto.randomUUID());
      const results = this.overviewBooks;
      const refresh = this.overviewBookKind ? async () => {
        if (results !== this.overviewBooks) return;
        await Promise.all([this.refreshOverview(),
          generation === this.bookDetailEpoch ? this.showItem(id, false) : undefined]);
      } : undefined;
      await this.showJob(job.job_id, 30, refresh);
      return `媒体复查已排队 · ${job.job_id}`;
    })));
    if (focus) {
      const panel = section.closest("details");
      if (panel) panel.open = true;
      heading.focus();
    }
    return "已读取书目";
  }

  private metadataForm(book: Item): HTMLElement {
    const form = node("form");
    const choices = new Map<string, { input: HTMLInputElement | HTMLTextAreaElement; action: HTMLSelectElement }>();
    for (const [key, title] of Object.entries(fields)) {
      const input = key === "description" ? node("textarea") : node("input");
      input.value = listFormat(book.fields[key]);
      const action = menu({ lock: "保存并锁定", clear: "解锁并恢复来源" }, "保持");
      form.append(field(title, input), field(`${title}操作`, action));
      choices.set(key, { input, action });
    }
    const save = node("button", "保存字段处理");
    form.append(save);
    form.onsubmit = event => {
      event.preventDefault();
      void this.run(save, async () => {
        const changes: Record<string, string | string[] | null> = {};
        const clear_overrides: string[] = [];
        for (const [key, { input, action }] of choices) {
          if (action.value === "lock") changes[key] = key === "title" ? input.value.trim()
            : key === "description" ? input.value.trim() || null : input.value.split(/[、,]/).map(s => s.trim()).filter(Boolean);
          if (action.value === "clear") clear_overrides.push(key);
        }
        if (!Object.keys(changes).length && !clear_overrides.length) return "请为要处理的字段选择操作";
        await this.request(`/items/${book.item_id}/metadata`, "PATCH", {
          expected_revision: book.revision, fields: changes, clear_overrides,
        }, crypto.randomUUID());
        await this.showItem(book.item_id);
        this.bookDetail.querySelector("details")!.open = true;
        return "元数据已保存";
      });
    };
    return form;
  }

  private batchForm(target: HTMLElement): void {
    const library = this.library.value;
    const selected = [...this.selected.values()];
    if (!selected.length) { target.textContent = "请选择要处理的书目"; return; }
    const tags = node("input");
    const filter = new URLSearchParams(this.filters).toString();
    const form = node("form");
    const validate = node("button", "生成批量预览");
    const result = node("div");
    form.append(field("新标签（用顿号分隔，留空清除）", tags), validate);
    target.replaceChildren(node("p", `已选 ${selected.length} 本`), form, result);
    form.onsubmit = event => {
      event.preventDefault();
      void this.run(validate, async () => {
        const preview = await this.request<Preview>("/operations/batches", "POST", {
          library_id: library, filter,
          selected: selected.map(book => ({ item_id: book.item_id, revision: book.revision })),
          tags: tags.value.split(/[、,]/).map(s => s.trim()).filter(Boolean),
        });
        const rows = node("ul");
        for (const entry of preview.snapshot.targets) rows.append(node("li", `${entry.title} · ${entry.item_id} · 修订 ${entry.revision}`));
        const confirm = control("确认提交后台批量工作", button => void this.run(button, async () => {
          const job = await this.request<Job>(`/operations/batches/${preview.preview_id}/submit`, "POST");
          await this.showJob(job.job_id, 30);
          return `批量工作已提交 · ${job.job_id}`;
        }));
        result.replaceChildren(node("p", `范围 ${preview.count} 本 · ${time(preview.expires_at)} 到期 · 新标签 ${preview.snapshot.tags.join("、") || "清空"}`),
          rows, confirm, control("关闭批量预览", () => target.replaceChildren()));
        return "批量对象与修订已固定";
      });
    };
  }

  private makeJobs(): void {
    this.jobs = details("任务与失败媒体");
    this.jobs.className = "disclosure";
    this.jobDetail = node("section");
    this.jobInput = node("input");
    this.jobInput.maxLength = 36;
    const queue = node("div");
    queue.className = "operations-jobs";
    const filter = menu(types, "所有任务");
    const state = menu(Object.fromEntries(["queued", "running", "retry_wait", "failed", "cancelled", "succeeded"].map(key => [key, label(key)])), "所有状态");
    const form = node("form");
    form.className = "form-grid";
    const read = node("button", "查看指定任务");
    form.append(field("任务编号", this.jobInput), read);
    form.onsubmit = event => {
      event.preventDefault();
      void this.run(read, async () => {
        if (!uuid.test(this.jobInput.value.trim())) return "请输入有效的任务编号";
        await this.showJob(this.jobInput.value.trim(), 30);
        return "已读取任务";
      });
    };
    const filters = node("div");
    filters.className = "form-grid";
    filters.append(field("任务类型", filter), field("任务状态", state),
      control("加载任务", button => void this.run(button, () => this.loadJobs(filter.value, state.value))));
    this.jobs.append(filters, form, queue, this.jobDetail);
    if (this.admin) this.jobs.append(control("清理可重建派生缓存", button => void this.run(button, async () => {
      if (!confirm("提交派生缓存清理？原始音频与听书记录会保留。")) return "已取消";
      const job = await this.request<Job>("/jobs", "POST", { type: "cleanup", scope: "derived_cache" }, crypto.randomUUID());
      await this.showJob(job.job_id, 30);
      return "已提交缓存清理";
    })));
    this.body.append(this.jobs);
  }

  private async loadJobs(kind: string, state: string, cursor?: string): Promise<string> {
    const params = new URLSearchParams({ limit: "25" });
    if (kind) params.set("type", kind);
    if (state) params.set("state", state);
    if (cursor) params.set("cursor", cursor);
    const section = this.jobs;
    section.open = true;
    const list = section.querySelector(".operations-jobs")!;
    const result = await this.request<{ items: Job[]; next_cursor: string | null }>(`/jobs?${params}`);
    const rows = node("ul");
    if (!result.items.length) rows.append(node("li", "没有符合条件的任务"));
    for (const job of result.items) {
      const row = node("li");
      row.append(control(`${types[job.type]} · ${job.job_id}`, button => void this.run(button, async () => {
        await this.showJob(job.job_id, 30);
        return "已读取任务";
      })), ` · ${label(job.state)}${job.newest_error_code ? " · " + job.newest_error_code : ""}`);
      rows.append(row);
    }
    list.replaceChildren(rows);
    if (result.next_cursor) list.append(control("更多任务", button => void this.run(button, () => this.loadJobs(kind, state, result.next_cursor!))));
    section.scrollIntoView();
    return `已读取 ${result.items.length} 个任务`;
  }

  private async showJob(id: string, remaining = 0, onSuccess?: () => Promise<void>): Promise<void> {
    const epoch = ++this.jobEpoch;
    const target = this.jobDetail;
    this.jobs.open = true;
    this.jobInput.value = id;
    const job = await this.request<Job>(`/jobs/${id}`);
    if (epoch !== this.jobEpoch || target !== this.jobDetail) return;
    const waiting = ["queued", "running", "retry_wait", "cancel_requested"].includes(job.state);
    const title = node("h4", `${types[job.type]} · ${id}`);
    const counts = job.scan_counts;
    const elapsed = job.started_at ? Math.max(0, (new Date(job.ended_at ?? Date.now()).getTime() - Date.parse(job.started_at)) / 1000) : 0;
    const info = node("p", `${label(job.state)} · ${job.progress.processed}/${job.progress.total ?? "未知"} ${job.progress.unit === "items" ? "本" : job.progress.unit === "files" ? "文件" : "毫秒"} · 尝试 ${job.generation}`);
    info.dataset.state = job.state;
    const refresh = control("刷新任务详情", button => void this.run(button, async () => {
      await this.showJob(id, 0, onSuccess);
      return "任务已更新";
    }));
    target.replaceChildren(title, info, refresh);
    if (job.newest_error_code) target.append(node("p", `最近错误 ${job.newest_error_code}`));
    if (job.type === "scan") target.append(node("p", `枚举 ${counts.enumerated} · 复用探测 ${counts.cache_hits} · 探测 ${counts.probe_calls} · 目录写入 ${counts.catalog_writes}${elapsed > 0 ? ` · ${(job.progress.processed / elapsed).toFixed(1)} 文件/秒` : ""}`));
    if (waiting && job.state !== "cancel_requested" && job.type !== "on_demand") target.append(control("取消此任务", button => void this.run(button, async () => {
      const current = await this.request<Job>(`/jobs/${id}/cancel`, "POST");
      await this.showJob(id, 30, onSuccess);
      return `取消结果 · ${label(current.state)}`;
    })));
    if (["failed", "cancelled"].includes(job.state) && job.type !== "catalog_batch") target.append(control("重试此任务", button => void this.run(button, async () => {
      const next = await this.request<Job>(`/jobs/${id}/retry`, "POST", undefined, crypto.randomUUID());
      await this.showJob(next.job_id, 30, onSuccess);
      return `重试已提交 · ${next.job_id}`;
    })));
    if (job.type === "catalog_batch") {
      const batch = await this.request<Batch>(`/operations/batches/${id}`);
      if (epoch !== this.jobEpoch) return;
      const results = new Map(batch.results.map(row => [row.item_id, row]));
      const list = node("ul");
      for (const item of batch.snapshot.targets) {
        const result = results.get(item.item_id);
        list.append(node("li", `${item.title} · ${item.item_id} · 原修订 ${item.revision} · ${result ? label(result.state) + (result.revision === null ? "" : `，当前修订 ${result.revision}`) : "未处理"}`));
      }
      target.append(list);
      if (!waiting && batch.snapshot.targets.some(item => !results.has(item.item_id) || results.get(item.item_id)?.state === "authorization_changed")) {
        target.append(control("重试未处理项", button => void this.run(button, async () => {
          const next = await this.request<Job>(`/operations/batches/${id}/retry`, "POST", undefined, crypto.randomUUID());
          await this.showJob(next.job_id, 30);
          return `批量重试已提交 · ${next.job_id}`;
        })));
      }
    }
    const evidence = details("执行记录与媒体诊断");
    const execution = node("div");
    evidence.append(control("读取执行记录", button => void this.run(button, async () => {
      const attempts = await this.request<{ items: Attempt[] }>(`/jobs/${id}/attempts`);
      const list = node("ul");
      const roots = node("div");
      for (const attempt of attempts.items) {
        const row = node("li",
          `代次 ${attempt.generation} · ${attempt.outcome ? label(attempt.outcome) : "进行中"} · ${attempt.error_code ?? "无错误"} · ${attempt.processes_reaped ? "已回收" : "等待回收"}`);
        if (job.type === "scan") row.append(control(`查看代次 ${attempt.generation} 的媒体诊断`, button => void this.run(button,
          () => this.showScanRoots(roots, id, attempt.generation))));
        list.append(row);
      }
      if (!list.children.length) list.append(node("li", "暂无执行记录"));
      execution.replaceChildren(list, roots);
      if (job.type === "scan") await this.showScanRoots(roots, id, job.generation || undefined);
      return "执行记录已读取";
    })), execution);
    target.append(evidence);
    if (remaining > 0 && waiting) {
      window.setTimeout(() => {
        if (epoch === this.jobEpoch && target === this.jobDetail && !this.host.hidden && this.jobs.open && !evidence.open) {
          void this.showJob(id, remaining - 1, onSuccess).catch(error => { if (epoch + 1 === this.jobEpoch) this.status.textContent = describeError(error); });
        }
      }, 1200);
    }
    if (job.state === "succeeded") await onSuccess?.();
  }

  private async showScanRoots(target: HTMLElement, job: string, generation?: number, after?: string): Promise<string> {
    const query = new URLSearchParams();
    if (generation !== undefined) query.set("generation", String(generation));
    if (after) query.set("after", after);
    const roots = await this.request<Diagnostics[]>(`/jobs/${job}/diagnostics?${query}`);
    const rows = roots.map(root => {
      const row = node("section");
      const files = node("div");
      row.append(node("p", `扫描根 ${root.root_id} · ${label(root.coverage)} · 代次 ${root.generation} · 已枚举 ${root.walked_entries} 条 / ${root.inventory_slices} 段 · 本代复用 ${root.reused_entries} 条 · 段缓冲峰值 ${root.enumeration_buffer_peak} 条`), files);
      this.renderScanFiles(files, job, root);
      return row;
    });
    target.replaceChildren(...rows);
    if (!rows.length) target.append(node("p", "暂无扫描根记录"));
    if (after) target.append(control("回到扫描根首页", button => void this.run(button, () => this.showScanRoots(target, job, generation))));
    const last = roots.at(-1);
    if (last?.more_roots) target.append(control("下一页扫描根", button => void this.run(button,
      () => this.showScanRoots(target, job, last.generation, last.root_id))));
    return "扫描根已读取";
  }

  private renderScanFiles(target: HTMLElement, job: string, root: Diagnostics, after = 0): void {
    const list = node("ul");
    for (const file of root.files) list.append(node("li", `${file.path} · ${file.code}`));
    target.replaceChildren(list.children.length ? list : node("p", "本页无媒体诊断"));
    const load = async (offset: number) => {
      const query = new URLSearchParams({ generation: String(root.generation), root_id: root.root_id });
      if (offset > 0) query.set("file_after", String(offset));
      const [page] = await this.request<Diagnostics[]>(`/jobs/${job}/diagnostics?${query}`);
      if (!page) throw new Error("扫描根记录已不可用");
      this.renderScanFiles(target, job, page, offset);
      return "媒体诊断已读取";
    };
    if (after > 0) target.append(control("上一页媒体诊断", button => void this.run(button, () => load(Math.max(0, after - 50)))));
    if (root.next_file_after !== null) target.append(control("下一页媒体诊断", button => void this.run(button, () => load(root.next_file_after!))));
  }

  private makeInbox(): void {
    const section = this.feedback;
    const state = menu({ unresolved: "未结反馈", ...feedbackStates }, "全部处理状态");
    const category = menu(categories, "全部反馈类型");
    const item = node("input");
    item.maxLength = 36;
    const form = node("form");
    form.className = "form-grid";
    const read = node("button", "筛选反馈");
    const list = node("div");
    list.setAttribute("aria-label", "反馈筛选结果");
    let active = new URLSearchParams();
    let request = 0;
    const load = async (after?: string) => {
      const generation = ++request;
      const query = new URLSearchParams(active);
      if (after) query.set("after", after);
      const feedback = await this.request<AdminFeedback[]>(`/admin/feedback?${query}`);
      if (section !== this.feedback || !section.isConnected || generation !== request) return "";
      const rows = node("ul");
      if (!feedback.length) rows.append(node("li", "暂无符合条件的反馈"));
      for (const row of feedback) {
        const entry = node("li");
        entry.append(control(`${row.feedback_id} · ${categories[row.category]} · ${feedbackStates[row.status]}`,
          button => void this.run(button, () => this.openFeedback(row.feedback_id, load))), ` · ${row.title ?? "一般反馈"} · ${time(row.created_at)}`);
        rows.append(entry);
      }
      list.replaceChildren(rows);
      if (feedback.length === 50) list.append(control("更多反馈记录", button => void this.run(button, () => load(feedback.at(-1)?.feedback_id))));
      return `已读取 ${feedback.length} 条反馈`;
    };
    form.append(field("处理状态", state), field("反馈类型", category), field("关联书目编号", item), read);
    form.onsubmit = event => {
      event.preventDefault();
      void this.run(read, async () => {
        if (item.value && !uuid.test(item.value)) return "请输入有效的关联书目编号";
        active = new URLSearchParams();
        if (item.value) active.set("item_id", item.value);
        if (state.value) active.set("status", state.value);
        if (category.value) active.set("category", category.value);
        return load();
      });
    };
    this.locatePendingFeedback = () => {
      state.value = "unresolved";
      category.value = "";
      item.value = "";
      active = new URLSearchParams({ status: "unresolved" });
      this.feedbackDetailEpoch++;
      this.feedbackDetail.replaceChildren();
      list.replaceChildren();
      section.open = true;
      section.querySelector("summary")?.focus();
      return load();
    };
    section.append(form, list, this.feedbackDetail);
  }

  private async openFeedback(id: string, refreshList: () => Promise<string>): Promise<string> {
    const section = this.feedbackDetail;
    const generation = ++this.feedbackDetailEpoch;
    const row = await this.request<AdminFeedback>(`/admin/feedback/${id}`);
    if (section !== this.feedbackDetail || !section.isConnected || generation !== this.feedbackDetailEpoch) return "";
    section.replaceChildren(node("h4", `反馈 ${id}`), node("p", row.message), node("p", [
      row.source, row.title, row.media_version_id, row.error_code, row.related_request_id,
    ].filter(Boolean).join(" · ")));
    if (row.reply) section.append(node("p", `已有回复：${row.reply}`));
    if (row.item_id) section.append(control("查看关联书目", button => void this.run(button, () => this.showItem(row.item_id!))));
    if (row.job_id) section.append(control("查看关联任务", button => void this.run(button, async () => {
      await this.showJob(row.job_id!);
      return "已读取关联任务";
    })));
    const delivery = details("外发通知记录");
    const history = node("div");
    delivery.append(control("读取外发通知记录", button => void this.run(button,
      () => this.showDeliveries(history, id))), history);
    section.append(delivery);
    const form = node("form");
    const state = menu(feedbackStates, "选择状态");
    state.required = true;
    state.value = row.status;
    const reply = node("textarea");
    reply.maxLength = 2000;
    const snippets: Record<string, string> = {
      received: "已收到反馈，正在核对书目和媒体。",
      fixed: "已核对并完成处理。请刷新后重试，若仍有问题请告知。",
      dispute: "已收到内容争议，正在核查。",
    };
    const template = menu({ received: "确认受理", fixed: "已修复", dispute: "争议核查" }, "选择回复模板");
    template.onchange = () => { if (template.value) reply.value = snippets[template.value]; };
    const job = node("input");
    job.maxLength = 36;
    job.value = row.job_id ?? "";
    const send = node("button", "保存处理与回复");
    form.append(field("处理状态", state), field("回复模板", template), field("用户可见回复", reply), field("关联任务编号", job), send);
    form.onsubmit = event => {
      event.preventDefault();
      void this.run(send, async () => {
        if (job.value.trim() && !uuid.test(job.value.trim())) return "请输入有效的关联任务编号";
        const saved = await this.request<AdminFeedback>(`/admin/feedback/${id}`, "PUT", {
          revision: row.revision, status: state.value, reply: reply.value.trim() || null, job_id: job.value.trim() || null,
        });
        if (section !== this.feedbackDetail || !section.isConnected) return "反馈处理已保存";
        const refresh = generation === this.feedbackDetailEpoch ? this.openFeedback(id, refreshList) : undefined;
        const updateOverview = this.overview.querySelector(".operations-overview-data")
          && (saved.status === "resolved") !== (row.status === "resolved");
        await Promise.all([refresh, saved.status !== row.status ? refreshList() : undefined,
          updateOverview ? this.loadOverview() : undefined]);
        return "反馈处理已保存";
      });
    };
    section.append(form);
    section.scrollIntoView();
    return "反馈详情已读取";
  }

  private async showDeliveries(target: HTMLElement, feedback: string, before?: number): Promise<string> {
    const rows = await this.request<Deliveries>(`/admin/feedback/${feedback}/deliveries${before === undefined ? "" : `?before=${before}`}`);
    const list = node("ul");
    for (const row of rows.items) {
      const entry = node("li", `反馈修订 ${row.feedback_revision} · ${label(row.state)} · 尝试 ${row.attempts} · ${row.error_code ?? "无错误"}`);
      if (["failed", "capacity"].includes(row.state)) entry.append(control("重新排队通知", button => void this.run(button, async () => {
        await this.request(`/admin/notification-deliveries/${row.notification_id}/retry`, "POST");
        await this.showDeliveries(target, feedback, before);
        return "通知已重新排队";
      })));
      list.append(entry);
    }
    if (!list.children.length) list.append(node("li", "暂无外发记录"));
    target.replaceChildren(list);
    if (before !== undefined) target.append(control("回到最新外发记录", button => void this.run(button, () => this.showDeliveries(target, feedback))));
    if (rows.next_before !== null) target.append(control("更早的外发记录", button => void this.run(button,
      () => this.showDeliveries(target, feedback, rows.next_before!))));
    return "外发通知记录已读取";
  }
}
