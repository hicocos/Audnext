import { useEffect, useLayoutEffect, useState } from "react";
import { X } from "lucide-react";
import { GlassButton } from "@/components/glass";
import { formatPlaybackRate, maxRate, minRate, ticksPerRate } from "@/lib/playbackRate";
import { useRuler } from "./useRuler";
import "@/styles/rate.css";

const presets = [1, 1.25, 1.5, 2, 3];
const spacing = 18;
const min = minRate * ticksPerRate;
const max = maxRate * ticksPerRate;
const ticks = Array.from({ length: max - min + 1 }, (_, i) => {
  const tick = min + i;
  const major = tick % 10 === 0;
  return (
    <span key={tick} data-mark={major ? "major" : tick % 5 === 0 ? "half" : undefined}>
      {major && <span>{(tick / ticksPerRate).toFixed(1)}</span>}
    </span>
  );
});

interface RateControlsProps {
  rate: number;
  setRate: (rate: number) => void;
  close: () => void;
}

export function RateControls({ rate, setRate, close }: RateControlsProps) {
  const [dragging, setDragging] = useState<number>();
  const position = dragging ?? Math.round(rate * ticksPerRate);
  const tick = Math.round(position);
  const shown = tick / ticksPerRate;
  const { surface, scale, gestures, onKeyDown } = useRuler({
    min,
    max,
    value: tick,
    spacing,
    pageStep: 5,
    preview: setDragging,
    select: (next) => {
      setDragging(undefined);
      setRate(next / ticksPerRate);
    },
  });

  useLayoutEffect(() => {
    surface.current?.focus({ preventScroll: true });
  }, [surface]);

  // Audition a held tick. Passing ticks should not each restart the audio
  // stretch filter or write an individual listening interval.
  useEffect(() => {
    if (shown === rate) return;
    const timeout = window.setTimeout(() => setRate(shown), 140);
    return () => window.clearTimeout(timeout);
  }, [shown, rate, setRate]);

  return (
    <div className="rate-panel">
      <div className="player-option-title">
        <h2>倍速</h2>
        <GlassButton variant="ghost" size="icon" aria-label="关闭倍速面板" onClick={close}>
          <X size={19} />
        </GlassButton>
      </div>
      <div
        className="rate-slider"
        ref={surface}
        role="slider"
        tabIndex={0}
        aria-label="播放倍速"
        aria-valuemin={minRate}
        aria-valuemax={maxRate}
        aria-valuenow={shown}
        aria-valuetext={shown + " 倍速"}
        aria-description="方向键每次调整 0.05 倍速，翻页键每次调整 0.25 倍速"
        onKeyDown={onKeyDown}
        {...gestures}
      >
        <div className="rate-value" aria-hidden="true">
          {formatPlaybackRate(shown)}
          <span>×</span>
        </div>
        <div className="rate-scale" ref={scale} aria-hidden="true">
          <div
            className="rate-ticks"
            style={{ width: spacing, transform: "translate3d(" + (min - position) * spacing + "px,0,0)" }}
          >
            {ticks}
          </div>
        </div>
      </div>
      <div className="rate-presets">
        {presets.map((choice) => (
          <button
            key={choice}
            type="button"
            aria-pressed={choice === shown}
            onClick={() => {
              setRate(choice);
              close();
            }}
          >
            {formatPlaybackRate(choice)}×
          </button>
        ))}
      </div>
    </div>
  );
}
