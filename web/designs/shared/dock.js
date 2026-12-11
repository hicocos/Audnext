const icons = {
  home: ["M3.5 10 12 3.5l8.5 6.5v9a1.5 1.5 0 0 1-1.5 1.5H5A1.5 1.5 0 0 1 3.5 19z", "M9.5 20.5v-6h5v6"],
  books: ["M12 6.5C9.6 4.7 6.6 4.2 3.5 5v13c3.1-.8 6.1-.3 8.5 1.5 2.4-1.8 5.4-2.3 8.5-1.5V5c-3.1-.8-6.1-.3-8.5 1.5Z", "M12 6.5v13M6 9h2.5M15.5 9H18"],
  bookmark: ["M7 3.5h10A1.5 1.5 0 0 1 18.5 5v15l-6.5-4-6.5 4V5A1.5 1.5 0 0 1 7 3.5Z"],
  list: ["M8.5 5h10A1.5 1.5 0 0 1 20 6.5v12a1.5 1.5 0 0 1-1.5 1.5h-10A1.5 1.5 0 0 1 7 18.5v-12A1.5 1.5 0 0 1 8.5 5Z", "M4 17V5a3 3 0 0 1 3-3h10M10.5 10h6M10.5 14.5h6"],
  settings: ["M9.6 4.5a2.4 2.4 0 0 1 4.8 0l.1.8 1.3.8.8-.3a2.4 2.4 0 0 1 2.4 4.2l-.7.5v1.5l.7.5a2.4 2.4 0 0 1-2.4 4.2l-.8-.3-1.3.8-.1.8a2.4 2.4 0 0 1-4.8 0l-.1-.8-1.3-.8-.8.3A2.4 2.4 0 0 1 5 12.5l.7-.5v-1.5L5 10a2.4 2.4 0 0 1 2.4-4.2l.8.3 1.3-.8zM14.75 11.25a2.75 2.75 0 1 0-5.5 0 2.75 2.75 0 0 0 5.5 0Z"],
  download: ["M4 14.5h4l1.5 2h5l1.5-2h4v4a1.5 1.5 0 0 1-1.5 1.5h-13A1.5 1.5 0 0 1 4 18.5z", "M12 3.5v9m-3.3-3.3 3.3 3.3 3.3-3.3"],
  operations: ["M5.5 5h13A1.5 1.5 0 0 1 20 6.5v11a1.5 1.5 0 0 1-1.5 1.5h-13A1.5 1.5 0 0 1 4 17.5v-11A1.5 1.5 0 0 1 5.5 5Z", "M8 15v-3m4 3V9m4 6v-5"],
  login: ["M12 4h6a1.5 1.5 0 0 1 1.5 1.5v13A1.5 1.5 0 0 1 18 20h-6", "M4 12h10m-3.5-3.5L14 12l-3.5 3.5"],
  help: ["M20.5 12a8.5 8.5 0 1 1-17 0 8.5 8.5 0 0 1 17 0Z", "M9.5 9a2.5 2.5 0 1 1 3.85 2.1c-.85.54-1.35 1.05-1.35 1.9m0 2.5h.01"],
  search: ["M16.5 10a6.5 6.5 0 1 1-13 0 6.5 6.5 0 0 1 13 0Zm-1.9 4.6L20 20"],
};

function makeIcon(name) {
  const namespace = "http://www.w3.org/2000/svg";
  const icon = document.createElementNS(namespace, "svg");
  icon.classList.add("dock-icon");
  icon.setAttribute("viewBox", "0 0 24 24");
  icon.setAttribute("aria-hidden", "true");
  icon.setAttribute("focusable", "false");
  for (const [index, outline] of icons[name].entries()) {
    const path = document.createElementNS(namespace, "path");
    path.setAttribute("d", outline);
    if (index === 0 && name !== "search" && name !== "login") {
      path.classList.add("dock-icon-fill");
      path.setAttribute("fill-rule", "evenodd");
    }
    icon.append(path);
  }
  return icon;
}

