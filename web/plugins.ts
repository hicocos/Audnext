import { ApiError } from "./api.js";

type Request = <T>(path: string, method?: string, data?: object, key?: string,
  signal?: AbortSignal, ifMatch?: string) => Promise<T>;
type Package = {
  id: string; name: string; description: string; author: string; version: string; digest: string;
  permissions: string[]; endpoints: { name: string; limit: number; fields: { name: string; source: string }[] }[];
};
type Installed = Package & { revision: string; enabled: boolean };
type Inspection = {
  package: Package; installed: Installed | null; action: "install" | "update" | "unchanged" | "version_conflict";
};
type Card = { id: string; name: string; description: string; author: string; enabled: boolean; installed?: Installed };
const packagesPath = "/admin/plugin-packages";
const byId = <T extends HTMLElement = HTMLElement>(id: string) => document.getElementById(id) as T;
function node<K extends keyof HTMLElementTagNameMap>(tag: K, text = "", className = "") {
  const item = document.createElement(tag);
  item.textContent = text;
  if (className) item.className = className;
  return item;
}
function action(text: string, run: () => void, className = "") {
  const button = node("button", text, className);
  button.type = "button";
  button.onclick = run;
  return button;
}
function message(error: unknown) {
  return error instanceof ApiError ? error.message : "连接中断，请刷新列表核对插件状态。";
}

export class PluginCenter {
  private scope?: AbortController;
  private cards: Card[] = [];
  private filter = "all";
  private busy = false;
  private filterButtons = byId("plugin-filters").querySelectorAll<HTMLButtonElement>("button");
  private dialog = byId<HTMLDialogElement>("plugin-dialog");
  private body = byId("plugin-dialog-body");
  private status = byId("plugin-status");
  private dialogStatus = byId("plugin-dialog-status");
  private list = byId("plugin-list");
  private search = byId<HTMLInputElement>("plugin-search");
  private dialogGeneration = 0;

  constructor(private request: Request) {
    this.filterButtons.forEach(button => button.onclick = () => {
      this.filter = button.dataset.filter!;
      this.draw();
    });
    this.search.oninput = () => this.draw();
    byId("plugin-upload").onclick = () => this.upload();
    byId("plugin-dialog-close").onclick = () => this.dialog.close();
    this.dialog.addEventListener("close", () => {
      if (!this.dialog.open) {
        this.dialogGeneration++;
        this.body.replaceChildren();
        this.dialogStatus.textContent = "";
      }
    });
  }

  close() {
    this.scope?.abort();
    this.scope = undefined;
    this.dialogGeneration++;
    this.dialog.close();
    this.body.replaceChildren();
    this.list.replaceChildren();
    this.cards = [];
    this.filter = "all";
    this.search.value = "";
    this.status.textContent = "";
    this.busy = false;
  }

  async open() {
    this.close();
    const scope = this.scope = new AbortController();
    this.status.textContent = "正在读取插件…";
    try {
      await this.load(scope.signal);
      if (!scope.signal.aborted) this.status.textContent = "";
    } catch (error) {
      if (!scope.signal.aborted) this.status.replaceChildren(message(error), " ", action("重新加载", () => void this.open()));
    }
  }

  private async load(signal: AbortSignal) {
    const [builtins, thirdParty] = await Promise.all([
      this.request<{items: {id: string; enabled: boolean}[]}>("/admin/plugins", "GET", undefined, undefined, signal),
      this.request<{items: Installed[]}>(packagesPath, "GET", undefined, undefined, signal),
    ]);
    if (signal.aborted) return;
    this.cards = [
      ...builtins.items.filter(item => item.id === "audiobookshelf").map(item => ({...item,
        name: "Audiobookshelf 兼容", author: "Audnext",
        description: "让支持 ABS API 的客户端连接书库，浏览授权书目并同步收听进度。",
      })),
      ...thirdParty.items.map(installed => ({...installed, installed})),
    ];
    this.draw();
  }

