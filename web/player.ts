import { ApiError, authorized, type Page } from "./api.js";
import { mediaFor, positionAt, Sessions, type MediaResource, type PlaybackReceipt, type Position, type SessionCreation, type Timeline, type Track } from "./session.js";
import { streamHls } from "./hls.js";
import { Branch, Sync } from "./sync.js";

interface Progress { position: Position | null }
interface Conflict {
  conflict_id: string;
  reasons: string[];
  branch_position: Position;
  current: { revision: number; position: Position | null };
  current_media_version_id: string | null;
}

function samePosition(a?: Position, b?: Position): boolean {
  return a?.media_version_id === b?.media_version_id && a?.track_id === b?.track_id
    && a?.track_ms === b?.track_ms && a?.book_ms === b?.book_ms;
}

const time = (ms: number): string => {
  const seconds = Math.floor(ms / 1000);
  const mm = Math.floor(seconds / 60) % 60;
  const ss = seconds % 60;
  const hours = Math.floor(seconds / 3600);
  return `${hours ? hours + ":" : ""}${hours ? String(mm).padStart(2, "0") : mm}:${String(ss).padStart(2, "0")}`;
};

export class Player {
  private readonly panel: HTMLElement;
  private readonly media: HTMLElement;
  private readonly toggle: HTMLButtonElement;
  private readonly end: HTMLButtonElement;
  private readonly slider: HTMLInputElement;
  private readonly timer: HTMLElement;
  private readonly chapters: HTMLSelectElement;
  private readonly status: HTMLElement;
  private readonly syncStatus: HTMLElement;
  private readonly conflicts: HTMLElement;
  private readonly lifecycle = new AbortController();
  private readonly sessions: Sessions;
  private playback?: PlaybackReceipt;
  private resource?: MediaResource;
  private mediaStop?: AbortController;
  private selecting?: Promise<PlaybackReceipt>;
  private branch?: Branch;
  private audio?: HTMLAudioElement;
  private track?: Track;
  private sampleAt?: number;
  private cursor: Position;
  private intended = false;
  private playbackWork?: { abort: AbortController; done: Promise<void> };
  private editing = false;
  private failed = false;
  private feedbackError?: { error_code: string; related_request_id?: string };
  private attemptedRecovery = false;
  private pendingCreation?: SessionCreation;
  private pendingTarget?: { key: string; position: Position; session: string };
  private renewal?: { branch: Branch; key: string; pending?: Promise<void> };
  private bufferedSeek?: { audio: HTMLAudioElement; previousTime: number };
  private rate = 1;
  private stallTimer?: number;
  private renewing = false;
  private nextRenewalAttempt = 0;

