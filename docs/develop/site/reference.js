"use strict";

const specs = JSON.parse(document.querySelector("#specs").textContent);
const element = id => document.getElementById(id);
const byID = new Map();
const featured = [
  ["publicSiteRules", "login", "refresh", "listLibraries", "listItems", "getItem",
   "createPlaybackSession", "getPlaybackDescription", "commitBatch", "closePlaybackSession"],
  ["getAbsStatus", "postAbsLogin", "postAbsRefresh", "getAbsLibraries", "getAbsLibraryItems",
   "getAbsItem", "postAbsPlay", "getAbsSessionTrack", "postAbsSync", "postAbsClose"],
];
const authLabels = {
  accessBearer: "设备 Bearer", accessCookie: "网页 Cookie", appMutualTLS: "设备 mTLS",
  metricsBearer: "监控 Bearer", refreshCookie: "刷新 Cookie",
  absAccessBearer: "ABS Bearer", absAccessQuery: "ABS token 参数",
  absRefreshHeader: "x-refresh-token", absRefreshCookie: "refresh_token Cookie",
};
const operations = specs.map((spec, scope) => {
  const entries = [];
  for (const [path, item] of Object.entries(spec.paths)) {
    for (const [verb, op] of Object.entries(item)) {
      if (!op.operationId) continue;
      const method = verb.toUpperCase();
      const url = spec.servers[0].url.replace(/\/$/, "") + path;
      const id = "op-" + op.operationId;
      const rank = featured[scope].indexOf(op.operationId);
      const entry = { scope, method, url, op, id, item, rank: rank < 0 ? Infinity : rank,
        search: [method, url, op.operationId, op.summary, ...op.tags].join(" ").toLowerCase() };
      byID.set(id, entry);
      entries.push(entry);
    }
  }
  return entries.sort((a, b) => a.rank - b.rank || a.url.localeCompare(b.url));
});

function node(tag, className, ...children) {
  const el = document.createElement(tag);
  if (className) el.className = className;
  el.append(...children);
  return el;
}

function table(headers, rows) {
  const line = (tag, values) => node("tr", "", ...values.map(v => node(tag, "", v)));
  return node("div", "table-wrap", node("table", "",
    node("thead", "", line("th", headers)), node("tbody", "", ...rows.map(row => line("td", row)))));
}

function disclosure(summary, ...content) {
  return node("details", "nested", node("summary", "", summary), ...content);
}

let scope = 0;
let page = 0;
const size = 10;
const list = element("operations");
const query = element("query");
const method = element("method");
const tag = element("tag");

function resolve(value) {
  if (!value?.$ref) return value;
  const target = value.$ref.split("/").slice(1).reduce((obj, key) => obj[key], specs[scope]);
  return { ...target, ...value };
}

function typeName(schema) {
  if (schema === false) return "禁止";
  if (!schema || schema === true) return "任意";
  if (schema.$ref) return schema.$ref.split("/").at(-1);
  if ("const" in schema) return JSON.stringify(schema.const);
  if (schema.enum) return schema.enum.join(" | ");
  if (schema.type === "array") return typeName(schema.items ?? {}) + "[]";
  if (schema.format) return schema.format;
  if (schema.type) return [schema.type].flat().join(" | ");
  const choices = schema.oneOf || schema.anyOf || schema.allOf;
  return choices ? choices.map(typeName).join(schema.allOf ? " + " : " | ") : "object";
}

function limits(schema) {
  if (!schema || schema === true) return "";
  const parts = [];
  for (const [name, text] of Object.entries({
    minimum: "最小", maximum: "最大", minLength: "最短", maxLength: "最长",
    minItems: "最少项", maxItems: "最多项", default: "默认",
  })) {
    if (name in schema) parts.push(text + " " + JSON.stringify(schema[name]));
  }
  return parts.join(" · ");
}

