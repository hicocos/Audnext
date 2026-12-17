import { anySignal, checkAbort } from "./abort";
import { ApiError, authorized } from "./api";
import { Sessions, type BranchMode, type Session, type SessionCreation } from "./session";
import type { Identity, Position } from "./types";

export type SyncAction = "play" | "pause" | "seek" | "stop" | "listen";

interface SyncEvent {
  event_id: string;
  session_id: string;
  device_id: string;
  item_id: string;
  media_version_id: string;
  sequence: number;
  position: Position;
  client_at: string;
  action: SyncAction;
  interval_start?: Position;
  listened_ms?: number;
}

interface Batch {
  batch_id: string;
  branch_id: string;
  base_revision: number;
  events: SyncEvent[];
}

const batchBudget = 4096;
const batchEventLimit = 40;
const utf8 = new TextEncoder();

function hex(bytes: ArrayBuffer): string {
  return Array.from(new Uint8Array(bytes), (value) => value.toString(16).padStart(2, "0")).join("");
}

interface SyncReceipt {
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

interface BranchRecord {
  session: Session;
  last: Position;
  next: number;
  base: number;
  queued: SyncEvent[];
  batch?: Batch;
  batchRetry?: { batchId: string; generation: string; notBefore: number; delayMs: number };
  conflict?: string;
  finished?: boolean;
  closed?: boolean;
  discarded?: boolean;
  receiptArchived?: boolean;
}

type BatchRetryDeadlines = Map<string, { batchId: string; generation?: string; at: number }>;

function needsSync(record: BranchRecord) {
  return (
    !record.discarded &&
    !record.receiptArchived &&
    (record.queued.length > 0 || !!record.conflict || (record.finished && !record.closed))
  );
}

export class Sync {
  private readonly owner: string;
  private readonly branches = new Map<string, Branch>();
  private readonly batchRetries: BatchRetryDeadlines = new Map();
  private readonly signal = new AbortController();
  private readonly queueChanges = new EventTarget();
  private timer?: number;
  private readonly sessions: Sessions;
  private readonly cancellations = new Map<string, SessionCreation>();
  private cancelling?: Promise<void>;
  private scanCancellations = true;
  private damaged = false;

  constructor(
    readonly identity: Identity,
    private readonly report: (item: string, message: string) => void,
    private readonly batchLimit: () => number | undefined = () => undefined,
  ) {
    this.owner = `audnext:playback:${identity.user_id}:${identity.device.device_id}:`;
    this.sessions = new Sessions(identity);
    const resume = () => {
      this.scanCancellations = true;
      this.retry(true);
    };
    window.addEventListener("online", resume, { signal: this.signal.signal });
    window.addEventListener(
      "pageshow",
      (event) => {
        if (event.persisted) resume();
      },
      { signal: this.signal.signal },
    );
    window.addEventListener(
      "storage",
      (event) => {
        if (event.key !== null && !event.key.startsWith(this.owner)) return;
        if (!event.key || event.key.startsWith(this.cancelKey(""))) this.scanCancellations = true;
        if (!event.key || event.key.startsWith(this.owner + "branch:")) this.notifyQueueChanged();
        this.schedule();
      },
      { signal: this.signal.signal },
    );
    this.retry(false);
  }

  // Keep the retry cadence for outstanding work, including a branch locked
  // by another tab. A paused session with a confirmed position can sleep.
  private schedule(): void {
    // The online listener wakes saved work immediately. Only suppress the
    // background scan, never an explicit save, close or manual retry.
    if (this.timer !== undefined || this.signal.signal.aborted || !navigator.onLine) return;
    this.timer = window.setTimeout(() => {
      this.timer = undefined;
      if (navigator.onLine) this.retry(false);
    }, 3500);
  }

  private retry(immediate: boolean): void {
    void this.resumeAll(immediate);
    this.flushCancellations();
  }

