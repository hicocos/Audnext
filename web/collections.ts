import { describeError } from "./account.js";
import { ApiError, type Page } from "./api.js";

interface Entry { item_id: string; title: string }
interface Collection { collection_id: string; revision: number; name: string | null; items: Entry[] }
type Request = <T>(path: string, method?: string, data?: object, key?: string) => Promise<T>;

const queueId = "00000000-0000-0000-0000-000000000000";

function control(label: string, action: () => void, description?: string): HTMLButtonElement {
  const button = document.createElement("button");
  button.type = "button";
  button.textContent = label;
  if (description) button.setAttribute("aria-label", description);
  button.onclick = action;
  return button;
}

function statusLine(): HTMLParagraphElement {
  const status = document.createElement("p");
  status.className = "reader-status";
  status.setAttribute("role", "status");
  return status;
}

function heading(title: string): HTMLHeadingElement {
  const node = document.createElement("h3");
  node.textContent = title;
  return node;
}

function revisionMismatch(error: unknown): boolean {
  return error instanceof ApiError && error.code === "REVISION_MISMATCH";
}

export class Collections {
  private view = 0;
  private account = 0;
  private readonly expanded = new Set([queueId]);
  private readonly adding = new Map<string, Promise<void>>();
  private readonly picking = new WeakSet<HTMLElement>();
  private readonly receipts = new Map<string, { fingerprint: string; key: string }>();

  constructor(private readonly host: HTMLElement, private readonly request: Request,
    private readonly notice: (message: string, error?: boolean) => void,
    private readonly open: (id: string, trigger: HTMLElement) => void) {}

  clear(): void {
    this.view++;
    this.account++;
    this.expanded.clear();
    this.expanded.add(queueId);
    this.adding.clear();
    this.receipts.clear();
    this.host.replaceChildren();
  }

  private async list(): Promise<Collection[]> {
    return (await this.request<{ items: Collection[] }>("/me/collections")).items;
  }

  private path(id: string): string { return `/me/collections/${id}`; }

  private async replace(row: Collection, items: string[], name = row.name): Promise<number> {
    const { collection_id } = row;
    const payload = {
      expected_revision: row.revision, name, item_ids: items, base_item_ids: row.items.map(entry => entry.item_id),
    };
    const fingerprint = JSON.stringify(payload);
    let attempt = this.receipts.get(collection_id);
    if (!attempt || attempt.fingerprint !== fingerprint) {
      attempt = { fingerprint, key: crypto.randomUUID() };
      this.receipts.set(collection_id, attempt);
    }
    const clear = () => {
      if (this.receipts.get(collection_id) === attempt) this.receipts.delete(collection_id);
    };
    try {
      const result = await this.request<{ revision: number }>(this.path(collection_id), "PUT", payload, attempt.key);
      clear();
      return result.revision;
    } catch (error) {
      if (error instanceof ApiError && error.status < 500 && error.status !== 408) clear();
      throw error;
    }
  }

  private add(id: string, item: string): Promise<void> {
    const key = `${id}/${item}`;
    const alreadyAdding = this.adding.get(key);
    if (alreadyAdding) return alreadyAdding;
    const account = this.account;
    const append = async () => {
      const row = (await this.list()).find(entry => entry.collection_id === id);
      if (account !== this.account) return;
      if (!row) throw new ApiError(404, "NOT_FOUND", "书单已删除，请重新打开书单列表", 0);
      const items = row.items.map(entry => entry.item_id);
      if (!items.includes(item)) await this.replace(row, [...items, item]);
    };
    const pending = append().catch(async error => {
      if (!revisionMismatch(error) || account !== this.account) throw error;
      await append();
    }).finally(() => {
      if (this.adding.get(key) === pending) this.adding.delete(key);
    });
    this.adding.set(key, pending);
    return pending;
  }

