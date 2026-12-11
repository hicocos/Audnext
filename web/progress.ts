import { describeError } from "./account.js";
import { ApiError, type Page } from "./api.js";

export interface Position {
  media_version_id: string;
  track_id: string;
  track_ms: number;
  book_ms: number;
}

export interface Timeline {
  media_version_id: string;
  tracks?: { track_id: string }[] | null;
  chapters: { title: string; start_ms: number }[];
}

interface Completion { revision: number; completed: boolean }
interface Bookmark { bookmark_id: string; revision: number; position: Position; note: string }
interface Conflict {
  conflict_id: string;
  reasons: string[];
  branch_position: Position;
  current: { revision: number; position: Position | null };
  current_media_version_id: string | null;
}
interface HistoryEntry {
  event_id: string;
  interval_start: Position;
  position: Position;
  listened_ms: number;
  client_at: string | null;
  committed_at: string;
}

type Request = <T>(path: string, method?: string, data?: object, key?: string) => Promise<T>;

export function duration(ms: number | null): string {
  if (ms === null) return "时长未知";
  const seconds = Math.floor(ms / 1000);
  const hours = Math.floor(seconds / 3600);
  return `${hours ? hours + " 小时 " : ""}${Math.floor(seconds / 60) % 60} 分 ${seconds % 60} 秒`;
}

function exactDuration(ms: number): string {
  const millis = ms % 1000;
  return millis ? `${duration(ms)} ${millis} 毫秒` : duration(ms);
}

function button(label: string, action: () => void): HTMLButtonElement {
  const control = document.createElement("button");
  control.type = "button";
  control.textContent = label;
  control.onclick = action;
  return control;
}

function statusLine(): HTMLParagraphElement {
  const status = document.createElement("p");
  status.className = "reader-status";
  status.setAttribute("role", "status");
  return status;
}

function disclosure(label: string, className: string): HTMLDetailsElement {
  const details = document.createElement("details");
  details.className = className;
  const summary = document.createElement("summary");
  summary.textContent = label;
  details.append(summary);
  return details;
}

function historyRow(entry: HistoryEntry): HTMLLIElement {
  const time = document.createElement("time");
  time.dateTime = entry.client_at ?? entry.committed_at;
  time.textContent = new Date(time.dateTime).toLocaleString("zh-CN", {
    dateStyle: "medium", timeStyle: "medium",
  });
  const timestamp = document.createElement("div");
  timestamp.append(entry.client_at ? "收听于 " : "同步于 ", time);
  const listened = document.createElement("strong");
  listened.textContent = `收听 ${exactDuration(entry.listened_ms)}`;
  const position = document.createElement("div");
  position.className = "reader-secondary";
  position.textContent = `位置 ${exactDuration(entry.interval_start.book_ms)} 至 ${exactDuration(entry.position.book_ms)}`;
  const row = document.createElement("li");
  row.append(timestamp, listened, position);
  return row;
}

function showHistory(request: Request, signal: AbortSignal): HTMLDetailsElement {
  const panel = disclosure("收听历史", "disclosure reader-history");
  const list = document.createElement("ol");
  list.className = "reader-rows";
  const status = statusLine();
  const seen = new Set<string>();
  let cursor: string | null = null;
  let requested = false;
  const more = button("加载更多历史", () => void load());
  more.hidden = true;

  async function load(): Promise<void> {
    if (signal.aborted || more.disabled) return;
    requested = true;
    more.disabled = true;
    status.textContent = "正在读取收听历史…";
    try {
      const query = new URLSearchParams({ limit: "10" });
      if (cursor) query.set("cursor", cursor);
      const page = await request<Page<HistoryEntry>>(`/history?${query}`);
      signal.throwIfAborted();
      for (const entry of page.items) {
        if (seen.has(entry.event_id)) continue;
        seen.add(entry.event_id);
        list.append(historyRow(entry));
      }
      cursor = page.next_cursor;
      status.textContent = seen.size ? "" : "暂无收听历史";
      more.textContent = "加载更多历史";
      more.hidden = !cursor;
    } catch (error) {
      if (signal.aborted) return;
      status.textContent = describeError(error);
      more.textContent = "重试读取历史";
      more.hidden = false;
    } finally { more.disabled = false; }
  }

  panel.ontoggle = () => { if (panel.open && !requested) void load(); };
  panel.append(list, status, more);
  return panel;
}