  private reportDamaged(): void {
    if (!this.damaged) this.report("", "部分本机播放记录无法读取，已保留原记录并继续同步其他进度");
    this.damaged = true;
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
    this.cancelling ??= this.drainCancellations()
      .catch(() => {
        this.reportDamaged();
        this.schedule();
      })
      .finally(() => {
        this.cancelling = undefined;
        if (this.cancellations.size || this.scanCancellations) this.schedule();
      });
  }

  private async drainCancellations(): Promise<void> {
    if (this.scanCancellations) {
      for (const key of Object.keys(localStorage)) {
        if (!key.startsWith(this.cancelKey("")) || this.cancellations.has(key)) continue;
        const raw = localStorage.getItem(key);
        if (!raw) continue;
        try {
          const command = JSON.parse(raw) as SessionCreation;
          if (
            key !== this.cancelKey(command.key) ||
            command.body.device_id !== this.identity.device.device_id
          )
            throw new Error();
          this.cancellations.set(key, command);
        } catch {
          this.reportDamaged();
        }
      }
      this.scanCancellations = false;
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

  private readRecord(key: string, raw: string): BranchRecord | undefined {
    try {
      const record = JSON.parse(raw) as BranchRecord;
      const { session, queued, batch } = record;
      if (
        this.key(session) !== key ||
        session.device_id !== this.identity.device.device_id ||
        !session.session_id ||
        !session.item_id ||
        !Number.isSafeInteger(record.next) ||
        record.next < 1 ||
        !Array.isArray(queued) ||
        queued.some(
          (event) =>
            !event?.event_id ||
            !event.position ||
            !Number.isSafeInteger(event.sequence) ||
            event.session_id !== session.session_id ||
            event.device_id !== session.device_id ||
            event.item_id !== session.item_id,
        ) ||
        (batch &&
          (!Array.isArray(batch.events) ||
            !batch.events.length ||
            batch.branch_id !== session.branch_id ||
            batch.events.some((event, index) => event.event_id !== queued[index]?.event_id)))
      )
        throw new Error();
      return record;
    } catch {
      // Never delete a damaged draft or let it block unrelated books.
      this.reportDamaged();
    }
  }

  private records(): [string, BranchRecord][] {
    const records: [string, BranchRecord][] = [];
    for (let index = 0; index < localStorage.length; index++) {
      const key = localStorage.key(index);
      if (!key?.startsWith(this.owner + "branch:")) continue;
      const raw = localStorage.getItem(key);
      if (!raw) continue;
      const record = this.readRecord(key, raw);
      if (record) records.push([key, record]);
    }
    return records;
  }

  drafts(): BranchRecord[] {
    return this.records()
      .map(([, record]) => record)
      .filter((record) => record.queued.length || record.conflict);
  }

  hasUnconfirmedProgress(): boolean {
    try {
      return this.drafts().length > 0 || this.damaged;
    } catch {
      return true;
    }
  }

  private pendingFinished(item: string): [string, BranchRecord][] {
    return this.records().filter(
      ([, record]) =>
        record.session.item_id === item &&
        record.finished &&
        record.queued.length > 0 &&
        !record.conflict &&
        record.session.branch_mode !== "history_only",
    );
  }

  private notifyQueueChanged(): void {
    this.queueChanges.dispatchEvent(new Event("change"));
  }

  waitForFinished(item: string, cancel: AbortSignal, explicitStart: boolean): Promise<void> | undefined {
    const signal = anySignal([cancel, this.signal.signal]);
    const expired = ([, record]: [string, BranchRecord]) =>
      Date.parse(record.session.sync_deadline_at) <= Date.now();
    const unfinished = () =>
      this.pendingFinished(item).filter((record) => !explicitStart || !expired(record));
    checkAbort(signal);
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
    const records = this.records()
      .reverse()
      .filter(
        ([, record]) =>
          record.session.item_id === item &&
          !record.discarded &&
          !record.receiptArchived &&
          !record.finished &&
          !record.conflict &&
          record.session.branch_mode !== "history_only" &&
          Date.parse(record.session.sync_deadline_at) > Date.now(),
      );
    for (const [key] of records) {
      const branch = await this.claim(key);
      if (branch && !branch.finished && !branch.conflict && !branch.historyOnly) return branch;
    }
  }

  async add(session: Session): Promise<Branch> {
    const branch = await this.claim(this.key(session), {
      session,
      last: session.start_position,
      next: 1,
      base: session.initial_base_revision,
      queued: [],
    });
    if (!branch) throw new Error("此播放会话已在另一个标签页使用");
    branch.persist();
    return branch;
  }

  private claim(key: string, initial?: BranchRecord): Promise<Branch | undefined> {
    if (this.signal.signal.aborted) return Promise.resolve(undefined);
    const existing = this.branches.get(key);
    if (existing) return Promise.resolve(existing);
    return new Promise((resolve, reject) => {
      void navigator.locks
        .request(key, { ifAvailable: true }, (lock) => {
          if (!lock || this.signal.signal.aborted) {
            resolve(undefined);
            return;
          }
          const raw = localStorage.getItem(key);
          const record = raw ? this.readRecord(key, raw) : initial;
          if (!record) {
            resolve(undefined);
            return;
          }
          return new Promise<void>((release) => {
            const close = () => {
              this.branches.delete(key);
              this.signal.signal.removeEventListener("abort", close);
              release();
            };
            const branch = new Branch(
              key,
              record,
              this.identity,
              this.signal.signal,
              (item, message) => {
                this.notifyQueueChanged();
                this.report(item, message);
              },
              close,
              this.batchRetries,
              this.batchLimit,
              () => this.schedule(),
            );
            this.branches.set(key, branch);
            this.signal.signal.addEventListener("abort", close, { once: true });
            resolve(branch);
          });
        })
        .catch(reject);
    });
  }

  private async resumeAll(immediate: boolean, item?: string): Promise<void> {
    try {
      const now = performance.now();
      for (const [key, retry] of this.batchRetries) {
        if (retry.at > now) continue;
        const raw = localStorage.getItem(key);
        let stored: BranchRecord | undefined;
        try {
          stored = raw ? (JSON.parse(raw) as BranchRecord) : undefined;
        } catch {
          this.reportDamaged();
        }
        if (stored?.batch?.batch_id !== retry.batchId || stored.batchRetry?.generation !== retry.generation) {
          this.batchRetries.delete(key);
        }
      }
      const records = item === undefined ? this.records() : this.pendingFinished(item);
      for (const [key, record] of records) {
        if (!needsSync(record)) continue;
        this.schedule();
        const branch = await this.claim(key);
        if (branch) void branch.flush(immediate);
      }
    } catch {
      this.reportDamaged();
      this.schedule();
    }
  }

  dispose(): void {
    clearTimeout(this.timer);
    this.signal.abort();
    this.batchRetries.clear();
  }
}

const maxBatchRetryMs = 86_400_000;

export class Branch {
  private sending?: Promise<void>;
  private closing?: Promise<void>;
  private delay = 1000;
  private automaticRetryAt = 0;
  private batchRetryAt = 0;
  private batchUnavailable = false;
  private byteBudget = batchBudget;
  private eventLimit = batchEventLimit;
  private conflictPollAt = 0;

  constructor(
    private readonly key: string,
    private record: BranchRecord,
    private readonly identity: Identity,
    private readonly signal: AbortSignal,
    private readonly report: (item: string, message: string) => void,
    private readonly release: () => void,
    private readonly batchRetries: BatchRetryDeadlines = new Map(),
    private readonly batchLimit: () => number | undefined = () => undefined,
    private readonly schedule: () => void = () => {},
  ) {
    const live = batchRetries.get(key);
    const retry = record.batchRetry;
    if (live && live.batchId === record.batch?.batch_id && live.generation === retry?.generation) {
      this.batchRetryAt = live.at;
      return;
    }
    if (live) batchRetries.delete(key);
    if (
      record.batch &&
      retry?.batchId === record.batch.batch_id &&
      typeof retry.generation === "string" &&
      Number.isSafeInteger(retry.notBefore) &&
      Number.isInteger(retry.delayMs) &&
      retry.delayMs >= 1000 &&
      retry.delayMs <= maxBatchRetryMs
    ) {
      const now = performance.now();
      const remaining = Math.max(0, Math.min(retry.delayMs, retry.notBefore - Date.now()));
      this.batchRetryAt = now + remaining;
      batchRetries.set(key, { batchId: retry.batchId, generation: retry.generation, at: this.batchRetryAt });
    }
  }

  get discarded(): boolean {
    return this.record.discarded === true;
  }
  get receiptArchived(): boolean {
    return this.record.receiptArchived === true;
  }
  get session(): Session {
    return this.record.session;
  }
  get last(): Position {
    return this.record.last;
  }
  get hasProgressEvents(): boolean {
    return this.record.next > 1;
  }
  get finished(): boolean {
    return this.record.finished === true;
  }
  get conflict(): string | undefined {
    return this.record.conflict;
  }
  get historyOnly(): boolean {
    return this.session.branch_mode === "history_only";
  }

  persist(record = this.record): void {
    checkAbort(this.signal);
    localStorage.setItem(this.key, JSON.stringify(record));
    if (record.batch?.batch_id !== this.record.batch?.batch_id || record.receiptArchived) {
      this.batchRetries.delete(this.key);
      this.batchRetryAt = 0;
    } else {
      const live = this.batchRetries.get(this.key);
      if (live) live.generation = record.batchRetry?.generation;
    }
    this.record = record;
    if (needsSync(record)) this.schedule();
  }

  refresh(session: Session): void {
    // A timer can release this branch before a seek or renewal replies.
    // Never recreate a completed local record after its last receipt.
    if (this.finished) return;
    this.persist({
      ...this.record,
      session: this.historyOnly ? { ...session, branch_mode: "history_only" } : session,
    });
  }

  add(action: SyncAction, position: Position, listenedMs?: number): void {
    if (this.record.discarded) throw new Error("此分支的草稿已清除，请重新开始播放");
    if (this.record.queued.length >= 3500) throw new Error("同步队列已满。联网确认后可继续播放");
    const sequence = this.record.next;
    const { session_id, device_id, item_id, media_version_id } = this.session;
    const event: SyncEvent = {
      event_id: crypto.randomUUID(),
      session_id,
      device_id,
      item_id,
      media_version_id,
      sequence,
      position,
      client_at: new Date().toISOString(),
      action,
      ...(listenedMs === undefined ? {} : { listened_ms: listenedMs, interval_start: this.last }),
    };
    this.persist({
      ...this.record,
      queued: [...this.record.queued, event],
      last: position,
      next: sequence + 1,
    });
    if (this.record.queued.length === 1 && !this.conflict && !this.receiptArchived) {
      this.report(this.session.item_id, "进度已暂存，等待同步确认");
    }
  }

  // Closing a session frees its playback slot. The original device can still
  // deliver progress through sync_deadline_at, even after the slot is freed.
  private releaseSession(): Promise<void> {
    if (this.record.closed) return Promise.resolve();
    this.closing ??= new Sessions(this.identity)
      .close(this.session, this.signal)
      .then(() => this.persist({ ...this.record, closed: true }))
      .finally(() => {
        this.closing = undefined;
      });
    return this.closing;
  }

  finish(): Promise<void> {
    this.persist({ ...this.record, finished: true });
    if (this.record.queued.length && !this.record.conflict && !this.record.receiptArchived) {
      this.report(this.session.item_id, "进度已暂存，正在保存到服务器");
    }
    // Start the close immediately, before any await. The normal drain retries
    // an unconfirmed close without losing an unfinished progress batch.
    const released = this.releaseSession().catch(() => undefined);
    void this.flush(true);
    return released;
  }

  flush(force = false): Promise<void> {
    const now = performance.now();
    if (
      this.signal.aborted ||
      this.discarded ||
      this.receiptArchived ||
      now < this.batchRetryAt ||
      (!force && now < this.automaticRetryAt)
    )
      return Promise.resolve();
    if (this.sending) return this.sending;
    this.batchUnavailable = false;
    this.sending = this.drain()
      .then(() => {
        this.delay = 1000;
        this.automaticRetryAt = 0;
      })
      .catch((error) => {
        if (this.signal.aborted) return;
        if (error instanceof ApiError && error.code === "SYNC_RECEIPT_EXPIRED") {
          this.persist({ ...this.record, receiptArchived: true });
          this.report(this.session.item_id, "批次收据已归档，未确认草稿保留，可在下载中心导出");
          return;
        }
        const wait = !this.batchUnavailable && error instanceof ApiError ? error.retryAfter * 1000 : 0;
        this.automaticRetryAt = performance.now() + Math.max(wait, this.delay);
        this.delay = Math.min(this.delay * 2, 60_000);
        this.report(
          this.session.item_id,
          error instanceof ApiError && error.status === 410
            ? "进度补传期限已过，原草稿可在下载中心导出"
            : error instanceof Error && !(error instanceof TypeError) && !(error instanceof DOMException)
              ? error.message
              : "进度已暂存，将在连接恢复后重试",
        );
      })
      .finally(() => {
        this.sending = undefined;
      });
    return this.sending;
  }

  private async recoverConflict(): Promise<void> {
    if (!this.conflict || Date.now() < this.conflictPollAt) return;
    this.conflictPollAt = Date.now() + 10_000;
    const candidate = await authorized<{
      resolution: { branch_mode: BranchMode; next_base_revision: number } | null;
    }>(this.identity, `/sync/conflicts/${this.conflict}`, "GET", undefined, undefined, this.signal);
    if (!candidate.resolution) return;
    const { branch_mode, next_base_revision } = candidate.resolution;
    this.persist({
      ...this.record,
      conflict: undefined,
      base: next_base_revision,
      session: { ...this.session, branch_mode },
    });
    this.report(
      this.session.item_id,
      branch_mode === "history_only" ? "冲突已解决。继续播放将从当前续播位置新建会话" : "冲突已解决",
    );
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
        throw new Error("进度补传期限已过，原草稿可在下载中心导出");
      }
      if (!saved) this.persist({ ...this.record, batch });
      const receipt = await this.send(batch, Boolean(saved));
      if (!receipt) {
        this.persist({ ...this.record, batch: this.batch(batch.events), batchRetry: undefined });
        continue;
      }
      const last = batch.events[batch.events.length - 1].sequence;
      const canonical = JSON.stringify(batch, (_, value: unknown) =>
        value !== null && typeof value === "object" && !Array.isArray(value)
          ? Object.fromEntries(Object.entries(value).sort(([a], [b]) => (a < b ? -1 : a > b ? 1 : 0)))
          : value,
      );
      const digest = hex(await crypto.subtle.digest("SHA-256", utf8.encode(canonical)));
      if (
        receipt.durable !== true ||
        receipt.base_revision !== batch.base_revision ||
        receipt.request_sha256 !== digest ||
        receipt.batch_id !== batch.batch_id ||
        receipt.branch_id !== batch.branch_id ||
        receipt.accepted_through_sequence !== last ||
        receipt.event_ids.length !== batch.events.length ||
        batch.events.some((event, index) => event.event_id !== receipt.event_ids[index])
      ) {
        throw new Error("同步确认与本地批次不一致");
      }
      this.persist({
        ...this.record,
        batch: undefined,
        batchRetry: undefined,
        conflict: receipt.conflict_id,
        session:
          receipt.outcome === "history_only"
            ? { ...this.session, branch_mode: "history_only" }
            : this.session,
        queued: this.record.queued.filter((event) => event.sequence > last),
        base: receipt.next_base_revision ?? this.record.base,
      });
      if (receipt.conflict_id) {
        this.report(item, "已保存收听历史。续播位置有冲突，请重新选择起播点");
      } else if (receipt.outcome === "history_only") {
        this.report(
          item,
          this.record.queued.length
            ? "本批收听历史已保存，剩余记录待同步"
            : "收听历史已保存，续播位置沿用服务器记录",
        );
      } else {
        this.report(item, this.record.queued.length ? "进度已暂存，正在保存到服务器" : "进度已保存");
        if (
          !this.signal.aborted &&
          batch.events.some((event) => event.action === "pause" || event.action === "stop")
        ) {
          window.dispatchEvent(new CustomEvent("audnext:progress-saved", { detail: item }));
        }
      }
    }
    if (this.record.finished) await this.releaseSession();
    if (
      this.record.finished &&
      this.record.closed &&
      !this.record.conflict &&
      this.record.queued.length === 0
    ) {
      localStorage.removeItem(this.key);
      this.release();
    }
  }