  constructor(parent: HTMLElement, readonly item: string, private readonly layout: Timeline,
      private readonly sync: Sync, title: string, private readonly ended: () => void,
      private readonly sleep: { start(minutes: number): void; cancel(): void },
      report: (item: string, version: string, error?: { error_code: string; related_request_id?: string }) => void) {
    this.sessions = new Sessions(sync.identity);
    const template = document.getElementById("player-template") as HTMLTemplateElement;
    this.panel = template.content.firstElementChild!.cloneNode(true) as HTMLElement;
    const find = <T extends HTMLElement>(name: string) => this.panel.querySelector<T>(`[data-player="${name}"]`)!;
    find<HTMLButtonElement>("feedback").onclick = () => report(this.item, this.current.media_version_id, this.feedbackError);
    this.media = find("media");
    this.toggle = find("toggle");
    this.end = find("end");
    this.slider = find("slider");
    this.timer = find("time");
    this.chapters = find("chapters");
    this.status = find("status");
    this.syncStatus = find("sync");
    this.conflicts = find("conflicts");
    find("title").textContent = title;
    this.cursor = positionAt(layout, 0);
    parent.append(this.panel);
    this.timeline(layout);
    this.display(this.cursor);
    this.state("idle", "未开始");

    this.toggle.onclick = () => this.runPlayback(async signal => {
      if (!this.failed && this.audio && !this.audio.paused) {
        this.intended = false;
        this.pause(true);
      } else {
        this.intended = true;
        if (this.cursor.book_ms === this.current.duration_ms) {
          await this.jump(positionAt(this.current, 0), signal);
        } else await this.start(signal);
      }
    });
    this.end.onclick = () => this.stop();
    this.slider.oninput = () => { this.timer.textContent = `${time(Number(this.slider.value))} / ${time(this.current.duration_ms)}`; };
    this.slider.onchange = () => {
      const position = positionAt(this.current, Number(this.slider.value));
      this.runPlayback(signal => this.jump(position, signal), true);
    };
    this.chapters.onchange = () => {
      const ms = this.chapters.value;
      this.chapters.value = "";
      if (ms !== "") {
        const position = positionAt(this.current, Number(ms));
        this.runPlayback(signal => this.jump(position, signal), true);
      }
    };
    find<HTMLButtonElement>("from-start").onclick = () =>
      this.runPlayback(signal => this.jump(positionAt(this.layout, 0), signal), true);
    const skip = (ms: number) => this.runPlayback(signal =>
      this.jump(positionAt(this.current, this.cursor.book_ms + ms), signal), true);
    find<HTMLButtonElement>("back").onclick = () => skip(-15_000);
    find<HTMLButtonElement>("forward").onclick = () => skip(30_000);
    find<HTMLSelectElement>("rate").onchange = event => {
      this.capture();
      this.rate = Number((event.currentTarget as HTMLSelectElement).value);
      if (this.audio) this.audio.playbackRate = this.rate;
    };
    const sleepForm = find<HTMLFormElement>("sleep");
    sleepForm.onsubmit = event => {
      event.preventDefault();
      const minutes = Number(new FormData(sleepForm).get("minutes"));
      if (!Number.isInteger(minutes) || minutes < 1 || minutes > 180) return;
      this.sleep.start(minutes);
    };
    find<HTMLButtonElement>("sleep-cancel").onclick = () => this.sleep.cancel();
    window.addEventListener("pagehide", () => {
      this.cancelPendingStart();
      this.capture();
      this.audio?.pause();
    }, { signal: this.lifecycle.signal });
    window.addEventListener("online", () => {
      this.attemptedRecovery = false;
      if (this.audio) this.requestRecovery(this.audio);
    }, { signal: this.lifecycle.signal });
    void this.loadDetails();
  }

  private get current(): Timeline { return this.playback?.timeline ?? this.layout; }
  private get signal(): AbortSignal { return this.lifecycle.signal; }

  resumePlaying(): void {
    if (!this.playbackWork && (!this.audio || this.audio.paused)) this.toggle.click();
  }

  showSleep(message: string, armed: boolean): void {
    this.panel.querySelector<HTMLElement>('[data-player="sleep-status"]')!.textContent = message;
    this.panel.querySelector<HTMLButtonElement>('[data-player="sleep-cancel"]')!.disabled = !armed;
  }

  sleepExpired(): void {
    this.intended = false;
    this.cancelPlaybackWork();
    this.pause(true);
    this.state("paused", "已暂停");
    this.controls();
  }

  private state(state: string, message: string): void {
    this.panel.dataset.state = state;
    this.status.textContent = message;
  }

  syncNotice(message: string): void {
    this.syncStatus.textContent = message;
    if ((this.branch?.historyOnly || this.branch?.conflict) && this.audio && !this.audio.paused) {
      this.intended = false;
      this.pause(false);
      this.state("paused", "已暂停，续播位置需要确认");
    }
    if (this.branch?.conflict && this.conflicts.childNodes.length === 0) this.conflictButton();
  }

  private data<T>(suffix: string, method = "GET", data?: object, key?: string): Promise<T> {
    return authorized(this.sync.identity, `/items/${this.item}${suffix}`, method, data, key, this.signal);
  }

  private async loadDetails(): Promise<void> {
    try {
      const progress = await this.data<Progress>("/progress");
      if (!this.playback && !this.playbackWork && progress.position?.media_version_id === this.layout.media_version_id) {
        this.display(progress.position);
      }
    } catch {
      if (!this.signal.aborted) this.syncStatus.textContent = "暂时无法读取收听进度";
    }
    this.conflictButton();
  }

  private conflictButton(): void {
    const button = document.createElement("button");
    button.type = "button";
    button.textContent = "检查续播冲突";
    button.onclick = () => void this.runDetails(() => this.loadConflicts());
    this.conflicts.replaceChildren(button);
  }