  private draw() {
    this.filterButtons.forEach(button => button.setAttribute("aria-pressed", String(this.filter === button.dataset.filter)));
    this.list.replaceChildren();
    const query = this.search.value.trim().toLowerCase();
    const visible = this.cards.filter(card => (this.filter === "all" || card.enabled === (this.filter === "enabled"))
      && [card.name, card.author, card.id].some(value => value.toLowerCase().includes(query)));
    for (const card of visible) {
      const row = node("article", "", "plugin-card");
      const mark = node("div", card.installed ? Array.from(card.name.trim())[0] : "ABS", "plugin-mark");
      mark.dataset.builtin = String(!card.installed);
      mark.setAttribute("aria-hidden", "true");
      const info = node("div", "", "plugin-card-info");
      info.append(node("small", card.installed ? `第三方 · ${card.author} · v${card.installed.version}` : "书库内置"),
        node("h2", card.name), node("p", card.description));
      const controls = node("div", "", "plugin-controls");
      const toggle = action(card.enabled ? "已启用" : "已停用", () => {
        void this.write(async signal => {
          if (card.installed) {
            await this.request(packagesPath + "/" + card.id, "PUT", {enabled: !card.enabled, expected_revision: card.installed.revision}, undefined, signal);
          } else {
            await this.request("/admin/plugins/audiobookshelf", "PUT", {enabled: !card.enabled}, undefined, signal);
          }
        }, card.name + (card.enabled ? "已停用" : "已启用"), toggle.id);
      }, "plugin-switch");
      toggle.setAttribute("role", "switch");
      toggle.id = "plugin-switch-" + card.id;
      toggle.setAttribute("aria-label", card.name);
      toggle.setAttribute("aria-checked", String(card.enabled));
      const details = action("查看详情", () => this.details(card));
      controls.append(toggle, details);
      row.append(mark, info, controls);
      this.list.append(row);
    }
    if (!visible.length) this.list.append(node("p", query ? "没有匹配的插件。" : "此状态下暂无插件。", "plugin-empty"));
  }

  private panel(title: string) {
    this.dialogGeneration++;
    this.body.replaceChildren();
    this.dialogStatus.textContent = "";
    byId("plugin-dialog-title").textContent = title;
    if (!this.dialog.open) this.dialog.showModal();
  }

  private packageInfo(pkg: Package) {
    this.body.append(node("p", pkg.description), node("p", `${pkg.author} · v${pkg.version}`, "plugin-byline"),
      node("h3", "申请的权限"), node("p", "读取调用者获准访问的已发布书目。"), node("h3", "新增接口"));
    const endpoints = node("ul", "", "plugin-endpoints");
    for (const endpoint of pkg.endpoints) {
      const item = node("li");
      item.append(node("code", "/extensions/" + pkg.id + "/" + endpoint.name),
        node("small", `最多 ${endpoint.limit} 条 · ${endpoint.fields.map(field => field.name).join("、")}`));
      endpoints.append(item);
    }
    this.body.append(endpoints);
  }

  private details(card: Card) {
    this.panel(card.name);
    if (!card.installed) {
      this.body.append(node("p", card.description), node("h3", "客户端服务器地址"),
        node("code", location.origin + "/abs", "plugin-address"),
        node("p", "启用后在客户端填写此地址，使用普通读者账号登录。停用会使已签发的 ABS 登录凭据失效。"),
        node("h3", "访问权限"), node("p", "仅展示读者获准访问的书目。封面需要登录凭据，播放还需要受信 App 连接；直接请求匿名封面或音轨的客户端可能显示占位图或无法播放。"));
      return;
    }
    const installed = card.installed;
    this.packageInfo(installed);
    this.body.append(action("上传新版本", () => this.upload(installed.id)),
      action("卸载插件", () => {
        this.panel("卸载" + card.name + "？");
        this.body.append(node("p", "卸载后，此插件提供的接口将停止服务。"),
          action("取消", () => this.details(card)), action("确认卸载", () => void this.write(signal =>
            this.request(packagesPath + "/" + installed.id, "DELETE", undefined, undefined, signal, '"' + installed.revision + '"'),
            card.name + "已卸载"), "plugin-danger"));
      }, "plugin-danger"));
  }

