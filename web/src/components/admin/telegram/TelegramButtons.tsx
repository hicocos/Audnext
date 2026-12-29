import { useState } from "react";
import { Link } from "react-router";
import {
  ArrowDown,
  ArrowUp,
  ArrowUpRight,
  Bell,
  BookOpenText,
  CalendarCheck,
  ChartNoAxesColumn,
  ChevronDown,
  Dices,
  Gamepad2,
  Globe2,
  Headphones,
  Link2,
  LockKeyhole,
  MessageSquare,
  Plus,
  Ticket,
  Trash2,
  UserPlus,
  UserRound,
  WandSparkles,
} from "lucide-react";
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
import {
  applyPreset,
  features,
  savedLineText,
  menuPresets,
  reason,
  styleLabels,
  type Color,
  type Feature,
  type TelegramAction,
  type TelegramButton,
  type TelegramMenu,
  type TelegramContext,
  type TelegramTemplate,
  type TelegramLink,
} from "@/lib/telegramMenu";
import { featureGroups, telegramPath } from "@/lib/telegramAdmin";
import { renewalCost } from "@/lib/membership";

const icons = {
  register: UserPlus,
  bind: Link2,
  account: UserRound,
  checkin: CalendarCheck,
  listening: Headphones,
  renew: Ticket,
  report: ChartNoAxesColumn,
  discover: Dices,
  quiz: Gamepad2,
  remind: Bell,
  feedback: MessageSquare,
  help: BookOpenText,
  site: ArrowUpRight,
  lines: Globe2,
};
type Props = {
  menu: TelegramMenu;
  context: TelegramContext;
  change: (menu: TelegramMenu, view?: TelegramTemplate | "lines") => void;
};

function previewFor(id: Feature) {
  if (id === "lines") return "lines";
  return id === "bind" || id === "register" ? "welcome" : "greeting";
}

const layouts = [
  { value: "home" as const, label: "首页按钮" },
  { value: "more" as const, label: "分组按钮" },
  { value: "links" as const, label: "外部链接" },
];