// Only expand a nested schema when the reader asks for it. In particular,
// a paginated response can reference an entire book or account record.
function fields(title, value, refs = new Set()) {
  const part = disclosure(title);
  part.addEventListener("toggle", () => {
    if (!part.open || !part.isConnected || part.childElementCount > 1) return;
    const view = shape(value, refs);
    prepareContent(view);
    part.append(view);
  });
  return part;
}

function variant(schema) {
  const props = resolve(schema).properties ?? {};
  const key = Object.keys(props).find(k => props[k]?.const !== undefined);
  return key ? key + " = " + props[key].const : typeName(schema);
}

function shape(value, seen = new Set()) {
  const schema = resolve(value);
  if (value.$ref && seen.has(value.$ref)) return node("code", "", typeName(value));
  const refs = value.$ref ? new Set([...seen, value.$ref]) : seen;
  const view = node("div", "shape");
  if (schema.description) view.append(node("p", "", schema.description));
  if (schema.properties) {
    const subfields = [];
    const rows = Object.entries(schema.properties).map(([key, prop]) => {
      const required = schema.required?.includes(key);
      const field = node("span", "", node("code", "", key));
      if (required) field.append(node("small", "required", "必填"));
      const detail = resolve(prop);
      const child = detail.type === "array" ? detail.items : prop;
      const nested = resolve(child);
      if (nested && (nested.properties || nested.oneOf || nested.anyOf || nested.allOf)) {
        subfields.push(fields(key + (detail.type === "array" ? "[]" : "") + " · " + typeName(child), child, refs));
      }
      return [field, typeName(prop), [detail.description, limits(detail)].filter(Boolean).join(" · ") || "—"];
    });
    view.append(table(["字段", "类型或可选值", "约束与说明"], rows), ...subfields);
  }
  const branches = schema.oneOf || schema.anyOf || schema.allOf;
  if (branches) {
    const label = schema.oneOf ? "任选其一" : schema.anyOf ? "至少满足其一" : "同时满足";
    view.append(node("small", "", label));
    branches.forEach((branch, i) => view.append(fields(
      (i + 1) + ". " + variant(branch), branch, refs)));
  }
  if (schema.type === "array" && schema.items) {
    view.append(fields("数组元素 · " + typeName(schema.items), schema.items, refs));
  }
  if (!view.childElementCount || schema.if || schema.not) {
    view.append(node("pre", "", JSON.stringify(schema, null, 2)));
  }
  return view;
}

function representations(content) {
  const area = node("div");
  for (const [mime, data] of Object.entries(content || {})) {
    area.append(node("code", "", mime));
    if (data.schema) area.append(fields("查看字段 · " + typeName(data.schema), data.schema));
    if ("example" in data) area.append(disclosure("示例", node("pre", "", JSON.stringify(data.example, null, 2))));
    for (const [key, example] of Object.entries(data.examples || {})) {
      area.append(disclosure("示例 · " + (example.summary || key),
        node("pre", "", JSON.stringify(example.value, null, 2))));
    }
  }
  return area;
}

function explain({ op, url, item, id }) {
  const security = op.security ?? specs[scope].security ?? [];
  const auth = security.map(group =>
    Object.keys(group).map(name => authLabels[name]).join(" + ") || "JSON 刷新令牌"
  ).join(" 或 ");
  const heading = node("div", "meta", node("code", "", op.operationId),
    copyButton("复制路径", url), copyButton("复制链接", location.href.split("#")[0] + "#" + id));
  const info = node("div", "explain", heading, node("p", "auth", "认证　" + (auth || "无需访问凭据")));
  if (op.description) info.append(node("p", "description", op.description));
  const params = [...(item.parameters || []), ...(op.parameters || [])].map(resolve);
  if (params.length) {
    const rows = params.map(p => [node("code", "", p.name), p.in, p.required ? "必填" : "可选",
      [typeName(p.schema), limits(resolve(p.schema)), p.description].filter(Boolean).join(" · ")]);
    info.append(node("h3", "", "请求参数"), table(["参数", "位置", "要求", "类型与说明"], rows));
  }
  const body = resolve(op.requestBody);
  if (body) {
    info.append(node("h3", "", "请求体" + (body.required ? " · 必填" : " · 按需")));
    if (body.description) info.append(node("p", "", body.description));
    info.append(representations(body.content));
  }
  info.append(node("h3", "", "响应状态"));
  for (const [status, value] of Object.entries(op.responses)) {
    const response = resolve(value);
    const content = representations(response.content);
    const headers = Object.entries(response.headers ?? {}).map(([name, h]) => {
      const header = resolve(h);
      return [node("code", "", name), header.description || typeName(header.schema)];
    });
    if (headers.length) content.append(table(["响应头", "说明"], headers));
    info.append(disclosure(node("span", "", node("b", "", status + "　"), response.description), content));
  }
  prepareContent(info);
  return info;
}