  private async loadConflicts(): Promise<void> {
    const path = `/sync/conflicts?state=pending&limit=1&item_id=${this.item}`;
    const page = await authorized<Page<Conflict>>(this.sync.identity, path, "GET", undefined, undefined, this.signal);
    this.conflictButton();
    const [conflict] = page.items;
    const status = document.createElement("p");
    status.setAttribute("role", "status");
    this.conflicts.append(status);
    if (!conflict) {
      status.textContent = "暂无待处理的续播冲突";
      return;
    }
    const current = conflict.current.position;
    status.textContent = `收听历史已保存。当前续播点 ${current ? time(current.book_ms) : "尚无"}，另一会话的续播点 ${time(conflict.branch_position.book_ms)}。`;
    const version = conflict.current_media_version_id;
    if (!version) return;
    for (const [choice, name] of [["current", "保留当前续播点"], ["branch", "使用另一会话的续播点"]] as const) {
      if (choice === "branch" && conflict.reasons.includes("unmapped_media_version")) continue;
      const button = document.createElement("button");
      button.type = "button";
      button.textContent = name;
      button.onclick = () => void this.runDetails(async () => {
        await authorized(this.sync.identity, `/sync/conflicts/${conflict.conflict_id}/resolve`, "POST", {
          expected_revision: conflict.current.revision, expected_media_version_id: version, choice,
        }, crypto.randomUUID(), this.signal);
        this.cancelPlaybackWork();
        this.finish();
        this.state("paused", "已保存续播选择，可继续播放");
        this.conflictButton();
        this.syncStatus.textContent = "冲突已解决";
      });
      this.conflicts.append(button);
    }
  }

  private showError(error: unknown): void {
    if (!this.playback && error instanceof ApiError && error.code === "MEDIA_UNAVAILABLE") {
      this.failed = true;
    }
    this.feedbackError = {
      error_code: error instanceof ApiError && error.code ? error.code : "PLAYER_ERROR",
      related_request_id: error instanceof ApiError ? error.requestId : undefined,
    };
    this.state("failed", error instanceof Error ? error.message : "操作失败");
    if (error instanceof ApiError && error.code === "RESUME_POSITION_REQUIRED") {
      this.status.textContent += "。可拖动时间轴，或点击从头播放";
    }
  }

  private async runDetails(command: () => Promise<void>): Promise<void> {
    if (this.editing || this.signal.aborted) return;
    this.editing = true;
    this.controls();
    try {
      await command();
    } catch (error) {
      if (!this.signal.aborted) this.syncStatus.textContent = error instanceof Error ? error.message : "操作失败";
    } finally {
      this.editing = false;
      if (!this.signal.aborted) this.controls();
    }
  }

  private runPlayback(command: (signal: AbortSignal) => Promise<void>, seek = false): void {
    if (this.signal.aborted) return;
    if (this.playbackWork) {
      if (!seek) return;
      this.playbackWork.abort.abort();
    }
    const abort = new AbortController();
    const signal = AbortSignal.any([this.signal, abort.signal]);
    this.state(seek ? "seeking" : "preparing", seek ? "正在跳转" : "正在准备音频");
    const done = Promise.resolve().then(() => {
      signal.throwIfAborted();
      return command(signal);
    }).catch(error => {
      if (!signal.aborted) this.showError(error);
    }).finally(() => {
      if (this.playbackWork?.abort === abort) {
        this.playbackWork = undefined;
        if (!this.signal.aborted) this.controls();
      }
    });
    this.playbackWork = { abort, done };
    this.controls();
  }

  private async afterPlayback(audio: HTMLAudioElement, command: (signal: AbortSignal) => Promise<void>): Promise<void> {
    // A seek, stop, or book change can supersede a queued native media event.
    const current = () => !this.signal.aborted && this.audio === audio && this.intended;
    while (current() && this.playbackWork) await this.playbackWork.done;
    if (current()) this.runPlayback(command);
  }

  private requestRecovery(audio: HTMLAudioElement): void {
    if (!this.failed || !this.intended || this.attemptedRecovery) return;
    void this.afterPlayback(audio, async signal => {
      // Recovery already checks the actual media/session endpoint and spends
      // its attempt before issuing a request, even if the network is down.
      if (this.audio === audio && this.intended && this.failed && !this.attemptedRecovery) {
        await this.recover(signal);
      }
    });
  }

  cancelPendingStart(): void {
    if ((this.playbackWork || this.pendingCreation) && !this.branch) this.stop();
  }

  private stop(): void {
    this.cancelPlaybackWork();
    this.finish();
    this.state("idle", "未开始");
  }