  async enqueue(item: string): Promise<void> {
    const account = this.account;
    try {
      await this.add(queueId, item);
      if (account === this.account) this.notice("已加入 App 收听队列");
    } catch (error) {
      if (account === this.account) this.notice(describeError(error), true);
    }
  }

  async pick(item: string, host: HTMLElement): Promise<void> {
    if (this.picking.has(host)) return;
    this.picking.add(host);
    const account = this.account;
    const active = () => account === this.account && host.isConnected;
    const status = statusLine();
    status.textContent = "正在读取书单…";
    host.replaceChildren(status);
    try {
      const lists = (await this.list()).filter(row => row.name !== null);
      if (!active()) return;
      status.textContent = lists.length ? "" : "暂无书单，可从我的收藏与书单创建";
      if (!lists.length) return;
      const options = document.createElement("ul");
      options.className = "personal-pick-list";
      for (const list of lists) {
        const row = document.createElement("li");
        const title = document.createElement("span");
        title.textContent = list.name;
        const added = () => {
          add.textContent = "已加入";
          add.setAttribute("aria-label", `已加入《${list.name}》书单`);
          add.disabled = true;
        };
        const add = control("加入", async () => {
          if (!active() || add.disabled) return;
          add.disabled = true;
          status.textContent = "";
          try {
            await this.add(list.collection_id, item);
            if (active()) {
              added();
              status.textContent = "已加入书单";
            }
          } catch (error) {
            if (active()) {
              status.textContent = describeError(error);
              add.disabled = false;
            }
          }
        }, `加入《${list.name}》书单`);
        if (list.items.some(entry => entry.item_id === item)) added();
        row.append(title, add);
        options.append(row);
      }
      host.prepend(options);
    } catch (error) {
      if (active()) {
        status.textContent = describeError(error);
        host.append(control("重试读取书单", () => void this.pick(item, host)));
      }
    } finally { this.picking.delete(host); }
  }

  async show(): Promise<void> {
    const view = ++this.view;
    const status = statusLine();
    status.textContent = "正在读取收藏、书单和 App 收听队列…";
    this.host.replaceChildren(status);
    try {
      const [lists, favorites] = await Promise.all([this.list(), this.request<Page<{ item: Entry }>>("/me/shelf")]);
      if (this.view !== view) return;
      const saved = document.createElement("section");
      saved.className = "personal-favorites";
      const entries = document.createElement("ul");
      entries.className = "personal-entries";
      const empty = document.createElement("p");
      empty.textContent = "暂无收藏";
      const feedback = statusLine();
      let cursor = favorites.next_cursor;
      const showEmpty = () => { empty.hidden = entries.childElementCount > 0 || Boolean(cursor); };
      const more = control("更多收藏", async () => {
        if (!cursor || more.disabled) return;
        more.disabled = true;
        try {
          const next = await this.request<Page<{ item: Entry }>>(`/me/shelf?cursor=${encodeURIComponent(cursor)}`);
          if (this.view !== view) return;
          cursor = next.next_cursor;
          addFavorites(next);
          more.hidden = !cursor;
          feedback.textContent = "";
        } catch (error) {
          if (this.view === view) feedback.textContent = describeError(error);
        } finally { more.disabled = false; }
      });
      more.hidden = !cursor;
      const addFavorites = (page: Page<{ item: Entry }>) => {
        for (const { item } of page.items) {
          const row = document.createElement("li");
          const remove = control("取消收藏", async () => {
            if (remove.disabled) return;
            remove.disabled = true;
            try {
              await this.request(`/me/shelf/${item.item_id}`, "DELETE");
              if (this.view === view) {
                row.remove();
                showEmpty();
                feedback.textContent = "已取消收藏";
              }
            } catch (error) {
              if (this.view === view) feedback.textContent = describeError(error);
            } finally { remove.disabled = false; }
          }, `取消收藏《${item.title}》`);
          row.append(this.book(item, "favorite"), remove);
          entries.append(row);
        }
        showEmpty();
      };
      addFavorites(favorites);
      saved.append(heading("收藏"), entries, empty, more, feedback);
      const listsHeading = heading("我的书单");
      listsHeading.className = "personal-list-heading";
      const named = lists.filter(list => list.collection_id !== queueId);
      const queue = lists.find(list => list.collection_id === queueId);
      this.host.replaceChildren(saved);
      if (queue) this.host.append(this.render(queue, view));
      this.host.append(listsHeading, this.createList(view), ...named.map(list => this.render(list, view)));
      if (!named.length) {
        const none = document.createElement("p");
        none.textContent = "暂无书单";
        this.host.append(none);
      }
    } catch (error) {
      if (this.view !== view) return;
      status.textContent = describeError(error);
      this.host.append(control("重试", () => void this.show()));
    }
  }

