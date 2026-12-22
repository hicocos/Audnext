// Same-origin script loaded before the React app boots to capture & scrub one-use links.
const takeInviteLink = (() => {
  let pending, telegram;
  window.__audnextTakeTelegram = () => {
    const value = telegram;
    telegram = undefined;
    return value;
  };

  function capture() {
    const hash = location.hash;
    const bot = /^#tg-(?:bind|register|reset)(?:[=&?]|$)/i.test(hash);
    if (!bot && !/^#invite(?:[=&?]|$)/i.test(hash)) return;
    const url = new URL(location.href);
    url.hash = "";
    history.replaceState(history.state, "", url);
    telegram = pending = undefined;
    if (bot) {
      // Telegram attaches its signed Mini App launch data to the fragment.
      // Keep both secrets in memory only until the auth form takes them.
      if (/^#tg-reset(?:[=&?]|$)/i.test(hash)) {
        const match = /^#tg-reset=([A-Za-z0-9_-]{43})$/.exec(hash);
        telegram = { kind: "reset", code: match?.[1] };
      } else if (hash === "#tg-bind") {
        telegram = { kind: "bind" };
      } else {
        telegram = { kind: "register" };
        const args = new URLSearchParams(hash.slice(1));
        const ticket = args.get("tg-register");
        const init = args.get("tgWebAppData");
        if (ticket && /^[a-zA-Z0-9_-]{43}$/.test(ticket) &&
            args.getAll("tg-register").length === 1 && args.getAll("tgWebAppData").length <= 1 &&
            (init === null || (init.length > 0 && init.length <= 8192))) {
          telegram.proof = init === null ? { ticket } : { ticket, init_data: init };
        }
      }
      window.dispatchEvent(new Event("audiobook-invite-link"));
      return;
    }
    let code = "";
    try {
      code = hash.startsWith("#invite=") ? decodeURIComponent(hash.slice(8)).trim() : "";
    } catch {
      code = "";
    }
    pending = code.length <= 128 ? code : "";
    window.dispatchEvent(new Event("audiobook-invite-link"));
  }

  capture();
  window.addEventListener("popstate", capture);
  window.addEventListener("hashchange", capture);
  window.addEventListener("pageshow", capture);
  window.addEventListener("pagehide", () => {
    telegram = pending = undefined;
  });

  return () => {
    const code = pending;
    pending = undefined;
    return code;
  };
})();

window.__audnextTakeInviteLink = takeInviteLink;

if ("virtualKeyboard" in navigator) {
  const viewport = document.querySelector('meta[name="viewport"]');
  if (viewport) viewport.content += ", interactive-widget=resizes-content";
}

// Use the last theme on first paint, even if the session check is slow.
try {
  const saved = localStorage.getItem("audnext:theme");
  const dark = saved === "dark" || (saved !== "light" && matchMedia("(prefers-color-scheme: dark)").matches);
  document.documentElement.dataset.theme = dark ? "dark" : "light";
} catch {
  // The main application handles browsers with unavailable local storage.
}

// Keep a way out if the entry module is missing or stalls. React replaces
// this element on its first commit, even while the session is being checked.
function offerReload() {
  const boot = document.getElementById("app-boot");
  if (!boot) return;
  const retry = boot.querySelector("button");
  boot.querySelector("span").textContent = "书库加载较慢，请检查网络连接。";
  retry.hidden = false;
  retry.onclick = () => window.location.reload();
}

const startupTimer = setTimeout(offerReload, 10000);
window.addEventListener("load", () => {
  clearTimeout(startupTimer);
  if (document.getElementById("app-boot")) setTimeout(offerReload, 800);
}, { once: true });
