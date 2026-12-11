import { ApiError, authorized, type Identity } from "./api.js";
import { Sessions, type BranchMode, type Position, type Session, type SessionCreation } from "./session.js";

type Action = "play" | "pause" | "seek" | "stop" | "listen";

interface Event {
  event_id: string;
  session_id: string;
  device_id: string;
  item_id: string;
  media_version_id: string;
  sequence: number;
  position: Position;
  client_at: string;
  action: Action;
  interval_start?: Position;
  listened_ms?: number;
}

interface Batch {
  batch_id: string;
  branch_id: string;
  base_revision: number;
  events: Event[];
}

const batchBudget = 4096;
const batchEventLimit = 40;
const utf8 = new TextEncoder();

function hex(bytes: ArrayBuffer): string {
  return Array.from(new Uint8Array(bytes), value => value.toString(16).padStart(2, "0")).join("");
}


interface Receipt {
  batch_id: string;
  branch_id: string;
  durable: true;
  base_revision: number;
  request_sha256: string;
  outcome: "applied" | "history_only" | "conflict_pending";
  next_base_revision: number | null;
  accepted_through_sequence: number;
  event_ids: string[];
  conflict_id?: string;
}

interface Record {
  session: Session;
  last: Position;
  next: number;
  base: number;
  queued: Event[];
  batch?: Batch;
  batchRetry?: { batchId: string; generation: string; notBefore: number; delayMs: number };
  conflict?: string;
  finished?: boolean;
  closed?: boolean;
  discarded?: boolean;
  receiptArchived?: boolean;
}

type BatchRetryDeadlines = Map<string, { batchId: string; generation?: string; at: number }>;

export class Sync {
  private readonly owner: string;
  private readonly branches = new Map<string, Branch>();
  private readonly batchRetries: BatchRetryDeadlines = new Map();
  private readonly signal = new AbortController();
  private readonly queueChanges = new EventTarget();
  private readonly timer: number;
  private readonly sessions: Sessions;
  private readonly cancellations = new Map<string, SessionCreation>();
  private cancelling?: Promise<void>;

  constructor(readonly identity: Identity, private readonly report: (item: string, message: string) => void) {
    this.owner = `audnext:playback:${identity.user_id}:${identity.device.device_id}:`;
    this.sessions = new Sessions(identity);
    const resume = (immediate: boolean) => {
      void this.resumeAll(immediate);
      this.flushCancellations();
    };
    window.addEventListener("online", () => resume(true), { signal: this.signal.signal });
    window.addEventListener("storage", event => {
      if (event.key === null || event.key.startsWith(this.owner + "branch:")) this.notifyQueueChanged();
    }, { signal: this.signal.signal });
    this.timer = window.setInterval(() => resume(false), 3500);
    resume(false);
  }

  private cancelKey(key: string): string {
    return this.owner + "cancel-create:" + key;
  }

  cancelCreation(command: SessionCreation): void {
    const key = this.cancelKey(command.key);
    this.cancellations.set(key, command);
    try {
      localStorage.setItem(key, JSON.stringify(command));
    } catch {
      this.report(command.body.item_id, "浏览器未能保存撤回记录，当前页面会继续重试");
    }
    this.flushCancellations();
  }

  private flushCancellations(): void {
    if (this.signal.signal.aborted) return;
    this.cancelling ??= this.drainCancellations().catch(() => {
      this.report("", "无法读取浏览器保存的撤回记录");
    }).finally(() => { this.cancelling = undefined; });
  }

  private async drainCancellations(): Promise<void> {
    for (const key of Object.keys(localStorage)) {
      if (!key.startsWith(this.cancelKey("")) || this.cancellations.has(key)) continue;
      const raw = localStorage.getItem(key);
      if (raw) this.cancellations.set(key, JSON.parse(raw) as SessionCreation);
    }
    for (const [key, command] of this.cancellations) {
      try {
        await this.sessions.cancelCreation(command, this.signal.signal);
        localStorage.removeItem(key);
        this.cancellations.delete(key);
      } catch {
        if (this.signal.signal.aborted) return;
        this.report(command.body.item_id, "播放撤回待确认，连接恢复后将重试");
      }
    }
  }

  private key(session: Session): string {
    return this.owner + "branch:" + session.branch_id;
  }