  private cancelPlaybackWork(): void {
    const work = this.playbackWork;
    this.playbackWork = undefined;
    this.cancelCreation();
    work?.abort.abort();
  }

  private cancelCreation(): void {
    const pending = this.pendingCreation;
    this.pendingCreation = undefined;
    if (pending) this.sync.cancelCreation(pending);
  }

  private controls(): void {
    const busy = this.playbackWork !== undefined;
    this.toggle.disabled = busy;
    this.toggle.textContent = this.failed ? "重试播放" : this.audio && !this.audio.paused ? "暂停"
      : this.playback ? "继续播放" : "播放";
    const starting = !this.branch && !this.playback && (busy || this.pendingCreation !== undefined);
    this.end.disabled = !this.branch && !this.playback && !starting;
    this.end.textContent = starting ? "取消播放" : "结束播放";
    this.chapters.disabled = this.current.chapters.length === 0;
  }

  private timeline(layout: Timeline): void {
    this.slider.max = String(layout.duration_ms);
    this.chapters.replaceChildren(new Option("跳转到章节", ""));
    for (const chapter of layout.chapters) {
      this.chapters.add(new Option(`${time(chapter.start_ms)} · ${chapter.title}`, String(chapter.start_ms)));
    }
    this.controls();
  }

  private display(position: Position): void {
    this.cursor = position;
    this.slider.value = String(position.book_ms);
    this.timer.textContent = `${time(position.book_ms)} / ${time(this.current.duration_ms)}`;
  }

  private async start(signal: AbortSignal): Promise<void> {
    if (this.branch?.historyOnly) {
      this.finish();
      this.intended = true;
    }
    if (!this.playback) {
      await this.open(signal);
      return;
    }
    if (!this.audio || this.failed) {
      await this.recover(signal);
      return;
    }
    if (await this.ensureActive(this.branch!, signal)) {
      const position = this.cursor;
      await this.apply(await this.select(this.branch!, position, signal), position, false, signal);
      return;
    }
    signal.throwIfAborted();
    if (this.cursor.book_ms === this.current.duration_ms) return;
    await this.playAudio(this.audio, signal);
  }

  private async waitForPreviousPlayback(signal: AbortSignal, explicitStart = false): Promise<void> {
    const confirmation = this.sync.waitForFinished(this.item, signal, explicitStart);
    if (!confirmation) return;
    this.status.textContent = "正在保存上一次播放的进度";
    await confirmation;
    signal.throwIfAborted();
    this.status.textContent = "";
  }

  private async open(signal: AbortSignal, start?: Position): Promise<void> {
    await this.waitForPreviousPlayback(signal, start !== undefined);
    signal.throwIfAborted();
    if (this.pendingCreation && !samePosition(this.pendingCreation.body.start_position, start)) {
      this.cancelCreation();
    }
    if (!start && !this.pendingCreation) {
      const saved = await this.sync.resume(this.item);
      signal.throwIfAborted();
      if (saved) {
        const session = await this.sessions.get(saved.session, signal);
        signal.throwIfAborted();
        saved.refresh(session);
        if (session.state !== "closed" && !saved.historyOnly) {
          const description = await this.select(saved, saved.last, signal);
          signal.throwIfAborted();
          this.branch = saved;
          void saved.flush(true);
          await this.apply(description, description.position, false, signal);
          return;
        }
        saved.finish();
        await this.waitForPreviousPlayback(signal);
      }
    }

    signal.throwIfAborted();
    // Keep an unacknowledged creation with its player. Other pages can replay
    // a queued withdrawal, but never inherit a pending creation they could withdraw.
    const command = this.pendingCreation ??= this.sessions.creation(this.item, start);
    let description: PlaybackReceipt;
    try {
      description = await this.sessions.create(command, signal);
    } catch (error) {
      if (!signal.aborted && error instanceof ApiError && error.status < 500 && error.status !== 429) {
        this.pendingCreation = undefined;
      }
      throw error;
    }
    signal.throwIfAborted();
    const branch = await this.sync.add(description.session);
    if (signal.aborted) {
      branch.finish();
      signal.throwIfAborted();
    }
    this.branch = branch;
    this.pendingCreation = undefined;
    await this.apply(description, description.position, start !== undefined, signal);
  }

