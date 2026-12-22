import { useRef, useState } from "react";
import { Bell, MessageCircle, RotateCcw } from "lucide-react";
import {
  GlassBadge,
  GlassButton,
  GlassCard,
  GlassInput,
  GlassSelect,
  GlassSwitch,
  GlassTabs,
  GlassTextarea,
} from "@/components/glass";
import type { TelegramSettings } from "@/lib/telegram";
import { fields, textNames, textProblem, type TelegramMenu, type TelegramTemplate } from "@/lib/telegramMenu";
import { clock } from "./TelegramPreview";

const tabs = (Object.keys(textNames) as TelegramTemplate[]).map((value) => ({
  value,
  label: textNames[value],
}));
const info = {
  welcome: "首次私聊时显示。",
  greeting: "绑定后打开主菜单时显示。",
  help: "可引用公告、帮助和联系方式。",
  reminder: "用于到期前提醒，请保留到期时间变量。",
};
const hours = Array.from({ length: 24 }, (_, i) => i);

export function TelegramMessages({
  config,
  menu,
  change,
  preview,
}: {
  config: TelegramSettings;
  menu: TelegramMenu;
  change: (next: TelegramMenu, view?: TelegramTemplate) => void;
  preview: (view: TelegramTemplate) => void;
}) {
  const [name, select] = useState<TelegramTemplate>("welcome");
  const area = useRef<HTMLDivElement>(null);
  const current = menu[name];
  const error = textProblem(current, name);
  const enabled = menu.buttons.some((b) => b.id === "remind" && b.enabled);
  function edit(text: string) {
    change({ ...menu, [name]: text }, name);
  }
  function insert(field: string) {
    const input = area.current?.querySelector("textarea");
    if (!input) return;
    const { selectionStart: start, selectionEnd: end } = input;
    const value = "{" + field + "}";
    // Restore the caret without stealing focus if the user already moved
    // to a different field before the next frame.
    input.focus({ preventScroll: true });
    edit(current.slice(0, start) + value + current.slice(end));
    queueMicrotask(() => {
      if (document.activeElement === input)
        input.setSelectionRange(start + value.length, start + value.length);
    });
  }
  function pick(v: TelegramTemplate) {
    select(v);
    preview(v);
  }
  return (
    <>
      <GlassCard className="space-y-4">
        <h2 className="tg-subtitle">
          <MessageCircle size={17} aria-hidden />
          消息文案
        </h2>
        <GlassTabs
          ariaLabel="编辑消息"
          items={tabs}
          value={name}
          size="sm"
          className="tg-message-tabs"
          onChange={pick}
        />
        <div ref={area}>
          <GlassTextarea
            key={name}
            rows={5}
            aria-label={textNames[name] + "文案"}
            maxLength={800}
            value={current}
            onChange={(e) => edit(e.target.value)}
            onFocus={() => preview(name)}
            aria-invalid={!!error}
          />
        </div>
        <div className="tg-line">
          <span className="tg-small">{Array.from(current).length} / 400</span>
          <GlassButton
            size="sm"
            variant="ghost"
            disabled={current === config.defaults[name]}
            onClick={() => edit(config.defaults[name])}
          >
            <RotateCcw size={13} />
            恢复此条
          </GlassButton>
        </div>
        {error && (
          <p className="tg-invalid" role="alert">
            {error}
          </p>
        )}
        <div className="space-y-2">
          <h3 className="text-sm font-medium">插入变量</h3>
          <div className="flex flex-wrap gap-1.5">
            {Object.keys(fields(name)).map((key) => (
              <button
                className="tg-variable"
                type="button"
                key={key}
                aria-label={"插入" + key}
                onClick={() => insert(key)}
              >
                {"{" + key + "}"}
              </button>
            ))}
          </div>
          <p className="tg-small">{info[name]}</p>
        </div>
      </GlassCard>
      <GlassCard className="space-y-4">
        <div className="tg-line">
          <h2 className="tg-subtitle">
            <Bell size={17} aria-hidden />
            到期提醒
          </h2>
          <GlassBadge tone={enabled && config.running ? "success" : "neutral"}>
            {enabled ? (config.running ? "已开放订阅" : "等待开启机器人") : "已暂停"}
          </GlassBadge>
        </div>
        <GlassSwitch
          label="允许读者订阅"
          checked={enabled}
          description={"当前 " + config.subscribed + " 人订阅。关闭后暂停发送，保留订阅记录。"}
          onChange={(on) => {
            change(
              { ...menu, buttons: menu.buttons.map((b) => (b.id === "remind" ? { ...b, enabled: on } : b)) },
              "reminder",
            );
            select("reminder");
          }}
        />
        <div className="tg-schedule">
          <GlassInput
            label="提前天数"
            type="number"
            inputMode="numeric"
            min={1}
            max={30}
            value={menu.lead_days || ""}
            onChange={(e) => change({ ...menu, lead_days: Number(e.target.value) }, "reminder")}
          />
          <GlassSelect
            label="开始时间"
            value={menu.hour}
            onChange={(e) => change({ ...menu, hour: Number(e.target.value) }, "reminder")}
          >
            {hours.map((h) => (
              <option key={h} value={h}>
                {clock(h)}
              </option>
            ))}
          </GlassSelect>
          <GlassSelect
            label="结束时间"
            value={menu.end_hour}
            onChange={(e) => change({ ...menu, end_hour: Number(e.target.value) }, "reminder")}
          >
            {hours.map((h) => (
              <option key={h + 1} value={h + 1}>
                {clock(h + 1)}
              </option>
            ))}
          </GlassSelect>
        </div>
        <p className="tg-small">
          按北京时间，在到期前 1 至 30
          天内的所选时段提醒一次。仅限主动订阅的限时会员，长期会员和已停用账号不会收到提醒。
        </p>
        <div className="tg-border space-y-2">
          <h3 className="text-sm font-medium">可选的多次提醒</h3>
          <p className="tg-small">
            读者单独选择后才会按这些时点接收提醒。留空时仅提供单次提醒，已选择多次的读者会恢复为单次。
          </p>
          <div className="flex flex-wrap gap-2">
            {[30, 14, 7, 3, 1, 0].map((day) => {
              const current = menu.services.reminder_days;
              const on = current.includes(day);
              return (
                <GlassButton
                  key={day}
                  size="sm"
                  aria-pressed={on}
                  variant={on ? "tinted" : "glass"}
                  onClick={() => {
                    const reminder_days = on
                      ? current.filter((d) => d !== day)
                      : [...current, day].sort((a, b) => b - a);
                    change({ ...menu, services: { ...menu.services, reminder_days } }, "reminder");
                  }}
                >
                  {day ? "提前 " + day + " 天" : "到期后"}
                </GlassButton>
              );
            })}
          </div>
        </div>
        {name !== "reminder" && (
          <GlassButton
            size="sm"
            onClick={() => {
              pick("reminder");
              area.current?.scrollIntoView({ block: "center" });
            }}
          >
            编辑提醒文案
          </GlassButton>
        )}
      </GlassCard>
    </>
  );
}
