import { useLayoutEffect, useRef } from "react";

// Read the rendered controls while a message is visible. Navigation and the
// mini player can be stacked, side by side, hidden by the keyboard or absent.
export function useToastPlacement(host: Element, visible: boolean) {
  const ref = useRef<HTMLDivElement>(null);

  useLayoutEffect(() => {
    const stack = ref.current;
    if (!stack || !visible) return;
    const dialog = host.closest("dialog");
    const root = dialog ?? document.getElementById("root");
    if (!root) return;
    const player = dialog?.querySelector(".player-scroll");
    const viewport = window.visualViewport;
    const selector = dialog
      ? ".dialog-panel > footer, .player-tools, .playing-info, .player-sheet"
      : ".liquid-dock-fixed, .player-dock, .rule-submit";
    let controls: Element[] = [];

    const place = () => {
      // The keyboard can pan and shrink the visual viewport without resizing
      // the layout viewport used by position:fixed (especially on iOS).
      const screen = viewport?.scale === 1 ? viewport : null;
      const top = screen?.offsetTop ?? 0;
      let bottom = Math.min(window.innerHeight, top + (screen?.height ?? window.innerHeight));
      const height = stack.scrollHeight;
      let right = 0;
      // The sheet covers the transport. Use its final height even while it
      // slides in, and keep actions accessible on short landscape screens.
      const sheet = dialog?.querySelector<HTMLElement>(".player-sheet:not([inert])");
      if (sheet) bottom = Math.min(bottom, Math.max(top + height, bottom - sheet.offsetHeight));
      const edges = (sheet ? [] : controls)
        .filter((node) => !node.matches(".player-sheet"))
        .filter((node) => getComputedStyle(node).visibility !== "hidden")
        .map((node) => ({ node, rect: node.getBoundingClientRect() }))
        .sort((a, b) => b.rect.bottom - a.rect.bottom);
      for (const { node, rect } of edges) {
        // Use the space below centered dialogs when the entire message fits.
        if (!rect.height || rect.top >= bottom || rect.bottom <= bottom - height || rect.top <= top) continue;
        if (player && node.matches(".playing-info")) {
          // In a two-column player, use the cover side rather than hiding
          // transport controls or pushing the message into the header.
          const art = player.querySelector(".player-art")?.getBoundingClientRect();
          if (getComputedStyle(player).display === "grid" || (art?.width && art.right <= rect.left)) {
            right = window.innerWidth - rect.left;
            continue;
          }
        }
        bottom = rect.top;
      }
      // Validation moves focus to the invalid field. Leave it (and both
      // adjacent login fields) usable above an on-screen keyboard.
      const field = document.activeElement;
      if (field?.matches("textarea, input:not([type=range]), [contenteditable=true]")) {
        const form = field.closest(".auth-form");
        const region = form && form.getBoundingClientRect().top >= top + height ? form : field;
        const rect = region.getBoundingClientRect();
        if (rect.bottom > bottom - height && rect.top < bottom && rect.top >= top + height) bottom = rect.top;
      }
      stack.style.setProperty("--toast-right", right + "px");
      stack.style.setProperty("--toast-clearance", window.innerHeight - bottom + "px");
      stack.style.setProperty("--toast-top", top + "px");
    };

    let frame = 0;
    const sizes = new ResizeObserver(() => {
      cancelAnimationFrame(frame);
      frame = requestAnimationFrame(place);
    });
    const sync = () => {
      sizes.disconnect();
      sizes.observe(stack);
      controls = Array.from(root.querySelectorAll(selector));
      for (const node of controls) sizes.observe(node);
      place();
    };
    sync();
    const touchesControl = (node: Node) =>
      node instanceof Element && (node.matches(selector) || node.querySelector(selector));
    const changes = new MutationObserver((records) => {
      // A player can mount or close while the confirmation is still visible.
      if (records.some((record) => [...record.addedNodes, ...record.removedNodes].some(touchesControl)))
        sync();
    });
    changes.observe(root, { childList: true, subtree: true });
    document.addEventListener("focusin", place);
    document.addEventListener("scroll", place, true);
    window.addEventListener("resize", place);
    viewport?.addEventListener("resize", place);
    viewport?.addEventListener("scroll", place);
    return () => {
      cancelAnimationFrame(frame);
      changes.disconnect();
      sizes.disconnect();
      document.removeEventListener("focusin", place);
      document.removeEventListener("scroll", place, true);
      window.removeEventListener("resize", place);
      viewport?.removeEventListener("resize", place);
      viewport?.removeEventListener("scroll", place);
    };
  }, [host, visible]);

  return ref;
}