  private async ensureActive(branch: Branch, signal: AbortSignal): Promise<boolean> {
    if (Date.parse(branch.session.active_until) - Date.now() > 30_000) return false;
    await this.renew(branch, signal);
    return true;
  }

  private async renew(branch: Branch, signal: AbortSignal): Promise<void> {
    if (this.renewal?.branch !== branch) this.renewal = { branch, key: crypto.randomUUID() };
    const renewal = this.renewal;
    renewal.pending ??= this.sessions.renew(branch.session, renewal.key, this.signal).then(session => {
      branch.refresh(session);
      if (this.renewal === renewal) this.renewal = undefined;
    }).finally(() => { renewal.pending = undefined; });
    await renewal.pending;
    signal.throwIfAborted();
  }

  private async select(branch: Branch, position: Position, signal: AbortSignal): Promise<PlaybackReceipt> {
    // A superseded command can still commit. Send the latest selection after it.
    const previous = this.selecting;
    const selecting = (async () => {
      await previous?.catch(() => undefined);
      signal.throwIfAborted();
      if (branch !== this.branch && this.branch) throw new DOMException("播放已切换", "AbortError");
      return this.selectPosition(branch, position, this.signal);
    })();
    this.selecting = selecting;
    try {
      const result = await selecting;
      signal.throwIfAborted();
      return result;
    } finally {
      if (this.selecting === selecting) this.selecting = undefined;
    }
  }

  private async selectPosition(branch: Branch, position: Position, signal: AbortSignal): Promise<PlaybackReceipt> {
    await this.ensureActive(branch, signal);
    signal.throwIfAborted();
    const session = branch.session.session_id;
    if (this.pendingTarget?.session !== session || !samePosition(this.pendingTarget.position, position)) {
      this.pendingTarget = { key: crypto.randomUUID(), position, session };
    }
    const key = this.pendingTarget!.key;
    let description: PlaybackReceipt;
    try {
      description = await this.sessions.select(branch.session, position, key, signal);
    } catch (error) {
      if (!(error instanceof ApiError) || error.code !== "SESSION_SUSPENDED") throw error;
      signal.throwIfAborted();
      await this.renew(branch, signal);
      this.pendingTarget = { key: crypto.randomUUID(), position, session };
      description = await this.sessions.select(branch.session, position, this.pendingTarget.key, signal);
    }
    signal.throwIfAborted();
    if (this.pendingTarget?.session === session) this.pendingTarget = undefined;
    branch.refresh(description.session);
    return description;
  }

  private async jump(position: Position, signal: AbortSignal): Promise<void> {
    if (!this.branch || !this.playback || this.current.media_version_id !== position.media_version_id || this.branch.conflict || this.branch.historyOnly) {
      this.finish();
      this.intended = true;
      await this.open(signal, position);
      return;
    }
    this.pause(false);
    this.state("seeking", "正在跳转");
    this.mediaStop?.abort();
    const prepared = this.prepareBufferedSeek(position, this.branch);
    let description: PlaybackReceipt;
    try {
      description = await this.select(this.branch, position, signal);
    } catch (error) {
      if (prepared && this.bufferedSeek === prepared) {
        this.bufferedSeek = undefined;
        if (!signal.aborted) prepared.audio.currentTime = prepared.previousTime;
      }
      throw error;
    }
    signal.throwIfAborted();
    this.bufferedSeek = undefined;
    await this.apply(description, description.position, true, signal);
  }

  private prepareBufferedSeek(position: Position, branch: Branch) {
    const audio = this.audio;
    if (!audio || this.resource?.kind === "manifests" || this.track?.track_id !== position.track_id || audio.error || !audio.paused
        || position.book_ms === this.current.duration_ms) return;
    if (Date.parse(branch.session.active_until) - Date.now() <= 30_000) return;
    const time = (position.book_ms - this.resource!.time_origin_ms) / 1000;
    for (let i = 0; i < audio.buffered.length; i++) {
      if (audio.buffered.start(i) <= time && time < audio.buffered.end(i)) {
        // Decode already buffered bytes while the target command is in flight.
        // Audio stays paused and progress uses the previous cursor until approval.
        const prepared = { audio, previousTime: audio.currentTime };
        audio.currentTime = time;
        this.bufferedSeek = prepared;
        return prepared;
      }
    }
  }