  private records(): [string, Record][] {
    const records: [string, Record][] = [];
    for (let index = 0; index < localStorage.length; index++) {
      const key = localStorage.key(index);
      if (!key?.startsWith(this.owner + "branch:")) continue;
      const raw = localStorage.getItem(key);
      if (!raw) continue;
      records.push([key, JSON.parse(raw) as Record]);
    }
    return records;
  }

  drafts(): Record[] {
    return this.records().map(([, record]) => record)
      .filter(record => record.queued.length || record.conflict);
  }

  hasUnconfirmedProgress(): boolean {
    try {
      return this.drafts().length > 0;
    } catch {
      // An unreadable local journal must not prevent sign-out or count as confirmed.
      return true;
    }
  }

  private pendingFinished(item: string): [string, Record][] {
    // A confirmed conflict can only advance after resolution. Until then the
    // service's current position remains authoritative for a new session.
    return this.records().filter(([, record]) =>
      record.session.item_id === item && record.finished && record.queued.length > 0 && !record.conflict
      && record.session.branch_mode !== "history_only");
  }

  private notifyQueueChanged(): void {
    this.queueChanges.dispatchEvent(new Event("change"));
  }

  waitForFinished(item: string, cancel: AbortSignal, explicitStart: boolean): Promise<void> | undefined {
    const signal = AbortSignal.any([cancel, this.signal.signal]);
    const expired = ([, record]: [string, Record]) => Date.parse(record.session.sync_deadline_at) <= Date.now();
    const unfinished = () => this.pendingFinished(item).filter(record => !explicitStart || !expired(record));
    signal.throwIfAborted();
    if (!unfinished().length) return;

    return new Promise((resolve, reject) => {
      const cleanup = () => {
        signal.removeEventListener("abort", aborted);
        this.queueChanges.removeEventListener("change", check);
      };
      const aborted = () => {
        cleanup();
        reject(signal.reason);
      };
      const check = () => {
        try {
          const pending = unfinished();
          if (pending.some(expired)) {
            throw new Error("上一段播放尚未确认，同步期限已过。请选择起播位置");
          }
          if (pending.length === 0) {
            cleanup();
            resolve();
          }
        } catch (error) {
          cleanup();
          reject(error);
        }
      };
      signal.addEventListener("abort", aborted, { once: true });
      this.queueChanges.addEventListener("change", check);
      check();
      void this.resumeAll(false, item);
    });
  }

  async resume(item: string): Promise<Branch | undefined> {
    const records = this.records().reverse().filter(([, record]) =>
      record.session.item_id === item && !record.discarded && !record.receiptArchived && !record.finished && !record.conflict
      && record.session.branch_mode !== "history_only"
      && Date.parse(record.session.sync_deadline_at) > Date.now());
    for (const [key] of records) {
      const branch = await this.claim(key);
      if (branch && !branch.finished && !branch.conflict && !branch.historyOnly) return branch;
    }
  }

  async add(session: Session): Promise<Branch> {
    const branch = await this.claim(this.key(session), {
      session, last: session.start_position, next: 1, base: session.initial_base_revision, queued: [],
    });
    if (!branch) throw new Error("此播放会话已在另一个标签页使用");
    branch.persist();
    return branch;
  }

  private claim(key: string, initial?: Record): Promise<Branch | undefined> {
    if (this.signal.signal.aborted) return Promise.resolve(undefined);
    const existing = this.branches.get(key);
    if (existing) return Promise.resolve(existing);
    return new Promise((resolve, reject) => {
      void navigator.locks.request(key, { ifAvailable: true }, lock => {
        if (!lock || this.signal.signal.aborted) { resolve(undefined); return; }
        const raw = localStorage.getItem(key);
        const record = raw ? JSON.parse(raw) as Record : initial;
        if (!record) { resolve(undefined); return; }
        return new Promise<void>(release => {
          const close = () => {
            this.branches.delete(key);
            this.signal.signal.removeEventListener("abort", close);
            release();
          };
          const branch = new Branch(key, record, this.identity, this.signal.signal, (item, message) => {
            this.notifyQueueChanged();
            this.report(item, message);
          }, close, this.batchRetries);
          this.branches.set(key, branch);
          this.signal.signal.addEventListener("abort", close, { once: true });
          resolve(branch);
        });
      }).catch(reject);
    });
  }

