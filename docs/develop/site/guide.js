"use strict";

const nav = document.querySelector("#navigation");
const small = matchMedia("(max-width: 860px)");
const adjustNav = () => { nav.open = !small.matches; };
small.addEventListener("change", adjustNav);
adjustNav();

const theme = document.querySelector("#theme");
const dark = matchMedia("(prefers-color-scheme: dark)");
let mode = dark.matches ? "dark" : "light";
try {
  mode = localStorage.getItem("audnext-guide-theme") || mode;
} catch { /* 本地文件可能无法使用存储。 */ }
document.documentElement.dataset.theme = mode;
theme.hidden = false;
theme.onclick = () => {
  mode = mode === "dark" ? "light" : "dark";
  document.documentElement.dataset.theme = mode;
  try { localStorage.setItem("audnext-guide-theme", mode); } catch { /* 只影响本页。 */ }
};

function copyButton(label, value) {
  const button = document.createElement("button");
  button.type = "button";
  button.textContent = label;
  button.className = "copy";
  button.addEventListener("click", async () => {
    try {
      await navigator.clipboard.writeText(value);
      button.textContent = "已复制";
      setTimeout(() => { button.textContent = label; }, 1600);
    } catch {
      window.prompt("请手动复制", value);
    }
  });
  return button;
}

const scrollRegions = new ResizeObserver(entries => {
  for (const {target} of entries) {
    if (target.scrollWidth > target.clientWidth) target.tabIndex = 0;
    else target.removeAttribute("tabindex");
  }
});

function prepareContent(container) {
  for (const pre of container.querySelectorAll("pre")) {
    const wrapper = document.createElement("div");
    wrapper.className = "snippet";
    pre.replaceWith(wrapper);
    wrapper.append(copyButton("复制", pre.textContent.trimEnd()), pre);
  }
  for (const area of container.querySelectorAll(".table-wrap, pre")) scrollRegions.observe(area);
}
prepareContent(document.querySelector("article"));