  private async apply(receipt: PlaybackReceipt, position: Position, seek: boolean, signal: AbortSignal): Promise<void> {
    signal.throwIfAborted();
    this.playback = receipt;
    this.timeline(receipt.timeline);
    this.display(position);
    // An explicit choice is progress even while the selected audio is loading.
    if (seek) this.emit("seek", position);
    if (position.book_ms === receipt.timeline.duration_ms) {
      this.cancelMedia();
      this.intended = false;
      this.state("ended", "已到书尾");
      return;
    }
    if (receipt.state === "preparing") {
      this.cancelMedia();
      this.state("preparing", "正在准备选中位置的音频");
    }
    const description = await this.sessions.ready(receipt, signal);
    signal.throwIfAborted();
    this.playback = description;
    const track = description.timeline.tracks.find(track => track.track_id === position.track_id)!;
    const resource = mediaFor(description, position);
    if (!resource) throw new Error("选中位置缺少音频");
    const offset = (position.book_ms - resource.time_origin_ms) / 1000;
    const sameResource = this.audio && this.resource?.url === resource.url && this.resource.etag === resource.etag && !this.audio.error
      && (resource.kind !== "manifests"
        || (!this.mediaStop?.signal.aborted && this.inBuffer(this.audio, offset)));
    const audio = sameResource ? this.audio! : this.attach(resource, track, offset);
    this.failed = false;
    this.feedbackError = undefined;
    try {
      await this.ready(audio, signal);
      signal.throwIfAborted();
      if (Math.abs(audio.currentTime - offset) > 0.001) {
        audio.currentTime = Math.min(audio.duration, offset);
      }
      if (audio.seeking) await this.wait(audio, "seeked", signal);
      signal.throwIfAborted();
      if (this.intended) await this.playAudio(audio, signal);
      else this.state("paused", "已暂停");
    } catch (error) {
      if (!signal.aborted && this.audio === audio) {
        this.failed = true;
        this.requestRecovery(audio);
      }
      throw error;
    }
  }

  private inBuffer(audio: HTMLAudioElement, at: number): boolean {
    for (let i = 0; i < audio.buffered.length; i++) {
      if (audio.buffered.start(i) <= at && at < audio.buffered.end(i)) return true;
    }
    return false;
  }