  private batch(events: SyncEvent[]): Batch {
    const batch: Batch = {
      batch_id: crypto.randomUUID(),
      branch_id: this.session.branch_id,
      base_revision: this.record.base,
      events: [],
    };
    let bytes = utf8.encode(JSON.stringify(batch)).length;
    // Apply new group limits only to fresh batches. A persisted batch may
    // already have a receipt, so its body must remain identical on retry.
    const limit = Math.min(this.eventLimit, this.batchLimit() || batchEventLimit);
    for (const event of events.slice(0, limit)) {
      const extra = utf8.encode(JSON.stringify(event)).length + (batch.events.length ? 1 : 0);
      if (batch.events.length && bytes + extra > this.byteBudget) break;
      batch.events.push(event);
      bytes += extra;
    }
    return batch;
  }

  private async receipt(batch: Batch): Promise<SyncReceipt | undefined> {
    try {
      return await authorized(
        this.identity,
        `/sync/batches/${batch.batch_id}`,
        "GET",
        undefined,
        undefined,
        this.signal,
        this.rememberBatchRetry,
      );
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
    this.batchRetryAt = performance.now() + delayMs;
    const generation = crypto.randomUUID();
    this.batchRetries.set(this.key, {
      batchId: batch.batch_id,
      generation: this.record.batchRetry?.generation,
      at: this.batchRetryAt,
    });
    this.record = {
      ...this.record,
      batchRetry: { batchId: batch.batch_id, generation, notBefore: Date.now() + delayMs, delayMs },
    };
    this.persist();
  };

  private async send(batch: Batch, known: boolean): Promise<SyncReceipt | undefined> {
    if (known) {
      const receipt = await this.receipt(batch);
      if (receipt) return receipt;
      await new Sessions(this.identity).get(this.session, this.signal);
    }
    try {
      return await authorized(
        this.identity,
        "/sync/batches",
        "POST",
        batch,
        undefined,
        this.signal,
        this.rememberBatchRetry,
      );
    } catch (error) {
      if (!(error instanceof ApiError) || batch.events.length === 1) throw error;
      if (error.status === 413) {
        this.byteBudget = Math.min(
          this.byteBudget,
          Math.floor(utf8.encode(JSON.stringify(batch)).length / 2),
        );
      } else if (
        error.status === 429 &&
        error.reason === "sync_batch" &&
        Number.isInteger(error.limit) &&
        error.limit! > 0 &&
        error.limit! < batch.events.length
      ) {
        this.eventLimit = Math.min(this.eventLimit, error.limit!);
      } else {
        throw error;
      }
      return this.receipt(batch);
    }
  }
}
