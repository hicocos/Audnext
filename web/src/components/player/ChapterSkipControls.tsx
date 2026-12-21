import { useEffect, useRef, useState } from "react";
import { Minus, Plus } from "lucide-react";
import { GlassButton } from "@/components/glass";
import { useApp } from "@/contexts/AppContext";
import { usePlayer } from "@/contexts/PlayerContext";
import { useToast } from "@/contexts/ToastContext";
import { ApiError, describeError } from "@/lib/api";
import { randomUUID } from "@/lib/browser";
import { fitsChapter, maxSkipSeconds, requestSkipSettings, validSkipSeconds } from "@/lib/chapterSkip";
import { barStyle } from "./PlaybackControls";
import "@/styles/chapter-skip.css";

interface Props {
  itemId: string;
  title: string;
  close: () => void;
}

export function ChapterSkipControls({ itemId, title, close }: Props) {
  const { accountRequest } = useApp();
  const { book, chapterProgress, acceptSkipSettings } = usePlayer();
  const { notify } = useToast();
  // Keep the point at which the panel was opened, even when playback advances.
  const [anchor] = useState(() =>
    book?.item_id === itemId && chapterProgress.chapter ? chapterProgress : null,
  );
  const [intro, setIntro] = useState("0");
  const [outro, setOutro] = useState("0");
  const [revision, setRevision] = useState<number>();
  const [retry, setRetry] = useState(0);
  const [error, setError] = useState("");
  const [conflict, setConflict] = useState(false);
  const [saving, setSaving] = useState(false);
  const form = useRef<HTMLFormElement>(null);
  const submission = useRef<{ payload: string; key: string }>(undefined);

  useEffect(() => {
    const controller = new AbortController();
    const { signal } = controller;
    setError("");
    setConflict(false);
    setRevision(undefined);
    void requestSkipSettings(accountRequest, itemId, signal)
      .then((next) => {
        if (signal.aborted) return;
        acceptSkipSettings(next);
        setIntro(String(next.intro_seconds));
        setOutro(String(next.outro_seconds));
        setRevision(next.revision);
      })
      .catch((cause) => {
        if (!signal.aborted) setError(describeError(cause));
      });
    return () => controller.abort();
  }, [accountRequest, acceptSkipSettings, itemId, retry]);

  if (revision === undefined) {
    return (
      <div className="skip-loading" role="status">
        {error || "正在读取跳过设置…"}
        {error && (
          <GlassButton size="sm" onClick={() => setRetry(retry + 1)}>
            重试
          </GlassButton>
        )}
      </div>
    );
  }
  const valid = [intro, outro].every((part) => /^\d+$/.test(part) && validSkipSeconds(Number(part)));
  const tooShort = anchor && !fitsChapter(anchor.durationMs, Number(intro), Number(outro));
  const save = async () => {
    if (saving || !valid || conflict) return;
    setSaving(true);
    setError("");
    const change = {
      expected_revision: revision,
      intro_seconds: Number(intro),
      outro_seconds: Number(outro),
    };
    const payload = JSON.stringify(change);
    if (submission.current?.payload !== payload) submission.current = { payload, key: randomUUID() };
    try {
      const next = await requestSkipSettings(
        accountRequest,
        itemId,
        undefined,
        change,
        submission.current.key,
      );
      acceptSkipSettings(next);
      if (form.current) {
        notify(
          next.intro_seconds || next.outro_seconds ? "已保存本专辑的跳过设置" : "本专辑已关闭自动跳过",
          "success",
        );
        close();
      }
    } catch (cause) {
      if (cause instanceof ApiError && cause.code === "REVISION_MISMATCH") {
        setConflict(true);
        setError("其他设备已修改设置，请读取最新设置后再调整。");
      } else setError(describeError(cause));
    } finally {
      setSaving(false);
    }
  };
  return (
    <form
      className="chapter-skip"
      ref={form}
      onSubmit={(event) => {
        event.preventDefault();
        void save();
      }}
    >
      <p className="skip-scope">
        仅此专辑<span title={title}>{title}</span>
      </p>
      <fieldset disabled={saving}>
        <Seconds
          label="片头"
          value={intro}
          setValue={setIntro}
          sample={anchor && Math.floor(anchor.elapsedMs / 1000)}
        />
        <Seconds
          label="片尾"
          value={outro}
          setValue={setOutro}
          sample={anchor && Math.ceil((anchor.durationMs - anchor.elapsedMs) / 1000)}
        />
      </fieldset>
      <div className="skip-hint" role="status">
        {error ||
          (!valid
            ? "请输入 0–180 之间的整数秒数。"
            : tooShort
              ? "本集较短，将完整播放。"
              : "设为 0 秒可关闭，设置随账号同步。")}
      </div>
      <div className="skip-actions">
        <GlassButton
          variant="subtle"
          disabled={saving}
          onClick={() => {
            setIntro("0");
            setOutro("0");
          }}
        >
          重置
        </GlassButton>
        {conflict ? (
          <GlassButton variant="tinted" onClick={() => setRetry(retry + 1)}>
            读取最新设置
          </GlassButton>
        ) : (
          <GlassButton
            variant="tinted"
            type="submit"
            disabled={!valid}
            loading={saving}
            pendingLabel="正在保存"
          >
            保存
          </GlassButton>
        )}
      </div>
    </form>
  );
}

function Seconds({
  label,
  value,
  setValue,
  sample,
}: {
  label: string;
  value: string;
  setValue: (next: string) => void;
  sample: number | null;
}) {
  const seconds = Math.min(Number(value), maxSkipSeconds);
  return (
    <div className="skip-part">
      <div className="skip-row">
        <strong>{label}</strong>
        <div className="skip-stepper">
          <button
            type="button"
            disabled={!seconds}
            aria-label={label + "减一秒"}
            onClick={() => setValue(String(seconds - 1))}
          >
            <Minus size={17} />
          </button>
          <label>
            <input
              type="text"
              inputMode="numeric"
              maxLength={3}
              required
              aria-label={label + "秒数"}
              aria-invalid={!value || !validSkipSeconds(Number(value))}
              value={value}
              onFocus={(e) => e.currentTarget.select()}
              onChange={(e) => {
                if (/^\d{0,3}$/.test(e.target.value)) setValue(e.target.value);
              }}
            />
            秒
          </label>
          <button
            type="button"
            disabled={seconds >= maxSkipSeconds}
            aria-label={label + "加一秒"}
            onClick={() => setValue(String(seconds + 1))}
          >
            <Plus size={17} />
          </button>
        </div>
      </div>
      <input
        className="glass-slider"
        type="range"
        aria-label={"跳过" + label}
        aria-valuetext={seconds + " 秒"}
        min={0}
        max={maxSkipSeconds}
        step={1}
        value={seconds}
        style={barStyle((seconds / maxSkipSeconds) * 100)}
        onChange={(e) => setValue(e.target.value)}
      />
      <div className="skip-scale">
        <span>0 秒</span>
        {sample !== null && sample > 0 && validSkipSeconds(sample) && (
          <button type="button" onClick={() => setValue(String(sample))}>
            {label === "片头" ? "用当前进度" : "用剩余时间"} ·{" "}
            <span className="whitespace-nowrap">{sample} 秒</span>
          </button>
        )}
        <span>{maxSkipSeconds} 秒</span>
      </div>
    </div>
  );
}