export function TelegramButtons({ menu, context, change, item }: Props & { item: string }) {
  const focus = menu.buttons.find((b) => b.id === item)?.id;
  const [open, expand] = useState<Feature | undefined>(focus);
  const [layout, select] = useState<(typeof layouts)[number]["value"]>(item === "links" ? "links" : "home");
  const { buttons } = menu;
  const setFeature = (id: Feature, values: Partial<Omit<TelegramAction, "id">>) =>
    change(
      {
        ...menu,
        buttons: buttons.map((b) => (b.id === id ? { ...b, ...values } : b)),
      },
      previewFor(id),
    );
  const move = (id: Feature, other: Feature) => {
    const a = buttons.findIndex((b) => b.id === id);
    const b = buttons.findIndex((b) => b.id === other);
    const next = buttons.slice();
    [next[a], next[b]] = [next[b], next[a]];
    change({ ...menu, buttons: next }, previewFor(id));
  };
  const sections = Object.entries(featureGroups).filter(([key, group]) => {
    if (item === "layout") return false;
    if (focus) return (group.ids as Feature[]).includes(focus);
    return layout === "home"
      ? key === "guest" || key === "home"
      : layout === "more" && key !== "guest" && key !== "home";
  });
  const pointsOff =
    buttons.some(
      (b) => b.enabled && ["checkin", "listening", "renew"].includes(b.id) && reason(b.id, context),
    ) && !context.site.maintenance;
  return (
    <>
      {focus || item === "layout" ? (
        <Link className="tg-inline-link text-sm" to={telegramPath("menu")}>
          查看所有菜单按钮
        </Link>
      ) : (
        <GlassTabs
          ariaLabel="编辑菜单"
          className="tg-editor-tabs"
          value={layout}
          items={layouts}
          onChange={(next) => {
            select(next);
            expand(undefined);
          }}
        />
      )}
      {sections.map(([key, section]) => {
        const isGuest = key === "guest";
        const group = buttons.filter((b) => (section.ids as Feature[]).includes(b.id));
        return (
          <GlassCard key={key} className="tg-features">
            <div className="tg-line">
              <h2 className="tg-subtitle">{section.title}</h2>
              <span className="tg-small">
                {isGuest ? "未绑定时显示" : key === "home" ? "已绑定读者可见" : "位于同名子菜单"}
              </span>
            </div>
            {group.map((b, i) => {
              const id = b.id;
              if (focus && id !== focus) return null;
              const title = features[id];
              const Icon = icons[id];
              const issue = reason(id, context);
              const expanded = open === id;
              return (
                <section key={id} className="tg-feature" data-enabled={b.enabled}>
                  <div className="tg-feature-line">
                    <button
                      type="button"
                      className="tg-feature-edit"
                      aria-label={"编辑" + title}
                      aria-expanded={expanded}
                      onClick={() => {
                        expand(expanded ? undefined : id);
                        if (!expanded) change(menu, previewFor(id));
                      }}
                    >
                      <span className="tg-feature-symbol">
                        <Icon aria-hidden size={18} />
                      </span>
                      <span className="tg-feature-body">
                        <span className="tg-feature-title">
                          <span className="sr-only">编辑</span>
                          {title}
                          {b.label !== title && !b.label.endsWith(title) && (
                            <span className="tg-custom-label">{b.label}</span>
                          )}
                          {b.enabled && issue && <GlassBadge tone="warning">{issue}</GlassBadge>}
                        </span>
                        {id === "lines" && <span className="tg-small">点击后回复线路名称和网址</span>}
                        {id === "checkin" && context.checkin_challenge && (
                          <span className="tg-small">已开启人机验证，需在网页签到</span>
                        )}
                      </span>
                      <ChevronDown aria-hidden className="tg-chevron" size={16} />
                    </button>
                    {id === "bind" ? (
                      <span className="tg-fixed">
                        <LockKeyhole size={12} aria-hidden />
                        必留
                      </span>
                    ) : (
                      <GlassSwitch
                        ariaLabel={title}
                        checked={b.enabled}
                        onChange={(enabled) => {
                          if (id === "lines" && enabled) expand(id);
                          setFeature(id, { enabled });
                        }}
                      />
                    )}
                  </div>
                  {expanded && (
                    <div className="tg-feature-detail">
                      {id === "lines" && (
                        <GlassTextarea
                          label="线路网址"
                          hint="可在 HTTPS 网址上方写名称，也可只填网址。机器人会保留分组空行。"
                          placeholder={
                            "直连线路：\nhttps://books.example.org/\n\n备用线路：\nhttps://backup.example.org/"
                          }
                          rows={7}
                          value={b.lineDraft ?? savedLineText(b)}
                          autoCapitalize="none"
                          autoCorrect="off"
                          autoComplete="off"
                          spellCheck={false}
                          onChange={(e) =>
                            setFeature(id, {
                              lineDraft: e.target.value === savedLineText(b) ? undefined : e.target.value,
                            })
                          }
                        />
                      )}
                      <details
                        className="tg-disclosure"
                        open={id !== "lines" && id !== "quiz" && id !== "renew"}
                      >
                        <summary>名称、颜色与位置</summary>
                        <div className="space-y-3 pt-3">
                          <ButtonFields value={b} name={title} update={(v) => setFeature(id, v)} />
                          <div className="tg-line">
                            <span className="tg-small">
                              菜单顺序 · {i + 1} / {group.length}
                            </span>
                            <div className="flex gap-1">
                              <GlassButton
                                size="sm"
                                aria-label={"上移" + title}
                                disabled={!i}
                                onClick={() => move(id, group[i - 1].id)}
                              >
                                <ArrowUp size={14} />
                                上移
                              </GlassButton>
                              <GlassButton
                                size="sm"
                                aria-label={"下移" + title}
                                disabled={i === group.length - 1}
                                onClick={() => move(id, group[i + 1].id)}
                              >
                                <ArrowDown size={14} />
                                下移
                              </GlassButton>
                            </div>
                          </div>
                        </div>
                      </details>
                      {id === "renew" && <Plans menu={menu} context={context} change={change} />}
                      {id === "quiz" && (
                        <>
                          <GlassSelect
                            label="出题线索"
                            value={menu.quiz_mode}
                            onChange={(e) =>
                              change(
                                { ...menu, quiz_mode: e.target.value as TelegramMenu["quiz_mode"] },
                                "greeting",
                              )
                            }
                          >
                            <option value="mixed">混合出题</option>
                            <option value="authors">只猜作者的书</option>
                            <option value="narrators">只猜演播者的书</option>
                          </GlassSelect>
                          <GlassSelect
                            label="每局题数"
                            value={menu.quiz_rounds}
                            onChange={(e) =>
                              change({ ...menu, quiz_rounds: Number(e.target.value) }, "greeting")
                            }
                          >
                            {[1, 2, 3, 4, 5].map((n) => (
                              <option key={n} value={n}>
                                {n} 题
                              </option>
                            ))}
                          </GlassSelect>
                          <p className="tg-small">
                            至少 3 本可播放的书，作者或演播者须可区分。每题 10 分钟，限答一次。
                          </p>
                        </>
                      )}
                      {id === "remind" && (
                        <Link className="tg-inline-link text-sm" to={telegramPath("messages", "reminder")}>
                          设置提醒时间和文案
                        </Link>
                      )}
                      {id === "register" && (
                        <p className="tg-small">关闭将取消未完成的私聊注册，网页注册不受影响。</p>
                      )}
                    </div>
                  )}
                </section>
              );
            })}
          </GlassCard>
        );
      })}
      {layout === "links" && !focus && <CustomLinks menu={menu} context={context} change={change} />}
      {!focus && layout !== "links" && (
        <>
          {pointsOff && (
            <p className="tg-small">
              未开放的积分功能会自动隐藏。
              <Link className="tg-inline-link" to="/admin/points">
                设置积分
                <ArrowUpRight size={13} />
              </Link>
            </p>
          )}
          <GlassCard>
            <details className="tg-disclosure" open={item === "layout"}>
              <summary>
                <WandSparkles size={16} />
                菜单布局和预设
              </summary>
              <div className="space-y-3 pt-3">
                <GlassTabs
                  size="sm"
                  ariaLabel="按钮列数"
                  value={menu.columns === 2 ? "two" : "one"}
                  items={[
                    { label: "单列", value: "one" },
                    { label: "双列", value: "two" },
                  ]}
                  onChange={(v) => change({ ...menu, columns: v === "two" ? 2 : 1 })}
                />
                <div className="tg-presets">
                  {menuPresets.map((preset) => {
                    const next = applyPreset(menu, preset.ids);
                    return (
                      <button
                        type="button"
                        key={preset.label}
                        aria-pressed={buttons.every((b, i) => b.enabled === next.buttons[i].enabled)}
                        onClick={() => change(next, "greeting")}
                      >
                        {preset.label}
                      </button>
                    );
                  })}
                </div>
                <p className="tg-small">预设仅调整按钮开关，保留注册、绑定、帮助、线路和外部链接。</p>
              </div>
            </details>
          </GlassCard>
        </>
      )}
    </>
  );
}