  private nameField(text: string): { label: HTMLLabelElement; input: HTMLInputElement } {
    const label = document.createElement("label");
    const input = document.createElement("input");
    input.maxLength = 100;
    input.required = true;
    input.pattern = ".*\\S.*";
    input.enterKeyHint = "done";
    label.append(text, input);
    return { label, input };
  }

  private createList(view: number): HTMLFormElement {
    const form = document.createElement("form");
    form.className = "personal-list-form actions";
    const { label, input } = this.nameField("书单名称");
    const submit = document.createElement("button");
    submit.textContent = "新建书单";
    const status = statusLine();
    const id = crypto.randomUUID();
    form.append(label, submit, status);
    form.onsubmit = async event => {
      event.preventDefault();
      if (submit.disabled || view !== this.view) return;
      input.readOnly = submit.disabled = true;
      status.textContent = "正在创建书单…";
      try {
        await this.replace({ collection_id: id, revision: 0, name: input.value.trim(), items: [] }, []);
        if (view === this.view) {
          this.expanded.add(id);
          this.notice("书单已创建");
          await this.show();
        }
      } catch (error) {
        if (view === this.view) status.textContent = describeError(error);
      } finally { input.readOnly = submit.disabled = false; }
    };
    return form;
  }

  private render(initial: Collection, view: number): HTMLElement {
    const section = document.createElement("section");
    section.className = "personal-collection";
    const details = document.createElement("details");
    details.className = "nested-disclosure personal-list";
    const id = initial.collection_id;
    details.open = this.expanded.has(id);
    details.ontoggle = () => {
      if (this.view !== view) return;
      if (details.open) this.expanded.add(id);
      else this.expanded.delete(id);
    };
    const summary = document.createElement("summary");
    const title = heading(initial.name ?? "App 收听队列");
    summary.append(title);
    const items = document.createElement("ol");
    items.className = "personal-entries";
    const empty = document.createElement("p");
    empty.textContent = id === queueId ? "收听队列为空" : "书单还没有书目";
    const status = statusLine();
    const editor = document.createElement("form");
    editor.className = "personal-list-form actions";
    editor.hidden = true;
    const { label, input: draft } = this.nameField("书单新名称");
    const save = document.createElement("button");
    save.textContent = "保存名称";
    const confirm = document.createElement("div");
    confirm.className = "personal-list-actions";
    confirm.hidden = true;
    let collection = initial;
    let busy = false;

    const run = async (action: () => Promise<void>, trigger: HTMLElement) => {
      if (busy || view !== this.view) return;
      busy = true;
      section.setAttribute("aria-busy", "true");
      const buttons = section.querySelectorAll<HTMLButtonElement>("button:not(:disabled)");
      buttons.forEach(button => { button.disabled = true; });
      draft.readOnly = true;
      status.textContent = "正在保存…";
      try { await action(); }
      catch (error) {
        if (view !== this.view) return;
        try {
          if (!revisionMismatch(error) && !(error instanceof ApiError && error.status === 404)) throw error;
          const current = (await this.list()).find(list => list.collection_id === id);
          if (view !== this.view) return;
          if (!current) {
            this.expanded.delete(id);
            this.notice("书单已在其他设备删除");
            await this.show();
            return;
          }
          collection = current;
          renderItems();
          status.textContent = "书单已在其他设备更新。请核对最新内容后再操作。";
        } catch (reloadError) {
          if (view === this.view) status.textContent = describeError(reloadError);
        }
      } finally {
        busy = false;
        section.removeAttribute("aria-busy");
        draft.readOnly = false;
        buttons.forEach(button => { button.disabled = false; });
        if (view === this.view && (document.activeElement === document.body || !document.activeElement)) {
          (trigger.isConnected && !trigger.closest("[hidden]") ? trigger : summary).focus({ preventScroll: true });
        }
      }
    };

    const nameActions = document.createElement("div");
    nameActions.className = "personal-list-actions";
    if (initial.name !== null) {
      const rename = control("重命名", () => {
        draft.value = collection.name ?? "";
        editor.hidden = false;
        confirm.hidden = true;
        draft.focus();
      });
      const removeList = control("删除书单", () => {
        editor.hidden = true;
        confirm.hidden = false;
        remove.focus();
      });
      const remove = control("确认删除书单", () => void run(async () => {
        await this.request(`${this.path(id)}?expected_revision=${collection.revision}`, "DELETE");
        if (view === this.view) {
          this.expanded.delete(id);
          this.notice("书单已删除");
          await this.show();
        }
      }, remove));
      confirm.append(remove, control("取消删除", () => { confirm.hidden = true; removeList.focus(); }));
      editor.append(label, save, control("取消重命名", () => { editor.hidden = true; rename.focus(); }));
      editor.onsubmit = event => {
        event.preventDefault();
        void run(async () => {
          const name = draft.value.trim();
          if (name !== collection.name) {
            const revision = await this.replace(collection, collection.items.map(entry => entry.item_id), name);
            if (view !== this.view) return;
            collection = { ...collection, revision, name };
            title.textContent = name;
          }
          editor.hidden = true;
          status.textContent = "书单已重命名";
        }, rename);
      };
      nameActions.append(rename, removeList);
    }

    const change = async (entry: Entry, index: number, offset?: number) => {
      const next = collection.items.slice();
      next.splice(index, 1);
      if (offset !== undefined) next.splice(index + offset, 0, entry);
      const revision = await this.replace(collection, next.map(book => book.item_id));
      if (view !== this.view) return;
      collection = { ...collection, revision, items: next };
      renderItems();
      status.textContent = offset === undefined ? "已移除书目" : "已保存顺序";
      const target = offset === undefined ? next[Math.min(index, next.length - 1)] : entry;
      if (document.activeElement === document.body && target) {
        document.getElementById(`collection-${id}-${target.item_id}`)?.focus({ preventScroll: true });
      }
    };

    const renderItems = () => {
      title.textContent = collection.name ?? "App 收听队列";
      items.replaceChildren();
      empty.hidden = collection.items.length > 0;
      collection.items.forEach((entry, index) => {
        const row = document.createElement("li");
        const actions = document.createElement("div");
        actions.className = "personal-list-actions";
        const up = control("上移", () => void run(() => change(entry, index, -1), up), `上移《${entry.title}》`);
        const down = control("下移", () => void run(() => change(entry, index, 1), down), `下移《${entry.title}》`);
        const remove = control("移除", () => void run(() => change(entry, index), remove), `移除《${entry.title}》`);
        up.disabled = index === 0;
        down.disabled = index + 1 === collection.items.length;
        actions.append(up, down, remove);
        row.append(this.book(entry, id), actions);
        items.append(row);
      });
    };
    renderItems();
    details.append(summary, nameActions, editor, confirm, items, empty, status);
    section.append(details);
    return section;
  }

  private book(item: Entry, scope: string): HTMLButtonElement {
    const trigger = control(item.title, () => this.open(item.item_id, trigger));
    trigger.className = "personal-book";
    trigger.id = `collection-${scope}-${item.item_id}`;
    return trigger;
  }
}
