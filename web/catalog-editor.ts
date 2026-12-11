import { describeError } from "./account.js";

interface Entity { id: string; name: string; volume?: number | null }
interface Editable {
  item_id: string;
  revision: number;
  work_id: string;
  title: string;
  description: string | null;
  aliases: string[];
  tags: string[];
  authors: Entity[];
  narrators: Entity[];
  series: Entity[];
  permissions: { edit: boolean };
}
type Request = <T>(path: string, method?: string, data?: object, key?: string) => Promise<T>;

function field(form: HTMLElement, name: string, value: string, maxLength: number, multiline = false) {
  const label = document.createElement("label");
  label.textContent = name;
  const control = document.createElement(multiline ? "textarea" : "input");
  control.maxLength = maxLength;
  control.value = value;
  label.append(control);
  form.append(label);
  return control;
}

function lines(value: string): string[] {
  return [...new Set(value.split("\n").map(line => line.trim()).filter(Boolean))];
}

function submitButton(form: HTMLElement, label: string): HTMLButtonElement {
  const button = document.createElement("button");
  button.textContent = label;
  form.append(button);
  return button;
}

export class CatalogEditor {
  private selected = new Map<string, Editable>();
  private epoch = 0;
  private running = false;

  constructor(private readonly host: HTMLDetailsElement, private readonly request: Request,
    private readonly notice: (message: string, error?: boolean) => void) {}

  clear(): void {
    this.epoch++;
    this.running = false;
    this.selected.clear();
    this.host.hidden = true;
    this.host.open = false;
    this.host.replaceChildren();
  }

  detail(book: Editable, changed: () => void): HTMLElement {
    const details = document.createElement("details");
    const summary = document.createElement("summary");
    summary.textContent = "编辑书目";
    const form = document.createElement("form");
    details.append(summary, form);
    const title = field(form, "书名", book.title, 512);
    title.required = true;
    const desc = field(form, "简介", book.description ?? "", 8192, true);
    const aliases = field(form, "别名（每行一个）", book.aliases.join("\n"), 8192, true);
    const tags = field(form, "标签（每行一个）", book.tags.join("\n"), 8192, true);
    const work = field(form, "作品 ID（清空可拆为独立作品）", book.work_id, 36);
    const relations = [
      ["author_names", "作者（每行一个）", book.authors],
      ["narrator_names", "演播者（每行一个）", book.narrators],
      ["series_names", "系列（每行一个）", book.series],
    ] as const;
    const names = relations.map(([key, label, entities]) =>
      [key, entities.map(entity => entity.name), field(form, label, entities.map(entity => entity.name).join("\n"), 8192, true)] as const);
    const volumes = book.series.map(series => {
      const control = field(form, `《${series.name}》卷序`, String(series.volume ?? ""), 7) as HTMLInputElement;
      control.type = "number";
      control.min = "1";
      control.max = "1000000";
      return { series, control };
    });
    const button = submitButton(form, "保存人工元数据");
    const select = document.createElement("button");
    select.type = "button";
    select.textContent = "选择书目用于批量编辑标签";
    select.onclick = () => {
      if (this.selected.size >= 20 && !this.selected.has(book.item_id)) {
        this.notice("一次最多选择 20 本书", true);
        return;
      }
      this.selected.set(book.item_id, book);
      this.renderBatch();
      this.notice(`已选择 ${this.selected.size} 本书`);
    };
    details.append(select);
    form.onsubmit = async event => {
      event.preventDefault();
      const fields: Record<string, unknown> = {};
      if (title.value !== book.title) fields.title = title.value;
      if (desc.value !== (book.description ?? "")) fields.description = desc.value || null;
      if (work.value !== book.work_id) fields.work_id = work.value.trim() || null;
      const lists = [["aliases", book.aliases, aliases], ["tags", book.tags, tags], ...names] as const;
      for (const [key, previous, control] of lists) {
        const next = lines(control.value);
        if (JSON.stringify(previous) !== JSON.stringify(next)) fields[key] = next;
      }
      const editedVolumes: Record<string, number | null> = {};
      for (const { series, control } of volumes) {
        const next = control.value ? Number(control.value) : null;
        if ((series.volume ?? null) !== next) editedVolumes[series.id] = next;
      }
      if (Object.keys(editedVolumes).length) fields.series_volumes = editedVolumes;
      if (!Object.keys(fields).length) { this.notice("没有需要保存的修改"); return; }
      button.disabled = true;
      const epoch = this.epoch;
      try {
        await this.save(book, fields);
        if (epoch === this.epoch) {
          this.notice("人工元数据已保存");
          if (details.isConnected) changed();
        }
      } catch (error) {
        if (epoch === this.epoch) this.notice(describeError(error), true);
      } finally { button.disabled = false; }
    };
    return details;
  }

  private save(book: Editable, fields: Record<string, unknown>, key = crypto.randomUUID()): Promise<Editable> {
    return this.request(`/items/${book.item_id}/metadata`, "PATCH", { expected_revision: book.revision, fields }, key);
  }

  private renderBatch(): void {
    this.host.hidden = false;
    const summary = document.createElement("summary");
    summary.textContent = `批量编辑标签（${this.selected.size} 本）`;
    const form = document.createElement("form");
    const tags = field(form, "替换标签（每行一个，空白清空）", "", 8192, true);
    submitButton(form, "预览批量修改");
    const reset = document.createElement("button");
    reset.type = "button";
    reset.textContent = "清空所选书目";
    reset.onclick = () => { if (!this.running) this.clear(); };
    const result = document.createElement("div");
    result.setAttribute("aria-live", "polite");
    this.host.replaceChildren(summary, form, reset, result);
    form.onsubmit = event => {
      event.preventDefault();
      if (this.running) return;
      const epoch = this.epoch;
      const desired = lines(tags.value);
      const targets = [...this.selected.values()];
      const entries = document.createElement("ul");
      const rows = targets.map(book => {
        const row = document.createElement("li");
        row.textContent = `${book.title} · 修订 ${book.revision} · ${book.tags.join("、") || "无标签"} → ${desired.join("、") || "清空标签"}`;
        entries.append(row);
        return { book, row, key: crypto.randomUUID(), saved: false };
      });
      const confirm = document.createElement("button");
      confirm.type = "button";
      confirm.textContent = "确认修改所列书目";
      confirm.onclick = async () => {
        if (this.running) return;
        this.running = true;
        confirm.disabled = true;
        let failed = 0;
        try {
          for (const status of rows) {
            if (epoch !== this.epoch) return;
            if (status.saved) continue;
            try {
              await this.save(status.book, { tags: desired }, status.key);
              status.row.append(" · 已保存");
              status.saved = true;
            } catch (error) {
              status.row.append(` · ${describeError(error)}`);
              failed++;
            }
          }
        } finally {
          if (epoch === this.epoch) {
            this.running = false;
            confirm.disabled = failed === 0;
            confirm.textContent = failed ? "重试未确认项" : "已完成";
          }
        }
      };
      result.replaceChildren(entries, confirm);
      confirm.focus();
    };
  }
}