function row(entry) {
  const { id, url, method, op } = entry;
  const path = node("code");
  for (const part of url.split("/").slice(1)) path.append(node("wbr"), "/" + part);
  const result = node("details", "operation", node("summary", "",
    node("span", "verb " + method, method), path, node("span", "label", op.summary)));
  result.id = id;
  result.addEventListener("toggle", () => {
    if (result.open && result.isConnected && !result.querySelector(".explain")) result.append(explain(entry));
  });
  return result;
}

function options(select, values) {
  select.length = 1;
  for (const name of new Set(values)) select.add(new Option(name, name));
}

function selectScope(next) {
  scope = next;
  for (const button of document.querySelectorAll("[data-scope]")) {
    button.setAttribute("aria-pressed", String(Number(button.dataset.scope) === scope));
  }
  const url = scope ? "audiobookshelf.openapi.json" : "openapi.json";
  element("json").href = "../../../specs/" + url;
  options(method, operations[scope].map(entry => entry.method));
  options(tag, operations[scope].flatMap(entry => entry.op.tags));
  query.value = "";
}

function show(nextPage) {
  const terms = query.value.trim().toLowerCase().split(/\s+/);
  const matches = operations[scope].filter(entry =>
    (!method.value || method.value === entry.method) &&
    (!tag.value || entry.op.tags.includes(tag.value)) &&
    terms.every(word => entry.search.includes(word)));
  const pages = Math.ceil(matches.length / size);
  page = Math.min(nextPage, Math.max(0, pages - 1));
  list.replaceChildren(...matches.slice(page * size, (page + 1) * size).map(row));
  element("count").textContent = "共 " + matches.length + " 个操作";
  element("clear").disabled = !(method.value || tag.value || query.value);
  element("page").textContent = (page + 1) + " / " + pages;
  element("prev").disabled = page === 0;
  element("next").disabled = page >= pages - 1;
  document.querySelector(".pager").hidden = pages <= 1;
  if (!matches.length) list.append(node("p", "empty", "没有匹配的接口。请试试其他关键词、分类或协议。"));
}

function refresh(next = 0) {
  if (location.hash.startsWith("#op-")) history.replaceState(null, "", location.href.split("#")[0]);
  show(next);
}

function jump() {
  const entry = byID.get(location.hash.slice(1));
  if (!entry) return;
  selectScope(entry.scope);
  show(Math.floor(operations[scope].indexOf(entry) / size));
  const target = element(entry.id);
  target.open = true;
  target.scrollIntoView({block: "start"});
}

for (const button of document.querySelectorAll("[data-scope]")) {
  button.addEventListener("click", () => {
    selectScope(Number(button.dataset.scope));
    refresh();
  });
}
for (const control of [query, method, tag]) control.addEventListener("input", () => refresh());
element("clear").onclick = () => { selectScope(scope); refresh(); query.focus(); };
for (const [id, step] of [["prev", -1], ["next", 1]]) {
  element(id).onclick = () => {
    refresh(page + step);
    element("explorer").scrollIntoView({block: "start"});
  };
}
window.addEventListener("hashchange", jump);
selectScope(0);
show(0);
element("explorer").hidden = false;
jump();
