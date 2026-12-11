import { books } from "./catalog.js";

const main = document.querySelector("#main-content");
const announcement = document.querySelector("#announcement");
const storageKey = "audiobook:public-library:v1";
const reduceMotion = matchMedia("(prefers-reduced-motion: reduce)");
const motionEase = "cubic-bezier(.2, .75, .2, 1)";
const collator = new Intl.Collator("zh-CN");
const byId = new Map(books.map(book => [book.id, book]));
const categories = [...new Set(books.map(book => book.category))].sort(collator.compare);
const authors = [...new Set(books.map(book => book.author))].sort(collator.compare);
const sorts = {
  title: ["书名排序", (a, b) => collator.compare(a.title, b.title)],
  author: ["作者排序", (a, b) => collator.compare(a.author, b.author) || collator.compare(a.title, b.title)],
  year: ["年代升序", (a, b) => (a.year ?? Infinity) - (b.year ?? Infinity) || collator.compare(a.title, b.title)],
};
const panels = { favorites: "收藏", lists: "书单", settings: "个人设置" };
const escape = value => String(value ?? "").replace(/[&<>"']/g,
  character => ({ "&": "&amp;", "<": "&lt;", ">": "&gt;", '"': "&quot;", "'": "&#39;" })[character]);

let memoryState;
let noticeFrame;
let renderedLocation;
let renderedOrigin;
let coverTransition;
let coverAnimation;
let returningFrom;

function readState() {
  if (memoryState) return memoryState;
  try {
    const stored = JSON.parse(localStorage.getItem(storageKey));
    if (stored) {
      return {
        favorites: Array.isArray(stored.favorites) ? stored.favorites : [],
        lists: Array.isArray(stored.lists) ? stored.lists.filter(list => typeof list?.id === "string"
          && typeof list.name === "string" && Array.isArray(list.books)) : [],
        largeText: stored.largeText === true,
      };
    }
  } catch {
    // The sample catalog is usable when browser storage is disabled.
  }
  return { favorites: [], lists: [], largeText: false };
}

function saveState(state) {
  try {
    localStorage.setItem(storageKey, JSON.stringify(state));
    memoryState = undefined;
    return true;
  } catch {
    memoryState = state;
    return false;
  }
}

function announce(message) {
  cancelAnimationFrame(noticeFrame);
  announcement.textContent = "";
  noticeFrame = requestAnimationFrame(() => { announcement.textContent = message; });
}

function href(parameters = {}) {
  const query = new URLSearchParams(Object.entries(parameters).filter(([, value]) => value));
  return query.size ? `/?${query}` : "/";
}

function route(url = location.href) {
  const query = new URL(url, location.href).searchParams;
  const view = query.get("view");
  const sort = query.get("sort");
  return {
    view: Object.hasOwn(panels, view) ? view : "",
    list: view === "lists" ? query.get("list") ?? "" : "",
    q: query.get("q")?.trim().slice(0, 100) ?? "",
    category: query.get("category") ?? "",
    author: query.get("author") ?? "",
    sort: Object.hasOwn(sorts, sort) ? sort : "",
    book: query.get("book") ?? "",
  };
}

function link(label, url, { key, kind = "", className = "", current = false } = {}) {
  return `<a href="${escape(url)}" data-route${key ? ` data-focus="${escape(key)}"` : ""}${kind ? ` data-route-kind="${kind}"` : ""}${className ? ` class="${className}"` : ""}${current ? ' aria-current="page"' : ""}>${label}</a>`;
}

function heading(title, content = "", className = "") {
  return `<header class="page-heading ${className}"><div><h1 data-focus="heading" tabindex="-1">${escape(title)}</h1>${content}</div></header>`;
}

function returnLink(label, url) {
  return link(`<span aria-hidden="true">‹</span> ${escape(label)}`, url, { kind: "back", className: "back-link" });
}

function cover(book, eager = false) {
  return `<img class="book-cover" data-cover="${escape(book.id)}" src="${escape(book.cover)}" alt="" width="432" height="600"${eager ? "" : ' loading="lazy"'} decoding="async">`;
}

function openBook(book, location, label, key, className) {
  return link(label, href({ ...location, book: book.id }), { key, kind: "drill", className });
}

function bookGrid(items, location, key, eager = false) {
  return `<ul class="book-grid" aria-label="书目">
    ${items.map(book => `<li>${openBook(book, location,
      `<span class="cover-mat">${cover(book, eager)}</span>
       <span class="grid-title">${escape(book.title)}</span><span class="grid-author">${escape(book.author)}</span>`,
      `${key}-${book.id}`, "grid-book")}</li>`).join("")}
  </ul>`;
}

function searchForm(location) {
  return `<form class="catalog-search" id="catalog-search" role="search" aria-label="检索书目" method="get">
    <label class="visually-hidden" for="query">搜索书名或作者</label>
    <div class="search-field"><span class="search-icon" aria-hidden="true"></span>
      <input id="query" data-focus="search" name="q" type="search" maxlength="100" value="${escape(location.q)}" placeholder="搜索书名或作者">
    </div><button class="button button-primary" type="submit">搜索</button>
  </form>`;
}

function option(value, label, selected) {
  return `<option value="${escape(value)}"${value === selected ? " selected" : ""}>${escape(label)}</option>`;
}

function select(name, label, options, value) {
  return `<div class="filter-field"><label for="filter-${name}">${label}</label>
    <select id="filter-${name}" name="${name}" data-focus="${name}">
    ${options.map(([key, text]) => option(key, text, value)).join("")}</select></div>`;
}

function catalogMatches({ q, category, author, sort }) {
  const terms = q.normalize("NFKC").toLocaleLowerCase("zh-CN").split(/\s+/).filter(Boolean);
  const items = books.filter(book => {
    const searchable = `${book.title} ${book.author}`.normalize("NFKC").toLocaleLowerCase("zh-CN");
    return terms.every(term => searchable.includes(term)) && (!category || book.category === category) && (!author || book.author === author);
  });
  items.sort(sorts[sort || "title"][1]);
  return items;
}

function resultHeading(location, items) {
  const title = location.q ? "搜索结果" : location.category ? escape(location.category) : "全部书目";
  return `<div class="section-heading results-heading"><div class="result-label">
    <h2 id="results-title" data-focus="results" tabindex="-1">${title}</h2><span class="entry-count">${items.length} 种</span></div>
    ${location.q || location.category || location.author || location.sort ? link("清除筛选", href(), { className: "text-link" }) : ""}
  </div>`;
}

function catalogFilters(location) {
  const sortOptions = Object.entries(sorts).map(([name, [label]]) => [name, label]);
  return `<form class="catalog-filters" id="catalog-filters" aria-label="筛选书目" method="get">
    ${select("author", "作者", [["", "全部作者"], ...authors.map(name => [name, name])], location.author)}
    ${select("sort", "排序", sortOptions, location.sort || "title")}
  </form>`;
}

function catalogTable(items, location) {
  return `<table class="catalog-table" aria-labelledby="results-title"><thead><tr>
    <th scope="col">书名</th><th scope="col">作者</th><th scope="col">分类</th><th scope="col" class="year-column">年代</th>
  </tr></thead><tbody>${items.map(book => `<tr><th scope="row">
    ${openBook(book, location, `${cover(book)}<span>${escape(book.title)}<small class="table-meta">${escape(book.author)} · ${escape(book.category)}</small></span>`, `table-${book.id}`, "table-book")}</th>
    <td class="table-author">${escape(book.author)}</td><td class="table-category">${escape(book.category)}</td>
    <td class="year-column"${book.yearNote ? ` title="${escape(book.yearNote)}"` : ""}>${escape(book.year ?? "—")}</td></tr>`).join("")}
  </tbody></table>`;
}

function categoryIndex(location) {
  const links = ["", ...categories].map(category => {
    const count = category ? books.filter(book => book.category === category).length : books.length;
    const current = location.category === category;
    return `<li>${link(`<span>${escape(category || "全部分类")}</span><span class="entry-count">${count} 种</span>
      ${current ? '<span class="facet-marker" aria-hidden="true"></span>' : ""}`,
      href({ ...location, category }), { key: `category-${category}`, kind: "facet", current })}</li>`;
  }).join("");
  return `<nav class="category-facets" aria-labelledby="category-title">
    <h2 id="category-title">分类索引</h2><ul>${links}</ul></nav>`;
}

function renderCatalog(location) {
  const items = catalogMatches(location);
  const introduction = `<header class="catalog-intro"><div>
    <h1 data-focus="heading" tabindex="-1">书目目录</h1>
    </div>${searchForm(location)}</header>`;
  const results = `<section class="catalog-results" aria-labelledby="results-title">
    ${resultHeading(location, items)}${catalogFilters(location)}
    ${items.length ? catalogTable(items, location) : '<p class="empty-state">暂无符合条件的书目。</p>'}
    </section>`;
  return introduction + `<div class="directory-layout">${categoryIndex(location)}${results}</div>`;
}

function detail(location, state) {
  const book = byId.get(location.book);
  const returnTo = href({ ...location, book: "" });
  const backLabel = location.list ? "返回书单" : `返回${panels[location.view] || (location.q ? "搜索结果" : "书库")}`;
  if (!book) return returnLink(backLabel, returnTo) + heading("书目未找到");
  const favorite = state.favorites.includes(book.id);
  const year = book.year ? `<div><dt>年代</dt><dd>${escape(book.year)}${book.yearNote ? `（${escape(book.yearNote)}）` : ""}</dd></div>` : "";
  return returnLink(backLabel, returnTo) + `<article class="book-detail">
    <div class="detail-mat">${cover(book, true)}</div>
    <div class="detail-content">
      <h1 data-focus="heading" tabindex="-1">${escape(book.title)}</h1>
      <dl class="book-record"><div><dt>作者</dt><dd>${escape(book.author)}</dd></div>
        <div><dt>分类</dt><dd>${link(escape(book.category), href({ category: book.category }), { className: "text-link" })}</dd></div>${year}</dl>
      <h2>内容简介</h2><p class="book-description">${escape(book.description)}</p>
      <div class="detail-actions">
        <button type="button" class="button favorite-button" data-action="favorite" data-focus="favorite" aria-pressed="${favorite}">
          <span class="favorite-indicator" aria-hidden="true"><i></i></span>收藏</button>
        ${state.lists.length ? `<form data-form="add-book" class="inline-form">
          <label class="visually-hidden" for="choose-list">选择书单</label>
          <select id="choose-list" data-focus="choose-list" name="list">${state.lists.map(list => option(list.id, list.name, "")).join("")}</select>
          <button type="submit" class="button" data-focus="add-book">加入书单</button></form>`
          : `<details class="create-disclosure"><summary class="button" data-focus="add-book">加入书单</summary>${createListForm("新建并加入")}</details>`}
      </div>
      <p class="action-status" id="detail-status" aria-live="polite"></p>
    </div>
  </article>`;
}

function favorites(location, state) {
  const items = state.favorites.map(id => byId.get(id)).filter(Boolean);
  return heading("收藏") + (items.length ? bookGrid(items, location, "favorite")
    : `<div class="empty-state"><p>暂无收藏。</p>${link("浏览书库", href(), { className: "button" })}</div>`);
}

function createListForm(button) {
  return `<form data-form="create-list" class="inline-form list-form">
    <label for="list-name">书单名称</label><input id="list-name" data-focus="list-name" name="name" maxlength="40" required>
    <button class="button button-primary" type="submit">${button}</button></form>`;
}

function listOverview(location, state) {
  return heading("书单") + createListForm("新建书单") + `
    ${state.lists.length ? `<ul class="list-index">${state.lists.map(list => `<li>
      ${link(`<span>${escape(list.name)}</span><span class="entry-count">${list.books.filter(id => byId.has(id)).length} 种 <span aria-hidden="true">›</span></span>`,
        href({ ...location, list: list.id }), { key: `list-${list.id}`, kind: "drill" })}</li>`).join("")}</ul>`
      : '<p class="empty-state">暂无书单。新建书单后，可从书目详情添加作品。</p>'}`;
}

function bookList(location, state) {
  const list = state.lists.find(list => list.id === location.list);
  const back = returnLink("返回书单", href({ view: "lists" }));
  if (!list) return back + heading("书单未找到");
  const items = list.books.map(id => byId.get(id)).filter(Boolean);
  return back + heading(list.name) + (items.length ? `<ul class="list-books">
    ${items.map(book => `<li>${openBook(book, location, `${cover(book)}<span>${escape(book.title)}<small>${escape(book.author)}</small></span>`, `list-book-${book.id}`, "list-book")}
      <button class="button" type="button" data-action="remove-book" data-book="${escape(book.id)}" aria-label="从书单移除${escape(book.title)}">移除</button></li>`).join("")}</ul>`
    : `<div class="empty-state"><p>书单还没有书目。</p>${link("浏览书库", href(), { className: "button" })}</div>`);
}

function settings(state) {
  return heading("个人设置") + `<div class="settings-panel"><h2>显示</h2>
    <form class="settings-form" aria-label="显示设置"><label for="text-size">文字大小</label>
      <select id="text-size" data-focus="text-size" name="text-size">
        ${option("standard", "标准", state.largeText ? "large" : "standard")}${option("large", "较大", state.largeText ? "large" : "standard")}
      </select></form>
    <h2>正式账号</h2><p>收藏、书单与显示设置保存在当前浏览器。登录后可进入正式书库。</p>
    <a class="button" href="/app/">登录正式书库</a></div>`;
}

function render() {
  const location = route();
  renderedLocation = location;
  renderedOrigin = location.book ? history.state?.coverOrigin : undefined;
  const state = readState();
  document.documentElement.dataset.textSize = state.largeText ? "large" : "standard";
  for (const tab of document.querySelectorAll("[data-nav]")) {
    if (tab.dataset.nav === (location.view || "browse")) tab.setAttribute("aria-current", "page");
    else tab.removeAttribute("aria-current");
  }
  if (location.book) main.innerHTML = detail(location, state);
  else if (location.view === "favorites") main.innerHTML = favorites(location, state);
  else if (location.view === "lists") main.innerHTML = location.list ? bookList(location, state) : listOverview(location, state);
  else if (location.view === "settings") main.innerHTML = settings(state);
  else main.innerHTML = renderCatalog(location);
  document.title = `${main.querySelector("h1").textContent} · Audnext`;
}

function focus(key, fallback = "heading") {
  const target = document.querySelector(`[data-focus="${CSS.escape(key ?? fallback)}"]`)
    ?? document.querySelector(`[data-focus="${fallback}"]`);
  target?.focus({ preventScroll: true });
  return target;
}

function rememberPosition(from = document.activeElement) {
  history.replaceState({ ...history.state, scroll: window.scrollY, focus: from?.dataset.focus }, "");
}

function findCover(book, key) {
  const owner = key ? `[data-focus="${CSS.escape(key)}"]` : ".detail-mat";
  return main.querySelector(`${owner} [data-cover="${CSS.escape(book)}"]`);
}

function stopCoverMotion() {
  if (coverTransition) {
    coverTransition.transition.skipTransition();
    coverTransition.clear();
    coverTransition = undefined;
  }
  coverAnimation?.cancel();
  coverAnimation = undefined;
}

function moveCover(image, from) {
  if (!image?.animate) return;
  image.loading = "eager";
  const to = image.getBoundingClientRect();
  if (!to.width || to.bottom <= 0 || to.top >= innerHeight) return;
  coverAnimation = image.animate([
    {
      transformOrigin: "top left",
      transform: `translate(${from.left - to.left}px, ${from.top - to.top}px) scale(${from.width / to.width}, ${from.height / to.height})`,
    },
    { transformOrigin: "top left", transform: "none" },
  ], { duration: 340, easing: motionEase });
}

function renderNavigation(update, source, destination) {
  stopCoverMotion();
  const from = source?.getBoundingClientRect();
  if (reduceMotion.matches || !source?.naturalWidth || !from.width || from.bottom <= 0 || from.top >= innerHeight) {
    update();
    return;
  }
  if (typeof document.startViewTransition !== "function") {
    update();
    moveCover(destination(), from);
    return;
  }
  document.documentElement.dataset.coverTransition = "";
  source.style.viewTransitionName = "library-cover";
  let target;
  const motion = {
    updated: false,
    clear() {
      delete document.documentElement.dataset.coverTransition;
      source.style.removeProperty("view-transition-name");
      target?.style.removeProperty("view-transition-name");
    },
  };
  coverTransition = motion;
  motion.transition = document.startViewTransition(() => {
    if (coverTransition !== motion) return;
    update();
    motion.updated = true;
    target = destination();
    if (!target) {
      motion.transition.skipTransition();
      return;
    }
    target.loading = "eager";
    target.style.viewTransitionName = "library-cover";
  });
  motion.transition.ready.catch(() => {
    if (coverTransition === motion && !reduceMotion.matches) moveCover(target, from);
  });
  const finish = () => {
    if (coverTransition !== motion) return;
    motion.clear();
    coverTransition = undefined;
  };
  motion.transition.finished.then(finish, finish);
}

function renderCategoryChange(previous, next, update) {
  if (previous.book || previous.view || next.book || next.view || previous.category === next.category) {
    update();
    return;
  }
  const from = main.querySelector(".facet-marker")?.getBoundingClientRect();
  update();
  const results = main.querySelector(".results-heading .entry-count");
  if (results) announce(`${results.textContent}书目`);
  if (reduceMotion.matches) return;
  const marker = main.querySelector(".facet-marker");
  if (from && marker?.animate) {
    const to = marker.getBoundingClientRect();
    marker.animate([
      { transform: `translate(${from.left - to.left}px, ${from.top - to.top}px)` },
      { transform: "none" },
    ], { duration: 210, easing: motionEase });
  }
  const direction = categories.indexOf(next.category) > categories.indexOf(previous.category) ? 1 : -1;
  const label = main.querySelector(".result-label");
  label?.animate?.([{ opacity: .5, transform: `translateX(${direction * 11}px)` }, { opacity: 1, transform: "none" }],
    { duration: 180, easing: motionEase });
}

function go(url, { target = "heading", from, kind } = {}) {
  const current = location.pathname + location.search;
  if (kind === "back" && history.state?.back === url) {
    if (returningFrom !== current) {
      returningFrom = current;
      history.back();
    }
    return;
  }
  const position = () => {
    window.scrollTo(0, 0);
    const focused = focus(target);
    if (target !== "heading") focused?.scrollIntoView({ block: "nearest" });
  };
  if (url === current) {
    if (!coverTransition || coverTransition.updated) position();
    return;
  }
  const previous = renderedLocation;
  const next = route(url);
  const source = next.book ? from?.querySelector("[data-cover]") : undefined;
  const back = kind === "drill" ? href(previous) : null;
  const coverOrigin = source ? { url: back, focus: from.dataset.focus, scroll: window.scrollY } : undefined;
  const entry = { back, scroll: 0, focus: target, coverOrigin };
  if (coverTransition && !coverTransition.updated && route().book) {
    // Replace a book entry superseded before its detail was drawn.
    history.replaceState(entry, "", url);
  } else {
    rememberPosition(from);
    history.pushState(entry, "", url);
  }
  renderNavigation(() => renderCategoryChange(previous, next, () => {
    render();
    position();
  }), source, () => findCover(next.book));
}

function restorePosition(position = history.state) {
  window.scrollTo(0, position?.scroll ?? 0);
  focus(position?.focus);
}

history.scrollRestoration = "manual";
window.addEventListener("popstate", () => {
  returningFrom = undefined;
  const previous = renderedLocation;
  const next = route();
  const book = previous.book || next.book;
  const position = renderedOrigin?.url === href(next) ? renderedOrigin : history.state;
  const key = next.book ? history.state?.coverOrigin?.focus : position?.focus;
  const source = key && Boolean(previous.book) !== Boolean(next.book)
    ? findCover(book, next.book ? key : undefined) : undefined;
  renderNavigation(() => renderCategoryChange(previous, next, () => {
    render();
    restorePosition(position);
  }), source, () => findCover(book, next.book ? undefined : key));
});
window.addEventListener("pagehide", () => rememberPosition());

function detailStatus(message, persistent) {
  document.querySelector("#detail-status").textContent = persistent ? message : `${message}。此浏览器当前无法保存更改。`;
}

document.addEventListener("click", event => {
  if (event.defaultPrevented || event.button !== 0 || event.metaKey || event.ctrlKey || event.shiftKey || event.altKey) return;
  const anchor = event.target.closest("a[data-route]");
  if (anchor) {
    event.preventDefault();
    const kind = anchor.dataset.routeKind;
    go(anchor.getAttribute("href"), { from: anchor, kind, target: kind === "facet" ? anchor.dataset.focus : "heading" });
    return;
  }
  const action = event.target.closest("button[data-action]");
  if (!action) return;
  const state = readState();
  const location = route();
  if (action.dataset.action === "favorite") {
    const selected = !state.favorites.includes(location.book);
    state.favorites = selected ? [...state.favorites, location.book] : state.favorites.filter(id => id !== location.book);
    const persistent = saveState(state);
    action.setAttribute("aria-pressed", String(selected));
    detailStatus(selected ? "已收藏" : "已取消收藏", persistent);
  } else if (action.dataset.action === "remove-book") {
    const list = state.lists.find(list => list.id === location.list);
    if (!list) return;
    list.books = list.books.filter(id => id !== action.dataset.book);
    const persistent = saveState(state);
    render();
    focus("heading");
    announce(persistent ? "已从书单移除" : "已从书单移除。此浏览器当前无法保存更改。");
  }
});

main.addEventListener("submit", event => {
  event.preventDefault();
  const form = event.target;
  const fields = new FormData(form);
  const location = route();
  if (form.id === "catalog-search") {
    const q = fields.get("q").trim();
    go(href({ ...location, q }), { target: "results", from: form.elements.q });
    return;
  }
  const state = readState();
  if (form.dataset.form === "create-list") {
    const name = fields.get("name").trim();
    if (!name) {
      form.elements.name.setCustomValidity("请输入书单名称。");
      form.elements.name.reportValidity();
      return;
    }
    const list = { id: crypto.randomUUID(), name, books: location.book ? [location.book] : [] };
    state.lists.push(list);
    const persistent = saveState(state);
    if (location.book) {
      render();
      focus("add-book");
      detailStatus(`已加入书单「${name}」`, persistent);
    } else {
      go(href({ view: "lists", list: list.id }), { kind: "drill", from: form.elements.name });
      announce(persistent ? "书单已创建" : "书单已创建。此浏览器当前无法保存更改。");
    }
  } else if (form.dataset.form === "add-book") {
    const list = state.lists.find(list => list.id === fields.get("list"));
    if (!list) return;
    if (list.books.includes(location.book)) {
      detailStatus(`已在书单「${list.name}」中`, true);
      return;
    }
    list.books.push(location.book);
    detailStatus(`已加入书单「${list.name}」`, saveState(state));
  }
});

main.addEventListener("input", event => {
  if (event.target.id === "list-name") event.target.setCustomValidity("");
});

main.addEventListener("change", event => {
  const field = event.target;
  if (field.form?.id === "catalog-filters") {
    go(href({ ...route(), [field.name]: field.value }), { target: field.name, from: field });
    if (field.name !== "category") announce(`${catalogMatches(route()).length} 种书目`);
  } else if (field.id === "text-size") {
    const state = readState();
    state.largeText = field.value === "large";
    document.documentElement.dataset.textSize = field.value;
    announce(saveState(state) ? "显示设置已保存" : "此浏览器当前无法保存更改。");
  }
});

render();
if (history.state?.focus) restorePosition();