  private attach(resource: MediaResource, track: Track, offset: number): HTMLAudioElement {
    this.cancelMedia();
    const audio = document.createElement("audio");
    audio.preload = "auto";
    audio.playbackRate = this.rate;
    this.audio = audio;
    this.track = track;
    this.resource = resource;
    const on = (event: string, callback: () => void) => audio.addEventListener(event, () => {
      if (this.audio === audio && !this.signal.aborted) callback();
    });
    on("timeupdate", () => {
      if (this.sampleAt !== undefined && performance.now() - this.sampleAt > 2000) {
        const position = this.position();
        if (this.branch && position.book_ms > this.branch.last.book_ms) this.attemptedRecovery = false;
        this.capture(position);
      }
      if (!this.playbackWork && !audio.seeking) this.display(this.position());
      const branch = this.branch;
      if (!audio.paused && this.intended && !this.playbackWork && !this.selecting && branch
          && !this.renewing && Date.now() >= this.nextRenewalAttempt
          && Date.parse(branch.session.active_until) - Date.now() <= 30_000) {
        this.renewing = true;
        void this.ensureActive(branch, this.signal).catch(error => {
          this.nextRenewalAttempt = Date.now() + 5000;
          if (this.branch !== branch || this.signal.aborted) return;
          if (error instanceof ApiError && [401, 403, 404].includes(error.status)) {
            this.stop();
            this.showError(error);
          }
        }).finally(() => { this.renewing = false; });
      }
    });
    on("playing", () => {
      if (audio.paused || this.bufferedSeek) return;
      clearTimeout(this.stallTimer);
      this.failed = false;
      if (this.feedbackError?.error_code === "BUFFER_TIMEOUT") this.feedbackError = undefined;
      this.sampleAt ??= performance.now();
      if (this.branch && this.branch.last.book_ms !== this.position().book_ms) this.emit("play", this.position());
      else if (this.branch && !this.panel.dataset.playing) this.emit("play", this.branch.last);
      this.panel.dataset.playing = "true";
      this.state("playing", "正在播放");
      this.controls();
    });
    const stalled = () => {
      this.capture();
      this.sampleAt = undefined;
      if (!this.intended || audio.paused) return;
      this.state("buffering", "正在缓冲");
      clearTimeout(this.stallTimer);
      this.stallTimer = window.setTimeout(() => {
        if (this.audio !== audio || audio.paused || !this.intended) return;
        this.failed = true;
        this.feedbackError = { error_code: "BUFFER_TIMEOUT" };
        this.state("failed", "音频缓冲超时，可重试播放");
        this.controls();
        this.requestRecovery(audio);
      }, 12_000);
    };
    on("waiting", stalled);
    on("pause", () => { delete this.panel.dataset.playing; this.controls(); });
    on("ended", () => void this.afterPlayback(audio, async signal => {
      if (!audio.ended || !this.playback) return;
      const nativeWindowEnd = resource.kind === "manifests" && !audio.currentSrc.startsWith("blob:")
        ? resource.window_end_ms : undefined;
      const next = positionAt(this.current, nativeWindowEnd ?? track.offset_ms + track.duration_ms);
      this.capture(next);
      this.sampleAt = undefined;
      this.display(next);
      // A very short final fragment can round to zero elapsed milliseconds.
      if (this.branch && this.branch.last.book_ms !== next.book_ms) this.emit("play", next);
      if (next.book_ms === this.current.duration_ms) {
        this.finish();
        this.state("ended", "已到书尾");
        this.ended();
      } else if (this.intended) {
        const current = this.playback;
        const following = !nativeWindowEnd && current.state === "ready" && mediaFor(current, next)
          ? current : await this.select(this.branch!, next, signal);
        await this.apply(following, next, false, signal);
      }
    }));
    on("error", () => {
      this.failed = true;
      this.feedbackError = { error_code: "MEDIA_ELEMENT_ERROR" };
      this.state("failed", "媒体暂不可读，可重试播放");
      this.controls();
      this.requestRecovery(audio);
    });
    this.media.replaceChildren(audio);
    if (resource.kind === "manifests") {
      this.mediaStop = new AbortController();
      const signal = this.mediaStop.signal;
      streamHls(audio, resource, offset, track.offset_ms + track.duration_ms, this.sync.identity, signal, async ms => {
        const at = positionAt(this.current, ms);
        const receipt = await this.select(this.branch!, at, signal);
        const ready = await this.sessions.ready(receipt, signal);
        signal.throwIfAborted();
        const following = mediaFor(ready, at);
        if (!following || following.kind !== "manifests") throw new Error("缺少后续播放窗口");
        return following;
      }, error => {
        if (this.audio !== audio) return;
        this.failed = true;
        this.showError(error);
        this.requestRecovery(audio);
      });
    } else if (resource.kind === "tracks" && resource.etag) {
      // The URL stays stable across snapshot repairs. Bypass cached bytes from
      // the old copy when a playback selection returns a different validator.
      const source = new URL(resource.url, window.location.origin);
      source.searchParams.set("media_etag", resource.etag);
      audio.src = source.href;
    } else {
      audio.src = resource.url;
    }
    return audio;
  }

  private async playAudio(audio: HTMLAudioElement, signal: AbortSignal): Promise<void> {
    const deadline = AbortSignal.any([signal, AbortSignal.timeout(10_000)]);
    deadline.throwIfAborted();
    let aborted: () => void = () => {};
    try {
      await Promise.race([audio.play(), new Promise<never>((_, reject) => {
        aborted = () => reject(deadline.reason);
        deadline.addEventListener("abort", aborted, { once: true });
      })]);
    } catch (error) {
      if (this.audio === audio && !signal.aborted) audio.pause();
      throw error;
    } finally {
      deadline.removeEventListener("abort", aborted);
    }
  }

  private ready(audio: HTMLAudioElement, signal: AbortSignal): Promise<void> {
    if (audio.error) return Promise.reject(new Error("媒体暂不可读，请重试播放"));
    return audio.readyState >= HTMLMediaElement.HAVE_METADATA ? Promise.resolve() : this.wait(audio, "loadedmetadata", signal);
  }

  private wait(audio: HTMLAudioElement, event: string, signal: AbortSignal): Promise<void> {
    const timeout = AbortSignal.any([signal, AbortSignal.timeout(10_000)]);
    return new Promise((resolve, reject) => {
      const clear = () => {
        timeout.removeEventListener("abort", aborted);
        audio.removeEventListener("error", failed);
        audio.removeEventListener(event, success);
      };
      const aborted = () => { clear(); reject(timeout.reason); };
      const success = () => { clear(); resolve(); };
      const failed = () => { clear(); reject(new Error("媒体暂不可读，请重试播放")); };
      if (timeout.aborted) { aborted(); return; }
      timeout.addEventListener("abort", aborted, { once: true });
      audio.addEventListener(event, success, { once: true });
      audio.addEventListener("error", failed, { once: true });
    });
  }

