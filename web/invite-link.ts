// This same-origin script runs before the app and styles load.
const inviteCodeFormat = /^[A-Za-z0-9_-]{43}$/;
const takeInviteLink = (() => {
  let pending: string | undefined;

  function capture(): void {
    const hash = location.hash;
    if (!/^#invite(?:[=&?]|$)/i.test(hash)) return;
    const url = new URL(location.href);
    url.hash = "";
    history.replaceState(history.state, "", url);
    const code = hash.startsWith("#invite=") ? hash.slice("#invite=".length) : "";
    pending = inviteCodeFormat.test(code) ? code : "";
    window.dispatchEvent(new Event("audiobook-invite-link"));
  }

  capture();
  window.addEventListener("popstate", capture);
  window.addEventListener("hashchange", capture);
  window.addEventListener("pageshow", capture);
  window.addEventListener("pagehide", () => { pending = undefined; });
  return () => {
    const code = pending;
    pending = undefined;
    return code;
  };
})();