function ButtonFields({
  value,
  name,
  update,
}: {
  value: TelegramButton;
  name: string;
  update: (changes: Partial<TelegramButton>) => void;
}) {
  return (
    <>
      <GlassInput
        label="按钮名称"
        aria-label={name + "的按钮名称"}
        value={value.label}
        autoComplete="off"
        maxLength={36}
        onChange={(e) => update({ label: e.target.value })}
        hint={Array.from(value.label).length + " / 18"}
      />
      <div className="tg-colors" role="group" aria-label={name + "的配色"}>
        {(Object.keys(styleLabels) as Color[]).map((color) => (
          <button
            type="button"
            key={color}
            data-style={color}
            aria-pressed={value.style === color}
            onClick={() => update({ style: color })}
          >
            <span aria-hidden />
            {styleLabels[color]}
          </button>
        ))}
      </div>
    </>
  );
}

function Plans({ menu, context, change }: Props) {
  const { plans } = menu;
  function edit(index: number, days?: number) {
    const next = plans.slice();
    if (days === undefined) next.splice(index, 1);
    else next[index] = days;
    change({ ...menu, plans: next }, "greeting");
  }
  return (
    <div className="tg-border space-y-2">
      <h3 className="text-sm font-medium">续期方案</h3>
      <p className="tg-small">每档 1–3650 天，最多 6 档，沿用站点折扣。</p>
      {plans.map((d, i) => (
        <div className="tg-plan" key={i}>
          <GlassInput
            aria-label={"方案 " + (i + 1) + " 天数"}
            type="number"
            min={1}
            max={3650}
            inputMode="numeric"
            value={d || ""}
            onChange={(e) => edit(i, Number(e.target.value))}
          />
          <span>天</span>
          <span>{context.points.enabled && d > 0 ? renewalCost(context.points, d) + " 分" : "暂未开放"}</span>
          <GlassButton
            size="icon"
            variant="ghost"
            aria-label={"删除方案 " + (i + 1)}
            disabled={plans.length === 1}
            onClick={() => edit(i)}
          >
            <Trash2 size={15} />
          </GlassButton>
        </div>
      ))}
      <GlassButton
        size="sm"
        disabled={plans.length >= 6}
        onClick={() => edit(plans.length, [1, 7, 30, 90, 180, 365, 14].find((d) => !plans.includes(d))!)}
      >
        <Plus size={15} />
        添加方案
      </GlassButton>
    </div>
  );
}