  private position(): Position {
    if (!this.audio || !this.track) return this.cursor;
    const track = this.track;
    const limit = track.offset_ms + track.duration_ms;
    return positionAt(this.current, Math.min(limit - 1, this.resource!.time_origin_ms + this.audio.currentTime * 1000));
  }

  private capture(position = this.position()): void {
    if (!this.audio || this.sampleAt === undefined) return;
    if (!this.branch) {
      this.emit("listen", position);
      this.sampleAt = performance.now();
      return;
    }
    const now = performance.now();
    const span = position.book_ms - this.branch.last.book_ms;
    const elapsed = Math.min(120_000, now - this.sampleAt, span / this.audio.playbackRate);
    if (elapsed < 1) return;
    this.sampleAt = now;
    this.emit("listen", position, Math.round(elapsed));
  }

  private emit(action: "play" | "pause" | "seek" | "stop" | "listen", position: Position, elapsed?: number): void {
    try {
      if (!this.branch || this.branch.historyOnly) return;
      this.branch.add(action, position, elapsed);
      void this.branch.flush();
    } catch (error) {
      this.audio?.pause();
      this.sampleAt = undefined;
      this.intended = false;
      this.status.textContent = error instanceof Error ? error.message : "浏览器无法保存播放进度";
    }
  }

  private pause(record: boolean): void {
    if (!this.audio) return;
    this.capture();
    this.sampleAt = undefined;
    this.audio.pause();
    const position = this.position();
    this.display(position);
    if (record) this.emit("pause", position);
    if (record) this.state("paused", "已暂停");
  }

  private async recover(signal: AbortSignal): Promise<void> {
    const branch = this.branch;
    if (!branch || !this.playback) return;
    this.attemptedRecovery = true;
    this.pause(false);
    this.state("reconnecting", "正在重新连接");
    const position = branch.last;
    const resource = this.playback.state === "ready" ? mediaFor(this.playback, position) : undefined;
    if (resource?.kind === "tracks") {
      await authorized(this.sync.identity, resource.url.slice("/api/v1".length), "HEAD", undefined, undefined, signal);
    }
    const description = await this.select(branch, position, signal);
    signal.throwIfAborted();
    this.cancelMedia();
    await this.apply(description, position, false, signal);
  }

  private cancelMedia(): void {
    const old = this.audio;
    this.audio = undefined;
    this.track = undefined;
    this.resource = undefined;
    this.mediaStop?.abort();
    this.mediaStop = undefined;
    clearTimeout(this.stallTimer);
    this.bufferedSeek = undefined;
    delete this.panel.dataset.playing;
    if (!old) return;
    old.pause();
    old.removeAttribute("src");
    old.load();
    old.remove();
  }

  private finish(): void {
    this.intended = false;
    const branch = this.branch;
    if (branch) {
      let position = branch.last;
      if (this.audio && this.audio.played.length > 0 && this.cursor.book_ms !== this.current.duration_ms) {
        if (this.bufferedSeek) position = this.cursor;
        else if (!this.audio.seeking) position = this.position();
      }
      this.capture(position);
      this.display(position);
      if (branch.hasProgressEvents) this.emit("stop", position);
      branch.finish();
    }
    this.sampleAt = undefined;
    this.cancelMedia();
    this.branch = undefined;
    this.playback = undefined;
    this.pendingTarget = undefined;
    this.renewal = undefined;
    this.failed = this.attemptedRecovery = false;
    this.feedbackError = undefined;
    this.controls();
  }

  async flushBeforeLogout(): Promise<boolean> {
    this.cancelPlaybackWork();
    const branch = this.branch;
    this.finish();
    if (branch) await Promise.race([branch.flush(true), new Promise(resolve => setTimeout(resolve, 3500))]);
    return !this.sync.hasUnconfirmedProgress();
  }

  dispose(close = true): void {
    this.cancelPlaybackWork();
    if (close) this.finish();
    else {
      this.capture();
      this.cancelMedia();
    }
    this.lifecycle.abort();
    this.panel.remove();
  }
}