export function showProgress(id: string, request: Request, signal: AbortSignal): HTMLElement {
  const tools = document.createElement("div");
  tools.className = "reader-tools";
  const state = document.createElement("div");
  state.className = "reader-completion";
  const done = document.createElement("input");
  done.type = "checkbox";
  done.disabled = true;
  const completionLabel = document.createElement("label");
  completionLabel.append(done, "已听完");
  const completionStatus = statusLine();
  const retryCompletion = button("重试读取听完状态", () => void loadCompletion());
  retryCompletion.hidden = true;
  state.append(completionLabel, completionStatus, retryCompletion);

  const panel = disclosure("收听进度与书签", "book-progress");
  const location = statusLine();
  const status = statusLine();
  const form = document.createElement("form");
  form.className = "reader-form actions";
  const note = document.createElement("input");
  note.maxLength = 2048;
  note.required = true;
  note.enterKeyHint = "done";
  const label = document.createElement("label");
  label.append("书签备注", note);
  const save = document.createElement("button");
  save.textContent = "将已同步的进度保存为书签";
  save.disabled = true;
  form.append(label, save);
  const list = document.createElement("ul");
  list.className = "reader-rows";
  const empty = document.createElement("p");
  empty.textContent = "暂无书签";
  empty.hidden = true;
  const conflicts = document.createElement("div");
  conflicts.className = "reader-conflicts";
  const conflictStatus = statusLine();
  const preview = document.createElement("div");
  let position: Position | null = null;
  let completion: Completion | undefined;
  let cursor: string | null = null;
  let attempted = false;
  let busy = false;
  const rows = new Map<string, HTMLLIElement>();
  const selected = new Map<string, Bookmark>();
  const receipts = new Map<string, { fingerprint: string; key: string }>();
  const data: Request = (path, method, payload, key) =>
    request(`/items/${id}${path}`, method, payload, key);

  async function write<T>(scope: string, path: string, method: string, payload?: object, send = data): Promise<T> {
    const fingerprint = JSON.stringify([path, method, payload]);
    let attempt = receipts.get(scope);
    if (!attempt || attempt.fingerprint !== fingerprint) {
      attempt = { fingerprint, key: crypto.randomUUID() };
      receipts.set(scope, attempt);
    }
    try {
      const result = await send<T>(path, method, payload, attempt.key);
      receipts.delete(scope);
      signal.throwIfAborted();
      return result;
    } catch (error) {
      if (error instanceof ApiError && error.status < 500 && error.status !== 408) receipts.delete(scope);
      throw error;
    }
  }

  async function loadCompletion(): Promise<void> {
    if (signal.aborted || retryCompletion.disabled) return;
    retryCompletion.disabled = true;
    retryCompletion.hidden = true;
    completionStatus.textContent = "正在读取听完状态…";
    try {
      completion = await data<Completion>("/completion");
      signal.throwIfAborted();
      completionStatus.textContent = "";
    } catch (error) {
      if (signal.aborted) return;
      completion = undefined;
      completionStatus.textContent = describeError(error);
      retryCompletion.hidden = false;
    } finally {
      retryCompletion.disabled = false;
      done.checked = completion?.completed ?? false;
      done.disabled = !completion;
    }
  }

  done.onchange = async () => {
    if (!completion || done.disabled || signal.aborted) return;
    const completed = done.checked;
    const saved = completed ? "已标为听完" : "已取消听完标记";
    done.disabled = true;
    completionStatus.textContent = "正在保存听完状态…";
    try {
      completion = await write<Completion>("completion", "/completion", "PUT",
        { expected_revision: completion.revision, completed });
      completionStatus.textContent = saved;
    } catch (error) {
      if (signal.aborted) return;
      await loadCompletion();
      if (signal.aborted) return;
      if (completion?.completed === completed) completionStatus.textContent = saved;
      else if (completion) completionStatus.textContent = "保存失败。已读取最新听完状态。";
      else completionStatus.textContent = `${describeError(error)}。请重试读取听完状态。`;
    } finally {
      done.checked = completion?.completed ?? false;
      done.disabled = !completion;
    }
  };

  function run(action: () => Promise<void>, feedback = status): void {
    if (signal.aborted || busy) return;
    busy = true;
    panel.setAttribute("aria-busy", "true");
    feedback.textContent = "正在处理…";
    save.disabled = more.disabled = true;
    void action().then(() => {
      if (feedback.textContent === "正在处理…") feedback.textContent = "";
    }).catch(error => {
      if (!signal.aborted) feedback.textContent = describeError(error);
    }).finally(() => {
      busy = false;
      panel.removeAttribute("aria-busy");
      save.disabled = !position;
      more.disabled = false;
    });
  }

  async function loadPosition(): Promise<void> {
    try {
      ({ position } = await data<{ position: Position | null }>("/progress"));
      signal.throwIfAborted();
      location.textContent = position ? `已听至 ${duration(position.book_ms)}` : "暂无已同步的收听进度";
    } catch (error) {
      position = null;
      if (!signal.aborted) location.textContent = `收听进度读取失败。 ${describeError(error)}`;
    }
  }

  function updateList(): void {
    empty.hidden = rows.size > 0 || Boolean(cursor);
    more.hidden = !cursor;
  }

  function updateSelection(): void {
    preview.replaceChildren();
    review.disabled = !selected.size;
  }

  async function removeBookmark(bookmark: Bookmark): Promise<void> {
    const id = bookmark.bookmark_id;
    await write(id, `/bookmarks/${id}?expected_revision=${bookmark.revision}`, "DELETE");
    selected.delete(id);
    rows.get(id)?.remove();
    rows.delete(id);
    updateList();
  }

  function bookmarkRow(bookmark: Bookmark): HTMLLIElement {
    const id = bookmark.bookmark_id;
    const row = document.createElement("li");
    const choose = document.createElement("input");
    choose.type = "checkbox";
    choose.checked = selected.has(id);
    const select = document.createElement("label");
    const time = document.createElement("span");
    select.append(choose, time);
    choose.onchange = () => {
      if (choose.checked && selected.size === 25) {
        choose.checked = false;
        status.textContent = "一次最多选择 25 个书签";
        return;
      }
      if (choose.checked) selected.set(id, bookmark);
      else selected.delete(id);
      updateSelection();
    };
    const summary = document.createElement("p");
    summary.className = "reader-note";
    summary.textContent = bookmark.note;
    const actions = document.createElement("div");
    actions.className = "reader-actions";
    const feedback = statusLine();
    const editor = document.createElement("form");
    editor.className = "reader-form actions";
    editor.hidden = true;
    const value = document.createElement("input");
    value.value = bookmark.note;
    value.maxLength = 2048;
    value.required = true;
    value.enterKeyHint = "done";
    const field = document.createElement("label");
    const caption = document.createElement("span");
    field.append(caption, value);
    const showPosition = () => {
      const at = duration(bookmark.position.book_ms);
      time.textContent = at;
      choose.setAttribute("aria-label", `选择 ${at} 的书签`);
      caption.textContent = `${at} 的书签备注`;
    };
    showPosition();
    const submit = document.createElement("button");
    submit.textContent = "保存备注";
    const edit = button("编辑备注", () => {
      editor.hidden = false;
      confirmation.hidden = true;
      value.value = bookmark.note;
      value.focus();
    });
    const cancel = button("取消编辑", () => { editor.hidden = true; edit.focus(); });
    const confirmation = document.createElement("div");
    confirmation.className = "reader-actions";
    confirmation.hidden = true;
    const remove = button("删除书签", () => {
      confirmation.hidden = false;
      confirm.focus();
    });
    const confirm = button("确认删除书签", () => run(async () => {
      await removeBookmark(bookmark);
      updateSelection();
      status.textContent = "书签已删除";
      if (document.activeElement === document.body) panel.querySelector("summary")?.focus({ preventScroll: true });
    }, feedback));
    confirmation.append(confirm, button("取消删除", () => {
      confirmation.hidden = true;
      remove.focus();
    }));
    actions.append(edit, remove);
    editor.append(field, submit, cancel);
    editor.onsubmit = event => {
      event.preventDefault();
      run(async () => {
        const restoreFocus = editor.contains(document.activeElement);
        value.readOnly = submit.disabled = true;
        try {
          const updated = await write<Bookmark>(id, `/bookmarks/${id}`, "PATCH",
            { note: value.value, expected_revision: bookmark.revision });
          selected.delete(id);
          updateSelection();
          const replacement = bookmarkRow(updated);
          row.replaceWith(replacement);
          rows.set(id, replacement);
          status.textContent = "书签备注已保存";
          if (restoreFocus && (document.activeElement === document.body || !document.activeElement)) {
            replacement.querySelector("button")?.focus({ preventScroll: true });
          }
        } catch (error) {
          if (!(error instanceof ApiError) || !["REVISION_MISMATCH", "NOT_FOUND"].includes(error.code)) throw error;
          let after: string | null = null;
          do {
            const page: Page<Bookmark> = await data("/bookmarks" + (after ? `?cursor=${encodeURIComponent(after)}` : ""));
            signal.throwIfAborted();
            const latest = page.items.find(entry => entry.bookmark_id === id);
            if (latest) {
              bookmark = latest;
              summary.textContent = latest.note;
              showPosition();
              if (selected.has(id)) selected.set(id, latest);
              updateSelection();
              feedback.textContent = "备注已在其他设备修改。请核对上方最新备注，草稿已保留。";
              return;
            }
            after = page.next_cursor;
          } while (after);
          feedback.textContent = "该书签已删除，草稿仍可复制。";
        } finally { value.readOnly = submit.disabled = false; }
      }, feedback);
    };
    row.append(select, summary, actions, editor, confirmation, feedback);
    return row;
  }

  async function listBookmarks(after: string | null = null): Promise<void> {
    const page = await data<Page<Bookmark>>("/bookmarks" + (after ? `?cursor=${encodeURIComponent(after)}` : ""));
    signal.throwIfAborted();
    if (!after) {
      rows.clear();
      selected.clear();
      list.replaceChildren();
      updateSelection();
    }
    for (const bookmark of page.items) {
      if (rows.has(bookmark.bookmark_id)) continue;
      const row = bookmarkRow(bookmark);
      rows.set(bookmark.bookmark_id, row);
      list.append(row);
    }
    cursor = page.next_cursor;
    updateList();
  }

  form.onsubmit = event => {
    event.preventDefault();
    run(async () => {
      if (!position) return;
      note.readOnly = true;
      try {
        const bookmark = await write<Bookmark>("new", "/bookmarks", "POST", { position, note: note.value });
        note.value = "";
        if (!rows.has(bookmark.bookmark_id)) {
          const row = bookmarkRow(bookmark);
          rows.set(bookmark.bookmark_id, row);
          list.prepend(row);
        }
        updateList();
        status.textContent = "书签已保存";
      } finally { note.readOnly = false; }
    });
  };
  const more = button("更多书签", () => run(() => listBookmarks(cursor)));
  more.hidden = true;
  const review = button("预览删除所选书签", () => {
    const bookmarks = [...selected.values()];
    const planned = document.createElement("ul");
    planned.className = "reader-rows";
    for (const bookmark of bookmarks) {
      const row = document.createElement("li");
      row.textContent = `${duration(bookmark.position.book_ms)} · ${bookmark.note}`;
      planned.append(row);
    }
    const confirm = button(`确认删除 ${bookmarks.length} 个书签`, () => run(async () => {
      confirm.disabled = true;
      for (const [index, bookmark] of bookmarks.entries()) {
        signal.throwIfAborted();
        try {
          await removeBookmark(bookmark);
          planned.children[index].append(" · 已删除");
        } catch (error) {
          planned.children[index].append(` · ${describeError(error)}`);
        }
      }
      review.disabled = !selected.size;
    }));
    const close = button("关闭预览", updateSelection);
    preview.replaceChildren(planned, confirm, close);
    confirm.focus();
  });
  review.disabled = true;

  const checkConflicts = button("检查续听进度冲突", () => run(async () => {
    const page = await request<Page<Conflict>>(`/sync/conflicts?state=pending&limit=1&item_id=${id}`);
    signal.throwIfAborted();
    const [conflict] = page.items;
    conflicts.replaceChildren();
    if (!conflict) {
      conflictStatus.textContent = "暂无待处理的进度冲突";
      return;
    }
    const current = conflict.current.position;
    const message = document.createElement("p");
    message.textContent = `当前进度 ${current ? duration(current.book_ms) : "尚无"} · 另一会话的进度 ${duration(conflict.branch_position.book_ms)}`;
    conflicts.append(message);
    const version = conflict.current_media_version_id;
    if (!version) return;
    const actions = document.createElement("div");
    actions.className = "reader-actions";
    for (const [choice, title] of [["current", "保留当前进度"], ["branch", "使用另一会话的进度"]] as const) {
      if (choice === "branch" && conflict.reasons.includes("unmapped_media_version")) continue;
      actions.append(button(title, () => run(async () => {
        await write(conflict.conflict_id, `/sync/conflicts/${conflict.conflict_id}/resolve`, "POST", {
          expected_revision: conflict.current.revision, expected_media_version_id: version, choice,
        }, request);
        conflicts.replaceChildren();
        await loadPosition();
        conflictStatus.textContent = "进度冲突已解决";
      }, conflictStatus)));
    }
    conflicts.append(actions);
  }, conflictStatus));

  const reload = () => run(async () => {
    attempted = true;
    // Keep both loads inside the busy scope even when the bookmark request fails first.
    const [, bookmarks] = await Promise.allSettled([loadPosition(), listBookmarks()]);
    if (bookmarks.status === "rejected") throw bookmarks.reason;
  });
  panel.ontoggle = () => { if (panel.open && !attempted) reload(); };
  const actions = document.createElement("div");
  actions.className = "reader-actions";
  actions.append(review, checkConflicts, button("刷新进度与书签", reload));
  panel.append(location, form, status, list, empty, more, actions, preview, conflicts, conflictStatus);
  tools.append(state, panel, showHistory(data, signal));
  void loadCompletion();
  return tools;
}