  private async resumeAll(immediate: boolean, item?: string): Promise<void> {
    try {
      // Matching entries survive until the lock holder consumes the wait. Otherwise
      // a reclaim after a backward clock correction could restore an expired wait.
      const now = performance.now();
      for (const [key, retry] of this.batchRetries) {
        if (retry.at > now) continue;
        const raw = localStorage.getItem(key);
        const stored = raw ? JSON.parse(raw) as Record : undefined;
        if (stored?.batch?.batch_id !== retry.batchId || stored.batchRetry?.generation !== retry.generation) {
          this.batchRetries.delete(key);
        }
      }
      const records = item === undefined ? this.records() : this.pendingFinished(item);
      for (const [key, record] of records) {
        if (record.discarded || record.receiptArchived
            || (record.finished && record.closed && !record.queued.length && !record.conflict)) continue;
        const branch = await this.claim(key);
        if (branch) void branch.flush(immediate);
      }
    } catch {
      this.report("", "无法读取浏览器保存的同步队列");
    }
  }

  dispose(): void {
    clearInterval(this.timer);
    this.signal.abort();
    this.batchRetries.clear();
  }
}

const maxBatchRetryMs = 86_400_000;

export class Branch {
  private sending?: Promise<void>;
  private delay = 1000;
  private automaticRetryAt = 0;
  private batchRetryAt = 0;
  private batchUnavailable = false;
  private byteBudget = batchBudget;
  private eventLimit = batchEventLimit;
  private conflictPollAt = 0;

  constructor(private readonly key: string, private record: Record, private readonly identity: Identity,
      private readonly signal: AbortSignal, private readonly report: (item: string, message: string) => void,
      private readonly release: () => void, private readonly batchRetries: BatchRetryDeadlines = new Map()) {
    const live = batchRetries.get(key);
    const retry = record.batchRetry;
    if (live && live.batchId === record.batch?.batch_id && live.generation === retry?.generation) {
      this.batchRetryAt = live.at;
      return;
    }
    if (live) batchRetries.delete(key);
    if (record.batch && retry?.batchId === record.batch.batch_id
        && typeof retry.generation === "string"
        && Number.isSafeInteger(retry.notBefore) && Number.isInteger(retry.delayMs)
        && retry.delayMs >= 1000 && retry.delayMs <= maxBatchRetryMs) {
      const now = performance.now();
      const remaining = Math.max(0, Math.min(retry.delayMs, retry.notBefore - Date.now()));
      this.batchRetryAt = now + remaining;
      batchRetries.set(key, { batchId: retry.batchId, generation: retry.generation, at: this.batchRetryAt });
    }
  }

  get discarded(): boolean { return this.record.discarded === true; }

  get receiptArchived(): boolean { return this.record.receiptArchived === true; }

  get session(): Session { return this.record.session; }
  get last(): Position { return this.record.last; }
  get hasProgressEvents(): boolean { return this.record.next > 1; }
  get finished(): boolean { return this.record.finished === true; }
  get conflict(): string | undefined { return this.record.conflict; }
  get historyOnly(): boolean { return this.session.branch_mode === "history_only"; }

  persist(record = this.record): void {
    this.signal.throwIfAborted();
    localStorage.setItem(this.key, JSON.stringify(record));
    if (record.batch?.batch_id !== this.record.batch?.batch_id || record.receiptArchived) {
      this.batchRetries.delete(this.key);
      this.batchRetryAt = 0;
    } else {
      const live = this.batchRetries.get(this.key);
      if (live) live.generation = record.batchRetry?.generation;
    }
    this.record = record;
  }

  refresh(session: Session): void {
    this.persist({ ...this.record, session: this.historyOnly ? { ...session, branch_mode: "history_only" } : session });
  }

  add(action: Action, position: Position, listenedMs?: number): void {
    if (this.record.discarded) throw new Error("此分支的草稿已清除，请重新开始播放");
    if (this.record.queued.length >= 3500) throw new Error("同步队列已满。联网确认后可继续播放");
    const sequence = this.record.next;
    const { session_id, device_id, item_id, media_version_id } = this.session;
    const event: Event = {
      event_id: crypto.randomUUID(), session_id, device_id, item_id, media_version_id,
      sequence, position, client_at: new Date().toISOString(), action,
      ...(listenedMs === undefined ? {} : { listened_ms: listenedMs, interval_start: this.last }),
    };
    this.persist({ ...this.record, queued: [...this.record.queued, event], last: position, next: sequence + 1 });
    if (this.record.queued.length === 1 && !this.conflict && !this.receiptArchived) {
      this.report(this.session.item_id, "进度已暂存，等待同步确认");
    }
  }

