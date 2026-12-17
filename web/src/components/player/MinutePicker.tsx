import { useLayoutEffect, useRef, useState } from "react";
import { Minus, MoveHorizontal, Plus } from "lucide-react";
import { GlassButton } from "@/components/glass";
import { formatClock } from "@/lib/format";
import { useRuler } from "./useRuler";
import { maxSleepMinutes, validMinutes } from "@/lib/sleep";

const tickWidth = 16;
const ticks = Array.from({ length: maxSleepMinutes }, (_, i) => {
  const value = i + 1;
  const major = value % 10 === 0 || value === 1;
  return (
    <span key={value} data-mark={major ? "major" : value % 5 === 0 ? "half" : undefined}>
      {major && <span>{value}</span>}
    </span>
  );
});

interface MinutePickerProps {
  initial: number;
  finishEpisode: boolean;
  onConfirm: (minutes: number) => void;
}

function clamp(value: number) {
  return Math.max(1, Math.min(maxSleepMinutes, value));
}

function validInput(value: string) {
  return /^\d{1,3}$/.test(value) && validMinutes(Number(value));
}

export function MinutePicker({ initial, finishEpisode, onConfirm }: MinutePickerProps) {
  const field = useRef<HTMLInputElement>(null);
  const [position, setPosition] = useState(initial);
  const [draft, setDraft] = useState<string>();
  const minute = Math.round(position);
  const value = draft ?? String(minute);
  const valid = validInput(value);
  const first = Math.max(1, minute - 32);

  const choose = (next: number) => {
    setDraft(undefined);
    setPosition(clamp(next));
  };

  const { surface, scale, gestures, onKeyDown } = useRuler<HTMLFormElement>({
    min: 1,
    max: maxSleepMinutes,
    value: minute,
    spacing: tickWidth,
    pageStep: 10,
    preview: choose,
    select: choose,
    tapOutsideScale: (target) => {
      if (target.closest("label")) {
        field.current?.focus();
        field.current?.select();
      }
    },
  });
  useLayoutEffect(() => {
    scale.current?.focus({ preventScroll: true });
  }, [scale]);

  return (
    <form
      ref={surface}
      className="minute-picker"
      onSubmit={(event) => {
        event.preventDefault();
        if (valid) onConfirm(Number(value));
      }}
      {...gestures}
      onPointerDown={(event) => {
        const target = event.target as Element;
        if (!event.isPrimary || event.button !== 0 || target.closest("button")) return;
        if (target === field.current && target === document.activeElement) return;
        // A tap edits the number. A swipe starting on it must not open the keyboard.
        if (target.closest("label")) event.preventDefault();
        gestures.onPointerDown(event);
      }}
    >
      <div className="minute-value">
        <button
          type="button"
          aria-label="减少 1 分钟"
          disabled={minute <= 1}
          onClick={() => choose(minute - 1)}
        >
          <Minus size={19} />
        </button>
        <label>
          <input
            ref={field}
            type="text"
            inputMode="numeric"
            enterKeyHint="done"
            aria-label="自定义分钟数"
            aria-invalid={!valid}
            maxLength={4}
            value={value}
            placeholder="0"
            size={1}
            style={{ width: Math.max(1, Math.min(3, value.length)) + "ch" }}
            onFocus={(event) => event.target.select()}
            onChange={(event) => {
              const next = event.target.value;
              setDraft(next);
              if (validInput(next)) setPosition(Number(next));
            }}
          />
          分钟
        </label>
        <button
          type="button"
          aria-label="增加 1 分钟"
          disabled={minute >= maxSleepMinutes}
          onClick={() => choose(minute + 1)}
        >
          <Plus size={19} />
        </button>
      </div>
      <div className="minute-scale">
        <div
          ref={scale}
          className="minute-ruler"
          tabIndex={0}
          role="slider"
          aria-label="分钟刻度"
          aria-valuemin={1}
          aria-valuemax={maxSleepMinutes}
          aria-valuenow={minute}
          aria-valuetext={minute + " 分钟"}
          onKeyDown={onKeyDown}
        >
          <div
            aria-hidden="true"
            className="minute-ticks"
            style={{
              width: tickWidth,
              transform: "translate3d(" + (first - position) * tickWidth + "px,0,0)",
            }}
          >
            {ticks.slice(first - 1, minute + 32)}
          </div>
        </div>
        <p className="minute-hint">
          <MoveHorizontal size={15} />
          左右滑动调节，点数字输入
        </p>
      </div>
      <GlassButton type="submit" variant="tinted" disabled={!valid}>
        {valid
          ? "播放 " + formatClock(Number(value) * 60000) + (finishEpisode ? " 后播完本集再停" : " 后暂停")
          : "请输入 1–" + maxSleepMinutes + " 分钟"}
      </GlassButton>
    </form>
  );
}
