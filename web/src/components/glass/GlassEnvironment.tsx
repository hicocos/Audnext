import { useEffect, useLayoutEffect, useState } from "react";
import dock from "@/assets/dock-lens.png";
import control from "@/assets/control-lens.png";
import round from "@/assets/round-lens.png";
import "@/styles/glass.css";

const roundLens = ["round", round, 20] as const;
const publicLenses = [roundLens];
const allLenses = [
  ["dock", dock, 28],
  ["control", control, 16],
  roundLens,
] as const;
const clarity = "(forced-colors: active), (prefers-reduced-transparency: reduce), (prefers-contrast: more)";
const surfaces = [
  ".glass-button:not(.button-ghost, :disabled)",
  ".liquid-dock-shell",
  ".glass-tabs",
  ".desktop-nav",
  ".switch-track",
  ".player-strip",
  ".auth-emblem",
  "[data-glint]",
].join(",");

// Only the lit control gets local coordinates. No React renders while a finger
// moves, no viewport-sized overlay and no animation clock when the UI is at rest.
function lighting() {
  let target: HTMLElement | null = null;
  let frame = 0;
  let x = 0;
  let y = 0;
  const reset = () => {
    cancelAnimationFrame(frame);
    frame = 0;
    target?.removeAttribute("data-lit");
    target = null;
  };
  function draw() {
    frame = 0;
    if (!target?.isConnected) return reset();
    const box = target.getBoundingClientRect();
    target.style.setProperty("--light-x", Math.round(x - box.left) + "px");
    target.style.setProperty("--light-y", Math.round(y - box.top) + "px");
    target.toggleAttribute("data-lit", true);
  }
  function move(e: PointerEvent) {
    if (!e.isPrimary || !(e.target instanceof Element)) return;
    const surface = e.target.closest<HTMLElement>(surfaces);
    if (surface !== target) {
      reset();
      target = surface;
    }
    if (!target) return;
    x = e.clientX;
    y = e.clientY;
    if (!frame) frame = requestAnimationFrame(draw);
  }
  const controller = new AbortController();
  const options = { passive: true, signal: controller.signal, capture: true };
  document.addEventListener("pointermove", move, options);
  document.addEventListener("pointerdown", move, options);
  document.addEventListener(
    "pointerup",
    (e) => {
      if (e.pointerType !== "mouse") reset();
    },
    options,
  );
  document.addEventListener("pointercancel", reset, options);
  document.addEventListener(
    "pointerout",
    (e) => {
      if (!e.relatedTarget) reset();
    },
    options,
  );
  window.addEventListener("blur", reset, options);
  return () => {
    reset();
    controller.abort();
  };
}

export function GlassEnvironment({ signedIn }: { signedIn: boolean }) {
  const lenses = signedIn ? allLenses : publicLenses;
  const [decoded, setDecoded] = useState<typeof lenses>();
  const ready = decoded === lenses;
  useEffect(() => {
    const solid = matchMedia(clarity);
    const reduced = matchMedia("(prefers-reduced-motion: reduce)");
    // WebKit and Gecko currently accept the CSS syntax for a URL backdrop
    // filter but do not composite the displaced image. Keep native frost there.
    const compositor =
      CSS.supports("backdrop-filter", "url(#lens-dock)") && CSS.supports("-webkit-app-region", "drag");
    let active = true;
    let dispose: (() => void) | undefined;
    function apply() {
      dispose?.();
      dispose = undefined;
      if (!solid.matches && !reduced.matches) dispose = lighting();
      if (solid.matches || !compositor) {
        setDecoded(undefined);
        return;
      }
      // Wait until the same-origin maps are ready. An undecoded map would
      // offset the whole surface for one frame.
      void Promise.all(
        lenses.map(([, src]) => {
          const image = new Image();
          image.fetchPriority = "low";
          image.src = src;
          return image.decode();
        }),
      )
        .then(() => {
          if (active && !solid.matches) setDecoded(lenses);
        })
        .catch(() => {
          /* Keep the native backdrop on a missing asset. */
        });
    }
    apply();
    solid.addEventListener("change", apply);
    reduced.addEventListener("change", apply);
    return () => {
      active = false;
      dispose?.();
      solid.removeEventListener("change", apply);
      reduced.removeEventListener("change", apply);
    };
  }, [lenses]);
  useLayoutEffect(() => {
    const root = document.documentElement;
    root.toggleAttribute("data-optics", ready);
    return () => {
      root.removeAttribute("data-optics");
    };
  }, [ready]);
  if (!ready) return null;
  return (
    <svg aria-hidden="true" focusable="false" width={0} height={0} className="optical-maps">
      <defs>
        {lenses.map(([id, src, scale]) => (
          <filter
            key={id}
            id={"lens-" + id}
            x="0%"
            y="0%"
            width="100%"
            height="100%"
            colorInterpolationFilters="sRGB"
          >
            <feImage href={src} width="100%" height="100%" preserveAspectRatio="none" result="normal" />
            <feDisplacementMap
              in="SourceGraphic"
              in2="normal"
              scale={scale}
              xChannelSelector="R"
              yChannelSelector="G"
            />
          </filter>
        ))}
      </defs>
    </svg>
  );
}