  finish(): void {
    this.persist({ ...this.record, finished: true });
    if (this.record.queued.length && !this.record.conflict && !this.record.receiptArchived) {
      this.report(this.session.item_id, "进度已暂存，正在保存到服务器");
    }
    void this.flush(true);
  }

  flush(force = false): Promise<void> {
    const now = performance.now();
    if (this.signal.aborted || this.discarded || this.receiptArchived || now < this.batchRetryAt
        || (!force && now < this.automaticRetryAt)) return Promise.resolve();
    if (this.sending) return this.sending;
    this.batchUnavailable = false;
    this.sending = this.drain().then(() => {
      this.delay = 1000;
      this.automaticRetryAt = 0;
    }).catch(error => {
      if (this.signal.aborted) return;
      if (error instanceof ApiError && error.code === "SYNC_RECEIPT_EXPIRED") {
        this.persist({ ...this.record, receiptArchived: true });
        this.report(this.session.item_id, "批次收据已归档，未确认草稿保留，可在资料页导出");
        return;
      }
      const wait = !this.batchUnavailable && error instanceof ApiError ? error.retryAfter * 1000 : 0;
      this.automaticRetryAt = performance.now() + Math.max(wait, this.delay);
      this.delay = Math.min(this.delay * 2, 60_000);
      this.report(this.session.item_id, error instanceof ApiError && error.status === 410
        ? "进度补传期限已过，原草稿可在资料页导出"
        : error instanceof Error && !(error instanceof TypeError) && !(error instanceof DOMException)
          ? error.message : "进度已暂存，将在连接恢复后重试");
    }).finally(() => {
      this.sending = undefined;
    });
    return this.sending;
  }

  private async recoverConflict(): Promise<void> {
    if (!this.conflict || Date.now() < this.conflictPollAt) return;
    this.conflictPollAt = Date.now() + 10_000;
    const candidate = await authorized<{ resolution: { branch_mode: BranchMode; next_base_revision: number } | null }>(
      this.identity, `/sync/conflicts/${this.conflict}`, "GET", undefined, undefined, this.signal);
    if (!candidate.resolution) return;
    const { branch_mode, next_base_revision } = candidate.resolution;
    this.persist({ ...this.record, conflict: undefined, base: next_base_revision,
      session: { ...this.session, branch_mode } });
    this.report(this.session.item_id, branch_mode === "history_only" ? "冲突已解决。继续播放将从当前续播位置新建会话" : "冲突已解决");
  }

  private async drain(): Promise<void> {
    if (this.record.batchRetry) this.persist({ ...this.record, batchRetry: undefined });
    this.batchRetries.delete(this.key);
    this.batchRetryAt = 0;
    const item = this.session.item_id;
    await this.recoverConflict();
    while (this.record.queued.length && !this.record.conflict && !this.signal.aborted) {
      const saved = this.record.batch;
      const batch = saved ?? this.batch(this.record.queued);
      if (!saved && Date.parse(this.session.sync_deadline_at) <= Date.now()) {
        throw new Error("进度补传期限已过，原草稿可在资料页导出");
      }
      if (!saved) this.persist({ ...this.record, batch });
      const receipt = await this.send(batch, Boolean(saved));
      if (!receipt) {
        // Only a definitive size rejection with no receipt permits a new batch
        // ID. Every event remains queued with its original ID and sequence.
        this.persist({ ...this.record, batch: this.batch(batch.events), batchRetry: undefined });
        continue;
      }
      const last = batch.events[batch.events.length - 1].sequence;
      const canonical = JSON.stringify(batch, (_, value: unknown) =>
        value !== null && typeof value === "object" && !Array.isArray(value)
          ? Object.fromEntries(Object.entries(value).sort(([a], [b]) => a < b ? -1 : a > b ? 1 : 0))
          : value);
      const digest = hex(await crypto.subtle.digest("SHA-256", utf8.encode(canonical)));
      if (receipt.durable !== true || receipt.base_revision !== batch.base_revision || receipt.request_sha256 !== digest
          || receipt.batch_id !== batch.batch_id || receipt.branch_id !== batch.branch_id
          || receipt.accepted_through_sequence !== last
          || receipt.event_ids.length !== batch.events.length
          || batch.events.some((event, index) => event.event_id !== receipt.event_ids[index])) {
        throw new Error("同步确认与本地批次不一致");
      }
      this.persist({ ...this.record, batch: undefined, batchRetry: undefined, conflict: receipt.conflict_id,
        session: receipt.outcome === "history_only" ? { ...this.session, branch_mode: "history_only" } : this.session,
        queued: this.record.queued.filter(event => event.sequence > last),
        base: receipt.next_base_revision ?? this.record.base });
      if (receipt.conflict_id) {
        this.report(item, "已保存收听历史。续播位置有冲突，请重新选择起播点");
      } else if (receipt.outcome === "history_only") {
        this.report(item, this.record.queued.length ? "本批收听历史已保存，剩余记录待同步" : "收听历史已保存，续播位置沿用服务器记录");
      } else {
        this.report(item, this.record.queued.length ? "进度已暂存，正在保存到服务器" : "进度已保存");
      }
    }
    if (this.record.finished && !this.record.closed) {
      await new Sessions(this.identity).close(this.session, this.signal);
      this.persist({ ...this.record, closed: true });
    }
    if (this.record.finished && this.record.closed && !this.record.conflict && this.record.queued.length === 0) {
      localStorage.removeItem(this.key);
      this.release();
    }
  }

