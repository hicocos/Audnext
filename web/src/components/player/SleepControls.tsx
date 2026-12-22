import { useEffect, useLayoutEffect, useRef, useState } from "react";
import { Check, ChevronLeft, X } from "lucide-react";
import { GlassButton, GlassSwitch } from "@/components/glass";
import { formatClock } from "@/lib/format";
import { episodeCounts, sleepLabel, type SleepPlan, type SleepTimer } from "@/lib/sleep";
import { MinutePicker } from "./MinutePicker";
import type { Player } from "./PlaybackControls";
import "@/styles/sleep.css";

const presets = [15, 30, 60, 90];

export function SleepStatus({ timer }: { timer: SleepTimer }) {
  const [now, setNow] = useState(Date.now);
  useEffect(() => {
    if (timer.phase !== "countdown") return;
    const refresh = () => setNow(Date.now());
    refresh();
    const interval = window.setInterval(refresh, 1000);
    document.addEventListener("visibilitychange", refresh);
    return () => {
      window.clearInterval(interval);
      document.removeEventListener("visibilitychange", refresh);
    };
  }, [timer]);
  if (timer.phase !== "countdown") return sleepLabel(timer);
  const clock = formatClock(timer.deadline - now + 999);
  return clock + (timer.plan.finishEpisode ? " 后听完再停" : " 后暂停");
}

function episodeLabel(count: number) {
  return count === 1 ? "播完本集" : "播完" + count + "集";
}

interface SleepControlsProps {
  player: Player;
  start: (plan: SleepPlan) => void;
  close: () => void;
}

export function SleepControls({ player, start, close }: SleepControlsProps) {
  const { sleep, lastSleep } = player;
  const [custom, setCustom] = useState(false);
  const [finish, setFinish] = useState(lastSleep?.mode === "time" && lastSleep.finishEpisode);
  const panel = useRef<HTMLDivElement>(null);
  const customButton = useRef<HTMLButtonElement>(null);
  const ended = player.state === "ended";
  const minutes = lastSleep?.mode === "time" ? lastSleep.minutes : 30;
  const active = sleep?.phase === "countdown" ? sleep.plan.minutes : undefined;
  const last = lastSleep?.mode === "episodes" ? episodeLabel(lastSleep.count) : minutes + " 分钟";
  const summary = sleep
    ? active
      ? "已定时 " + last
      : sleepLabel(sleep)
    : (lastSleep ? "上次定时 " : "快捷定时 ") + last;
  const startTime = (value: number) => start({ mode: "time", minutes: value, finishEpisode: finish });
  const back = () => {
    setCustom(false);
    requestAnimationFrame(() => customButton.current?.focus({ preventScroll: true }));
  };

  useLayoutEffect(() => {
    const parent = panel.current?.parentElement;
    if (parent) parent.scrollTop = 0;
    if (!custom) panel.current?.focus({ preventScroll: true });
  }, [custom]);

  return (
    <div
      ref={panel}
      className="sleep-panel"
      tabIndex={-1}
      onKeyDown={(event) => {
        if (event.key !== "Escape" || !custom || event.nativeEvent.isComposing) return;
        event.preventDefault();
        back();
      }}
    >
      <div className="player-option-title">
        {custom && (
          <GlassButton variant="ghost" size="icon" aria-label="返回定时选项" onClick={back}>
            <ChevronLeft size={21} />
          </GlassButton>
        )}
        <h2>{custom ? "自定义定时" : "睡眠定时"}</h2>
        <GlassButton variant="ghost" size="icon" aria-label="关闭定时面板" onClick={close}>
          <X size={19} />
        </GlassButton>
      </div>
      {ended && !sleep ? (
        <p className="sleep-ended">{player.favorites?.list ? "本集已播完" : player.favorites ? "收藏音频已播完" : "已到书尾"}，重新播放后可设置定时</p>
      ) : custom ? (
        <MinutePicker initial={minutes} finishEpisode={finish} onConfirm={startTime} />
      ) : (
        <div className="sleep-options">
          <div className="sleep-recall">
            <GlassSwitch
              label={summary}
              checked={!!sleep}
              ariaLabel={summary + (sleep ? "，取消定时" : "，开启定时")}
              onChange={(checked) => {
                if (!checked) player.cancelSleep();
                else if (lastSleep?.mode === "episodes") start(lastSleep);
                else startTime(minutes);
              }}
            />
          </div>
          <section>
            <div className="sleep-row">
              <h3>按时间</h3>
              <button
                type="button"
                className="sleep-finish"
                role="checkbox"
                aria-checked={finish}
                onClick={() => {
                  setFinish(!finish);
                  player.setFinishEpisode(!finish);
                }}
              >
                <span aria-hidden="true">{finish && <Check size={13} strokeWidth={3} />}</span>
                到时播完本集再停
              </button>
            </div>
            <div className="sleep-times">
              {presets.map((value) => (
                <button
                  key={value}
                  type="button"
                  aria-pressed={active === value}
                  onClick={() => startTime(value)}
                >
                  <span aria-hidden="true">{value}分</span>
                  <span className="sr-only">{value} 分钟</span>
                </button>
              ))}
              <button
                type="button"
                ref={customButton}
                aria-pressed={active !== undefined && !presets.includes(active)}
                onClick={() => setCustom(true)}
              >
                自定义
              </button>
            </div>
          </section>
          <section>
            <h3>按集数</h3>
            <div className="sleep-episodes">
              {episodeCounts.map((count) => (
                <button
                  key={count}
                  type="button"
                  aria-pressed={sleep?.plan.mode === "episodes" && sleep.plan.count === count}
                  onClick={() => start({ mode: "episodes", count })}
                >
                  {episodeLabel(count)}
                </button>
              ))}
            </div>
          </section>
        </div>
      )}
    </div>
  );
}