function setupDock(dock) {
  const items = [...dock.querySelectorAll(":scope > [data-icon]")];
  for (const item of items) {
    const content = document.createElement("span");
    content.className = "dock-item-content";
    content.append(makeIcon(item.dataset.icon), item.textContent.trim());
    item.replaceChildren(content);
  }

  const lens = document.createElement("span");
  lens.className = "dock-lens";
  lens.setAttribute("aria-hidden", "true");
  dock.prepend(lens);

  const reduce = matchMedia("(prefers-reduced-motion: reduce)");
  let x = 0;
  let velocity = 0;
  let target = 0;
  let frame = 0;
  let lastTime = 0;
  let pointerItem;

  function paint() {
    const stretch = Math.min(Math.abs(velocity) / 12500, .13);
    lens.style.setProperty("--lens-x", `${x}px`);
    lens.style.setProperty("--lens-stretch", 1 + stretch);
    lens.style.setProperty("--lens-height", 1 - stretch * .42);
  }

  function settle() {
    cancelAnimationFrame(frame);
    frame = 0;
    x = target;
    velocity = 0;
    paint();
  }

  function move(time) {
    // Keep the current position and velocity when another tab becomes active mid-flight.
    const step = Math.max(0, Math.min((time - lastTime) / 1000, .024));
    lastTime = time;
    velocity += (520 * (target - x) - 36 * velocity) * step;
    x += velocity * step;
    if (Math.abs(target - x) < .24 && Math.abs(velocity) < 6) {
      settle();
      return;
    }
    paint();
    frame = requestAnimationFrame(move);
  }

  function update(allowMotion = false) {
    const active = items.find(item => !item.hidden && item.hasAttribute("aria-current"));
    const animate = allowMotion && active === pointerItem && !reduce.matches;
    pointerItem = undefined;
    if (dock.hidden || !active) {
      dock.removeAttribute("data-lens-ready");
      settle();
      return;
    }
    const bounds = active.getBoundingClientRect();
    const first = !dock.hasAttribute("data-lens-ready");
    target = bounds.left - dock.getBoundingClientRect().left;
    lens.style.setProperty("--lens-width", `${bounds.width}px`);
    if (first || !animate) {
      settle();
      if (first) dock.setAttribute("data-lens-ready", "");
    } else if (!frame && target !== x) {
      lastTime = performance.now();
      frame = requestAnimationFrame(move);
    }
  }

  new MutationObserver(records => update(records.every(record => record.attributeName === "aria-current")))
    .observe(dock, { subtree: true, attributes: true, attributeFilter: ["aria-current", "hidden"] });
  new ResizeObserver(() => update()).observe(dock);
  reduce.addEventListener("change", () => update());
  update();

  // Capture before the router changes aria-current. A keyboard click has detail 0.
  dock.addEventListener("click", event => {
    pointerItem = undefined;
    if (!event.isTrusted || !event.detail || event.button !== 0 ||
      event.altKey || event.ctrlKey || event.metaKey || event.shiftKey) return;
    const item = event.target.closest("[data-icon]");
    if (item?.parentElement === dock && !item.hasAttribute("aria-current")) pointerItem = item;
  }, true);

  dock.addEventListener("pointerdown", event => {
    const content = event.target.closest("[data-icon]")?.firstElementChild;
    if (!content) return;
    const bounds = content.getBoundingClientRect();
    content.style.setProperty("--dock-press-x", `${event.clientX - bounds.left}px`);
    content.style.setProperty("--dock-press-y", `${event.clientY - bounds.top}px`);
  });

  dock.addEventListener("keydown", event => {
    if (event.altKey || event.ctrlKey || event.metaKey || event.shiftKey) return;
    const visible = items.filter(item => !item.hidden && !item.disabled);
    const index = visible.indexOf(event.target);
    if (index < 0) return;
    const end = visible.length - 1;
    const next = {
      ArrowLeft: index === 0 ? end : index - 1,
      ArrowRight: index === end ? 0 : index + 1,
      Home: 0,
      End: end,
    }[event.key];
    if (next === undefined) return;
    event.preventDefault();
    visible[next].focus({ preventScroll: true });
  });
}

for (const dock of document.querySelectorAll(".library-dock")) setupDock(dock);
for (const search of document.querySelectorAll(".dock-search")) search.prepend(makeIcon("search"));

const guest = document.querySelector("#guest-dock");
if (guest) {
  const syncGuest = () => {
    const section = location.hash === "#sign-in-help" ? location.hash : "#login-heading";
    for (const link of guest.querySelectorAll('a[href^="#"]')) {
      const current = link.hash === section;
      if (current === link.hasAttribute("aria-current")) continue;
      if (current) link.setAttribute("aria-current", "location");
      else link.removeAttribute("aria-current");
    }
  };
  window.addEventListener("popstate", syncGuest);
  window.addEventListener("hashchange", syncGuest);
  syncGuest();
}

const publicSearch = document.querySelector("[data-public-search]");
if (publicSearch) {
  const focusSearch = () => {
    const input = document.querySelector('#catalog-search [name="q"]');
    if (!input) return false;
    if (document.activeElement !== input) {
      input.focus({ preventScroll: true });
      input.scrollIntoView({ block: "center" });
    }
    return true;
  };
  publicSearch.addEventListener("click", event => {
    if (event.button !== 0 || event.altKey || event.ctrlKey || event.metaKey || event.shiftKey) return;
    if (focusSearch()) event.preventDefault();
  });
  document.addEventListener("click", event => {
    // The public router has installed the browse view by this point in the click.
    if (event.defaultPrevented && publicSearch.contains(event.target) && !focusSearch()) {
      requestAnimationFrame(focusSearch);
    }
  });
  if (location.hash === "#catalog-search") focusSearch();
}

const viewport = window.visualViewport;
if (viewport) {
  const updateKeyboard = () => {
    const editing = document.activeElement?.matches(
      'textarea, [contenteditable="true"], input:not([readonly], [type="button"], [type="checkbox"], [type="radio"], [type="range"], [type="submit"])',
    );
    const keyboard = editing && innerHeight - viewport.height * viewport.scale > 120;
    document.documentElement.toggleAttribute("data-dock-keyboard", Boolean(keyboard));
  };
  viewport.addEventListener("resize", updateKeyboard);
  document.addEventListener("focusin", updateKeyboard);
  document.addEventListener("focusout", () => requestAnimationFrame(updateKeyboard));
}