function CustomLinks({ menu, change }: Props) {
  const { links } = menu;
  function update(i: number, patch: Partial<TelegramLink>) {
    const next = links.slice();
    next[i] = { ...next[i], ...patch };
    change({ ...menu, links: next }, next[i].audience === "guest" ? "welcome" : "greeting");
  }
  return (
    <GlassCard className="space-y-3">
      <div className="tg-line">
        <h2 className="tg-subtitle">自定义链接</h2>
        <span className="tg-small">{links.length} / 3</span>
      </div>
      <p className="tg-small">读者点击后直接打开网页。需要回复网址时，请使用「线路」按钮。</p>
      {links.map((l, i) => {
        const title = "链接 " + (i + 1);
        return (
          <section key={i} className="tg-feature-detail">
            <div className="tg-line">
              <GlassSwitch label={title} checked={l.enabled} onChange={(enabled) => update(i, { enabled })} />
              <GlassButton
                size="sm"
                variant="ghost"
                aria-label={"删除" + title}
                onClick={() => change({ ...menu, links: links.filter((_, index) => index !== i) })}
              >
                <Trash2 size={15} />
                删除
              </GlassButton>
            </div>
            <ButtonFields value={l} name={title} update={(patch) => update(i, patch)} />
            <GlassInput
              aria-label={title + "网址"}
              label="网址"
              type="url"
              autoComplete="off"
              spellCheck={false}
              maxLength={512}
              placeholder="https://t.me/…"
              value={l.url}
              onChange={(e) => update(i, { url: e.target.value })}
            />
            <GlassSelect
              label="可见范围"
              aria-label={title + "可见范围"}
              value={l.audience}
              onChange={(e) => update(i, { audience: e.target.value as TelegramLink["audience"] })}
            >
              <option value="member">仅已绑定</option>
              <option value="guest">仅未绑定</option>
              <option value="all">所有读者</option>
            </GlassSelect>
          </section>
        );
      })}
      <GlassButton
        size="sm"
        disabled={links.length >= 3}
        onClick={() =>
          update(links.length, {
            label: "读者社群",
            style: "plain",
            url: "",
            audience: "member",
            enabled: true,
          })
        }
      >
        <Plus size={15} />
        添加链接
      </GlassButton>
    </GlassCard>
  );
}