  private batch(events: Event[]): Batch {
    const batch: Batch = {
      batch_id: crypto.randomUUID(), branch_id: this.session.branch_id,
      base_revision: this.record.base, events: [],
    };
    let bytes = utf8.encode(JSON.stringify(batch)).length;
    for (const event of events.slice(0, this.eventLimit)) {
      const extra = utf8.encode(JSON.stringify(event)).length + (batch.events.length ? 1 : 0);
      if (batch.events.length && bytes + extra > this.byteBudget) break;
      batch.events.push(event);
      bytes += extra;
    }
    return batch;
  }

  private async receipt(batch: Batch): Promise<Receipt | undefined> {
    try {
      return await authorized(this.identity, `/sync/batches/${batch.batch_id}`, "GET", undefined, undefined,
        this.signal, this.rememberBatchRetry);
    } catch (error) {
      if (!(error instanceof ApiError) || error.status !== 404) throw error;
    }
  }

  private readonly rememberBatchRetry = (response: Response): void => {
    if (response.status !== 503 || this.signal.aborted) return;
    this.batchUnavailable = true;
    const header = response.headers.get("Retry-After")?.trim();
    if (!header || !/^\d+$/.test(header)) return;
    const delayMs = Number(header) * 1000;
    if (delayMs < 1000 || delayMs > maxBatchRetryMs) return;
    const batch = this.record.batch;
    if (!batch) return;
    // Store the deadline with the saved batch before reading the error body.
    this.batchRetryAt = performance.now() + delayMs;
    const generation = crypto.randomUUID();
    this.batchRetries.set(this.key, { batchId: batch.batch_id, generation: this.record.batchRetry?.generation, at: this.batchRetryAt });
    this.record = { ...this.record, batchRetry: { batchId: batch.batch_id, generation, notBefore: Date.now() + delayMs, delayMs } };
    this.persist();
  };

  private async send(batch: Batch, known: boolean): Promise<Receipt | undefined> {
    if (known) {
      const receipt = await this.receipt(batch);
      if (receipt) return receipt;
      await new Sessions(this.identity).get(this.session, this.signal);
    }
    try {
      return await authorized(this.identity, "/sync/batches", "POST", batch, undefined, this.signal, this.rememberBatchRetry);
    } catch (error) {
      if (!(error instanceof ApiError) || batch.events.length === 1) throw error;
      if (error.status === 413) {
        this.byteBudget = Math.min(this.byteBudget, Math.floor(utf8.encode(JSON.stringify(batch)).length / 2));
      } else if (error.status === 429 && error.reason === "sync_batch" && Number.isInteger(error.limit)
          && error.limit! > 0 && error.limit! < batch.events.length) {
        this.eventLimit = Math.min(this.eventLimit, error.limit!);
      } else {
        throw error;
      }
      return this.receipt(batch);
    }
  }
}