  private upload(expectedId?: string) {
    this.panel(expectedId ? "上传新版本" : "上传插件包");
    const file = node("input");
    file.type = "file";
    file.accept = ".json,application/json";
    file.id = "plugin-file";
    const label = node("label", "选择 .abplugin.json 文件（最大 16 KiB）", "plugin-file-label");
    label.htmlFor = file.id;
    const guide = node("details", "", "plugin-guide");
    const sample = node("a", "下载书目导出示例");
    sample.href = new URL("./catalog-export.abplugin.json", import.meta.url).href;
    sample.download = "catalog-export.abplugin.json";
    guide.append(node("summary", "制作自己的插件"), node("p", "下载示例，用文本编辑器修改名称、作者、筛选条件和返回字段，再上传检查。升级同一插件时保留 id 并提高版本号。"), sample);
    this.body.append(label, file, guide);
    file.onchange = async () => {
      const scope = this.scope;
      const selected = file.files?.[0];
      if (!selected || !scope) return;
      const generation = ++this.dialogGeneration;
      if (selected.size > 16384) { this.dialogStatus.textContent = "插件包超过 16 KiB，请重新选择。"; return; }
      this.dialogStatus.textContent = "正在检查插件包…";
      try {
        const raw = await selected.text();
        const result = await this.request<Inspection>(packagesPath + "/inspect", "POST", {package: raw}, undefined, scope.signal);
        if (scope.signal.aborted || generation !== this.dialogGeneration || !this.dialog.open) return;
        if (expectedId && expectedId !== result.package.id) { this.dialogStatus.textContent = "请选择同一插件的新版本。"; return; }
        this.panel(result.package.name);
        this.packageInfo(result.package);
        const update = result.action === "update";
        this.body.append(action("重新选择", () => this.upload(expectedId)));
        if (!update && result.action !== "install") {
          this.dialogStatus.textContent = result.action === "unchanged" ? "已安装相同的插件包。" : "更新包的版本须高于已安装版本。";
          return;
        }
        this.dialogStatus.textContent = update ? `当前版本 v${result.installed!.version}。更新后需重新启用。` : "安装后可在插件中心启用。";
        this.body.append(action(update ? "确认更新" : "确认安装", () => void this.write(signal =>
          this.request(packagesPath, "POST", {package: raw, digest: result.package.digest, expected_revision: result.installed?.revision ?? null}, undefined, signal),
          result.package.name + (update ? "已更新，请检查后启用" : "已安装")), "primary-button"));
      } catch (error) {
        if (!scope.signal.aborted && generation === this.dialogGeneration) this.dialogStatus.textContent = message(error);
      }
    };
  }

  private async write(change: (signal: AbortSignal) => Promise<unknown>, success: string, focusId?: string) {
    const scope = this.scope;
    if (this.busy || !scope) return;
    this.busy = true;
    const target = this.dialog.open ? this.dialogStatus : this.status;
    target.textContent = "正在保存…";
    try {
      await change(scope.signal);
      if (scope.signal.aborted) return;
      this.dialog.close();
      await this.load(scope.signal);
      if (scope.signal.aborted) return;
      this.status.textContent = success;
      if (focusId) (document.getElementById(focusId) ?? this.search).focus({preventScroll: true});
    } catch (error) {
      if (!scope.signal.aborted) {
        const current = this.dialog.open ? this.dialogStatus : this.status;
        current.replaceChildren(message(error), " ", action("刷新列表", () => void this.open()));
      }
    } finally {
      if (scope === this.scope) this.busy = false;
    }
  }
}
