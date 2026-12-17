import { useCallback, useLayoutEffect, useRef, useState } from "react";
import { ExternalLink, ImageOff, LoaderCircle, RefreshCw, Search } from "lucide-react";
import { GlassButton, GlassInput, GlassSelect } from "@/components/glass";
import { useApp } from "@/contexts/AppContext";
import { ApiError, describeError } from "@/lib/api";
import { UUID_RE } from "@/lib/format";
import { avatarLink } from "@/lib/entityAvatar";

export interface SearchPerson {
  id: string;
  name: string;
  narrator: boolean;
}

type PickImage = (bitmap: ImageBitmap, label: string) => void;

const providers = {
  qidian: "阅文书库",
  qimao: "七猫中文网",
  heiyan: "黑岩阅读",
  kujiang: "酷匠网",
  ximalaya: "喜马拉雅",
  baike: "快懂百科",
  bangumi: "Bangumi",
  lanren: "懒人听书",
  qingting: "蜻蜓 FM",
  weibo: "微博（新浪）",
  zongheng: "纵横中文网",
  fanqie: "番茄小说",
  tadu: "塔读文学",
  yuewen: "阅文作家专题",
  "17k": "17K 小说网",
  wikipedia: "维基百科",
  openlibrary: "Open Library",
};
type Provider = keyof typeof providers;
type Selection = Provider | "authors" | "narrators";
const authorSources: Provider[] = [
  "qidian",
  "baike",
  "bangumi",
  "zongheng",
  "heiyan",
  "17k",
  "qimao",
  "kujiang",
  "tadu",
  "yuewen",
  "wikipedia",
  "openlibrary",
];
const narratorSources: Provider[] = ["ximalaya", "baike", "bangumi"];
const hints: Record<Selection, string> = {
  authors: "点搜索后按笔名查阅文书库、七猫、黑岩、纵横等来源。书名只在本站核对。也可粘贴作者主页或作品链接。",
  qidian: "按笔名查潇湘书院的阅文书目，也可粘贴起点、潇湘作品或作家链接、QQ 阅读作家主页。",
  qimao: "输入笔名，或粘贴七猫中文网的作者主页。",
  heiyan: "输入笔名，或粘贴黑岩网作品链接。",
  kujiang: "按笔名查酷匠推荐作家，或粘贴酷匠作品链接。",
  narrators: "点击后按姓名查喜马拉雅热门主播、快懂百科和 Bangumi。也可输入喜马拉雅主播 ID 或粘贴链接。",
  ximalaya: "按姓名查热门主播，也可输入主播 ID、主页或专辑链接。",
  baike: "输入姓名、笔名或粘贴快懂百科人物词条链接。",
  bangumi: "输入作家、配音演员的姓名、别名或 Bangumi 人物主页链接。",
  lanren: "请输入懒人听书主播 ID 或粘贴主播主页链接。",
  qingting: "请粘贴蜻蜓 FM 主播主页链接或输入 32 位主播 ID。",
  weibo: "请输入微博数字 UID，或粘贴含 /u/ 的微博主页或新浪人物链接。新浪公开的头像可能较小。",
  zongheng: "请输入作者笔名、数字 ID 或粘贴纵横作家主页链接。",
  tadu: "按笔名查首页推荐作家，或粘贴塔读作者主页、作品链接。",
  yuewen: "按笔名核对阅文集团 2020 年专题收录的作家。",
  "17k": "查首页推荐、收藏榜、推荐榜和完本榜，也可输入 17K 作家 ID 或粘贴作家主页。",
  fanqie: "请输入番茄作家 ID，或粘贴作家主页、作品链接。",
  wikipedia: "按人物全名查找中文维基百科条目中的图片。",
  openlibrary: "按中文名、外文名或笔名查找作家资料。",
};

function needsIdentifier(source: Selection) {
  return source === "fanqie" || source === "lanren" || source === "weibo" || source === "qingting";
}

interface Candidate {
  name: string;
  source_url: string;
  image_url: string;
  detail: string;
  credit_url?: string;
  preview_id?: string;
}
interface Result {
  items: Candidate[];
  matched_title?: string;
  next_page?: number;
  through_page?: number;
}
interface Group extends Result {
  source: Provider;
  page?: number;
  pending?: boolean;
  paused?: boolean;
  error?: string;
}

// Copying from an app can include a title, share tracking parameters and a
// fragment. Send only a recognized public path. The server validates it again.
function sharedLink(value: string) {
  const address = value.match(/https?:\/\/[^\s，。！、“”《》【】<>"']+/i)?.[0];
  if (!address) return;
  try {
    const url = new URL(address);
    if (url.username || url.password || url.port || address.includes("\\")) return;
    const host = url.hostname;
    let source: Provider;
    if (
      [
        "www.qidian.com",
        "m.qidian.com",
        "book.qidian.com",
        "www.xxsy.net",
        "m.xxsy.net",
        "book.qq.com",
      ].includes(host)
    )
      source = "qidian";
    else if (["www.heiyan.com", "m.heiyan.com", "w2.heiyan.com"].includes(host)) source = "heiyan";
    else if (host === "www.qimao.com") source = "qimao";
    else if (["www.kujiang.com", "m.kujiang.com"].includes(host)) source = "kujiang";
    else if (["www.ximalaya.com", "ximalaya.com", "m.ximalaya.com"].includes(host)) source = "ximalaya";
    else if (["www.lanrentingshu.com", "m.lrts.me", "www.lrts.me"].includes(host)) source = "lanren";
    else if (["www.qtfm.cn", "m.qtfm.cn", "www.qingting.fm", "m.qingting.fm"].includes(host))
      source = "qingting";
    else if (["weibo.com", "www.weibo.com", "m.weibo.cn", "www.sina.cn"].includes(host)) source = "weibo";
    else if (["www.baike.com", "baike.com"].includes(host)) source = "baike";
    else if (["bgm.tv", "bangumi.tv", "chii.in"].includes(host)) source = "bangumi";
    else if (["www.tadu.com", "m.tadu.com"].includes(host)) source = "tadu";
    else if (host === "user.17k.com") {
      source = "17k";
      const id = url.searchParams.get("userId");
      if (/^\/see\/www\/?$/.test(url.pathname) && id && /^\d+$/.test(id))
        url.pathname = "/see/h5/" + id + ".html";
    } else if (host === "home.zongheng.com") source = "zongheng";
    else if (["fanqienovel.com", "www.fanqienovel.com"].includes(host)) source = "fanqie";
    else return;
    return { source, query: url.origin + url.pathname };
  } catch {
    return;
  }
}

// Loading an image is not enough. A placeholder, a transparent pixel or a
// canvas blocked by the browser cannot produce a usable avatar.
function usableImage(image: HTMLImageElement) {
  const { naturalWidth: w, naturalHeight: h } = image;
  if (Math.min(w, h) < 32 || w * h > 64_000_000) return false;
  try {
    const canvas = document.createElement("canvas");
    canvas.width = canvas.height = 16;
    const ctx = canvas.getContext("2d");
    if (!ctx) return false;
    ctx.drawImage(image, 0, 0, 16, 16);
    const pixels = ctx.getImageData(0, 0, 16, 16).data;
    let first = -1;
    for (let i = 0; i < pixels.length; i += 4) {
      if (pixels[i + 3] < 32) continue;
      if (first === -1) first = i;
      else if (
        Math.abs(pixels[first] - pixels[i]) +
          Math.abs(pixels[first + 1] - pixels[i + 1]) +
          Math.abs(pixels[first + 2] - pixels[i + 2]) >
        12
      )
        return true;
    }
  } catch {
    return false;
  }
  return false;
}

function keyOf(item: Candidate) {
  return item.preview_id ?? item.source_url + " " + item.image_url;
}

function matchesWork(source: Provider, item: Candidate) {
  return ["qidian", "qimao", "heiyan", "zongheng"].includes(source) && item.detail.startsWith("书名匹配 · ");
}

function CandidateRow({
  item,
  source,
  onPick,
  entity,
  onCheck,
}: {
  item: Candidate;
  source: Provider;
  onPick: PickImage;
  entity: string;
  onCheck: (key: string, valid: boolean | undefined) => void;
}) {
  const image = useRef<HTMLImageElement>(null);
  const [resolution, setResolution] = useState("");
  const partial = source === "ximalaya" && item.detail.startsWith("相似昵称 · ");
  const titleMatch = matchesWork(source, item);
  const illustration = source === "baike" || source === "wikipedia";
  const description =
    partial || titleMatch
      ? item.detail.replace(/^(?:书名匹配|相似昵称) · /u, "")
      : illustration
        ? item.detail.replace(/ · 词条配图$/u, "")
        : item.detail;
  const [state, setState] = useState<"loading" | "ready" | "failed" | "reading">("loading");
  const [fallback, setFallback] = useState(false);
  const preview =
    item.preview_id && UUID_RE.test(item.preview_id)
      ? "/api/v1/admin/entities/" + entity + "/avatar/previews/" + item.preview_id
      : undefined;
  // These providers support direct reads. If this device cannot
  // reach its CDN, try the exact same image through its scoped preview once.
  const direct = avatarLink(item.image_url);
  const canFallback =
    (source === "qidian" ||
      source === "qimao" ||
      source === "kujiang" ||
      source === "baike" ||
      source === "zongheng" ||
      source === "ximalaya") &&
    !!preview &&
    !!direct &&
    !fallback;
  const url = canFallback ? direct : (preview ?? direct);
  const fail = useCallback(() => {
    if (canFallback) setFallback(true);
    else setState("failed");
  }, [canFallback]);
  const key = keyOf(item);
  useLayoutEffect(() => {
    if (!url || state === "failed") onCheck(key, false);
    else if (state === "ready") onCheck(key, true);
    else if (state === "loading") onCheck(key, undefined);
  }, [key, url, state, onCheck]);
  useLayoutEffect(() => {
    if (state !== "loading") return;
    const timer = window.setTimeout(fail, canFallback ? 4500 : 15000);
    return () => window.clearTimeout(timer);
  }, [state, canFallback, fail]);
  async function choose() {
    const current = image.current;
    if (!current || state !== "ready") return;
    setState("reading");
    try {
      const bitmap = await createImageBitmap(current);
      if (image.current !== current) return bitmap.close();
      setState("ready");
      if (current.closest("[hidden]")) return bitmap.close();
      onPick(bitmap, item.name + " · " + providers[source]);
    } catch {
      setState("failed");
    }
  }
  if (!url || state === "failed") {
    return (
      <li className="avatar-unavailable">
        <ImageOff size={16} aria-hidden="true" className="shrink-0" />
        <span>图片不可用</span>
        <a className="text-link" href={avatarLink(item.source_url)} target="_blank" rel="noopener noreferrer">
          {item.name} · {providers[source]} <ExternalLink size={12} aria-hidden="true" />
        </a>
        {url && (
          <button
            type="button"
            aria-label={"重试加载" + providers[source] + "的" + item.name + "头像"}
            className="avatar-retry text-link"
            onClick={() => {
              setFallback(false);
              setResolution("");
              setState("loading");
            }}
          >
            <RefreshCw size={13} aria-hidden="true" />
            重试
          </button>
        )}
      </li>
    );
  }
  return (
    <li className="avatar-match" data-work-match={titleMatch && state === "ready" ? "" : undefined}>
      <button
        type="button"
        className="avatar-photo"
        aria-label={"裁剪" + providers[source] + "的" + item.name + "头像"}
        disabled={state !== "ready"}
        onClick={() => void choose()}
      >
        {state === "loading" && (
          <>
            <LoaderCircle className="animate-spin" size={19} aria-hidden="true" />
            {fallback && <span className="sr-only">正在尝试本站预览</span>}
          </>
        )}
        <img
          key={url}
          ref={image}
          alt={item.name + "的候选头像"}
          crossOrigin="anonymous"
          referrerPolicy="no-referrer"
          src={url}
          hidden={state === "loading"}
          onLoad={(event) => {
            const img = event.currentTarget;
            if (!usableImage(img)) return setState("failed");
            setResolution(
              Math.min(img.naturalWidth, img.naturalHeight) < 128
                ? img.naturalWidth + " × " + img.naturalHeight
                : "",
            );
            setState("ready");
          }}
          onError={fail}
        />
      </button>
      <div className="avatar-match-info">
        <strong className="line-clamp-2 text-[var(--ink-primary)]" title={item.name}>
          {item.name}
        </strong>
        {illustration && <p className="avatar-caution">词条配图，可能是封面</p>}
        {partial && <p className="avatar-caution">相似昵称，请核对主播</p>}
        {titleMatch && <p className="avatar-work-match text-xs">书名匹配</p>}
        {resolution && <p className="avatar-caution">小图 {resolution}</p>}
        <p className="line-clamp-2 text-xs" title={description}>
          {description}
        </p>
        <div className="avatar-sources">
          <a
            className="text-link"
            href={avatarLink(item.source_url)}
            target="_blank"
            rel="noopener noreferrer"
          >
            {providers[source]} <ExternalLink size={12} aria-hidden="true" />
          </a>
          {item.credit_url && (
            <a
              className="text-link"
              href={avatarLink(item.credit_url)}
              target="_blank"
              rel="noopener noreferrer"
            >
              图片许可
            </a>
          )}
        </div>
      </div>
      <GlassButton
        size="sm"
        aria-label={"选用" + item.name + "的头像"}
        variant="subtle"
        disabled={state !== "ready"}
        loading={state === "reading"}
        onClick={() => void choose()}
      >
        选用
      </GlassButton>
    </li>
  );
}

export function AvatarSearch({
  person,
  active,
  onPick,
}: {
  person: SearchPerson;
  active: boolean;
  onPick: PickImage;
}) {
  const { accountRequest } = useApp();
  const [selection, setSelection] = useState<Selection>(person.narrator ? "narrators" : "authors");
  const [draft, setDraft] = useState(person.name);
  const [groups, setGroups] = useState<Group[]>([]);
  const [verified, setVerified] = useState<Record<string, boolean | undefined>>({});
  const check = useCallback((key: string, valid: boolean | undefined) => {
    setVerified((previous) => (previous[key] === valid ? previous : { ...previous, [key]: valid }));
  }, []);
  const [message, setMessage] = useState("");
  const controller = useRef<AbortController | null>(null);
  const query = draft.trim();
  const pending = groups.filter((group) => group.pending);
  const count = groups.reduce((n, group) => n + group.items.length, 0);
  const more = groups.find((group) => group.next_page);
  const directory = groups.find((group) => group.source === "ximalaya");
  const lastPage = directory?.through_page ?? directory?.page;
  const found = groups.flatMap((group) => group.items);
  const usable = found.filter((item) => verified[keyOf(item)] === true).length;
  const loading = found.filter((item) => verified[keyOf(item)] === undefined).length;
  const matching = groups.reduce(
    (n, group) =>
      n + group.items.filter((item) => verified[keyOf(item)] && matchesWork(group.source, item)).length,
    0,
  );
  const hasError = groups.some((group) => group.error);
  const matchedTitle = groups.find((group) => group.matched_title)?.matched_title;
  const needsLink = needsIdentifier(selection);

  useLayoutEffect(() => {
    if (!active)
      setGroups((previous) =>
        previous
          .filter((group) => !group.pending || group.items.length)
          .map((group) => ({ ...group, pending: false })),
      );
    return () => controller.current?.abort();
  }, [active]);

  function clear() {
    controller.current?.abort();
    setGroups([]);
    setVerified({});
    setMessage("");
  }

  function search(page = 1, retry?: Provider) {
    if (!query || pending.length || !active) return;
    const link = sharedLink(query);
    const input = link?.query ?? query;
    const selected =
      link?.source ?? (selection === "narrators" && /^\d+$/.test(query) ? "ximalaya" : selection);
    setMessage("");
    if (!link && /[\\/:|?#@&=\p{Cc}]/u.test(query)) {
      setMessage("请粘贴支持的人物主页、专辑或作品链接。短链接请先在浏览器打开，再复制地址。");
      return;
    }
    if (!link && needsIdentifier(selected)) {
      const format =
        selected === "qingting"
          ? /^[0-9a-f]{32}$/i
          : selected === "fanqie"
            ? /^(?:-\d+|\d+(?:-\d+)?)$/
            : /^\d+$/;
      if (!format.test(input)) {
        setMessage(hints[selected]);
        return;
      }
    }
    if (link) {
      setSelection(selected);
      setDraft(input);
    }
    controller.current?.abort();
    const operation = new AbortController();
    controller.current = operation;
    const sources: Provider[] = retry
      ? [retry]
      : page > 1
        ? ["ximalaya"]
        : selected === "authors"
          ? authorSources
          : selected === "narrators"
            ? narratorSources
            : [selected];
    if (page === 1 && !retry) setVerified({});
    setGroups((previous) =>
      page > 1 || retry
        ? previous.map((group) =>
            group.source === (retry ?? "ximalaya") ? { ...group, pending: true, error: undefined } : group,
          )
        : sources.map((source) => ({ source, items: [], pending: true })),
    );
    const requestSource = (source: Provider) => {
      const update = (result: Partial<Group>) => {
        if (operation.signal.aborted) return;
        // Keep already displayed names in place when a slower source arrives.
        setGroups((previous) =>
          previous
            .map((group) => {
              if (group.source !== source) return group;
              const items = [...group.items];
              for (const item of result.items ?? []) {
                if (!items.some((entry) => entry.source_url === item.source_url)) items.push(item);
              }
              return { ...group, ...result, items, pending: false };
            })
            .sort((a, b) => Number(!!a.pending) - Number(!!b.pending)),
        );
      };
      return accountRequest<Result>(
        "/admin/entities/" + person.id + "/avatar/search",
        "POST",
        { source, query: input, ...(page > 1 ? { page } : {}) },
        undefined,
        operation.signal,
      ).then(
        (result) =>
          update({
            items: result.items,
            matched_title: result.matched_title,
            page,
            through_page: result.through_page,
            next_page: result.next_page,
          }),
        (reason) => {
          if (operation.signal.aborted) return;
          if (reason instanceof ApiError && [401, 403, 404, 409, 422].includes(reason.status)) {
            clear();
            setMessage(describeError(reason));
          } else
            update({
              error: describeError(reason),
              paused: reason instanceof ApiError && reason.code === "AVATAR_SOURCE_PAUSED",
            });
        },
      );
    };
    // Share the available connections. A slow provider must not block
    // completed results or start queued requests after closing the dialog.
    let next = 0;
    const load = async () => {
      while (!operation.signal.aborted && next < sources.length) {
        await requestSource(sources[next++]!);
      }
    };
    for (let i = 0; i < Math.min(6, sources.length); i++) void load();
  }

  const isName = !needsLink && !query.includes("/") && !/^\d+(-\d+)?$/.test(query);
  const xm = selection === "ximalaya" || selection === "narrators";
  const external = xm
    ? [["去喜马拉雅搜索", "https://www.ximalaya.com/so/" + encodeURIComponent(query)]]
    : [
        ["番茄小说", "https://fanqienovel.com/search/" + encodeURIComponent(query)],
        [
          "豆瓣读书",
          "https://search.douban.com/book/subject_search?search_text=" + encodeURIComponent(query),
        ],
      ];
  external.push([
    "去必应找图",
    "https://www.bing.com/images/search?q=" +
      encodeURIComponent(query + (person.narrator ? " 演播者" : " 作家") + " 头像"),
  ]);
  return (
    <div className="avatar-search" hidden={!active}>
      <form
        onSubmit={(event) => {
          event.preventDefault();
          search();
        }}
      >
        <GlassSelect
          label="查找来源"
          value={selection}
          onChange={(event) => {
            const source = event.target.value as Selection;
            clear();
            setSelection(source);
            if (needsIdentifier(source)) setDraft("");
            else if (!query || !isName || needsLink) setDraft(person.name);
          }}
        >
          {person.narrator ? (
            <option value="narrators">演播者综合搜索</option>
          ) : (
            <option value="authors">作者综合搜索</option>
          )}
          {Object.entries(providers).map(([key, name]) => (
            <option key={key} value={key}>
              {name}
            </option>
          ))}
        </GlassSelect>
        <div className="flex min-w-0 items-center gap-2">
          <div className="min-w-0 flex-1">
            <GlassInput
              type="search"
              aria-label="人物姓名、ID 或链接"
              autoComplete="off"
              autoCapitalize="none"
              spellCheck={false}
              enterKeyHint="search"
              placeholder={needsLink ? "粘贴链接或输入 ID" : "姓名、ID 或链接"}
              value={draft}
              onChange={(event) => {
                clear();
                const text = event.target.value;
                setDraft(text);
                const link = sharedLink(text);
                if (link) setSelection(link.source);
              }}
            />
          </div>
          <GlassButton
            type="submit"
            variant="tinted"
            disabled={!query}
            loading={pending.length > 0}
            pendingLabel="查找中"
          >
            <Search size={16} aria-hidden="true" />
            搜索
          </GlassButton>
        </div>
        {!groups.length && <p className="text-xs leading-relaxed">{hints[selection]}</p>}
      </form>
      {message && (
        <p role="alert" className="text-[var(--danger)]">
          {message}
        </p>
      )}
      <div role="status" aria-atomic="true" className="avatar-status">
        {xm && isName && lastPage && lastPage > 1 && !pending.length && (
          <p>
            喜马拉雅已查 {lastPage} 页热门专辑，匹配 {directory?.items.length ?? 0} 位主播
          </p>
        )}
        {pending.length > 0 && (
          <p>
            {pending.length > 2
              ? `正在查找头像，已完成 ${groups.length - pending.length}/${groups.length} 个来源…`
              : "正在查找" + pending.map((group) => providers[group.source]).join("、") + "…"}
          </p>
        )}
        {loading > 0 && <p>正在验证 {loading} 张图片…</p>}
        {usable > 0 && (
          <p className="avatar-ready">
            有 {usable} 张可选头像{matching > 0 && usable > 1 ? "，其中 " + matching + " 张书名匹配。" : "，"}
            请核对人物和使用许可。
          </p>
        )}
        {!pending.length &&
          !loading &&
          !usable &&
          groups.length > 0 &&
          (count > 0 ? (
            <p>找到了人物资料，但图片都不可用。可打开来源核对，或换个来源再试。</p>
          ) : matchedTitle ? (
            <p>找到《{matchedTitle}》的作者资料，暂无可用头像。可粘贴其他作者主页或作品链接。</p>
          ) : !hasError ? (
            <p>
              {xm && isName
                ? "暂未找到头像，可粘贴主播主页或专辑链接。"
                : "未找到匹配的头像，可换个笔名或粘贴作者主页、作品链接。"}
            </p>
          ) : groups.some((group) => !group.error) ? (
            <p>已响应的来源未找到匹配的头像。</p>
          ) : null)}
      </div>
      {count > 0 && (
        <ul className="avatar-results" aria-label="头像候选">
          {groups.flatMap((group) =>
            group.items.map((item) => (
              <CandidateRow
                key={keyOf(item)}
                entity={person.id}
                onCheck={check}
                item={item}
                source={group.source}
                onPick={onPick}
              />
            )),
          )}
        </ul>
      )}
      {more && !pending.length && (
        <GlassButton variant="subtle" size="sm" onClick={() => search(more.next_page)}>
          {more.error ? "重试此页" : "继续查下一页"}
        </GlassButton>
      )}
      {hasError && (
        <div role="status" className="avatar-status">
          {groups.map(
            (group) =>
              group.error && (
                <p className={count ? undefined : "text-[var(--danger)]"} key={group.source}>
                  {providers[group.source]} · {group.error}
                  {!pending.length && !group.next_page && !group.paused && (
                    <button
                      type="button"
                      className="avatar-retry text-link"
                      onClick={() => search(1, group.source)}
                      aria-label={"重试" + providers[group.source] + "搜索"}
                    >
                      重试
                    </button>
                  )}
                </p>
              ),
          )}
        </div>
      )}
      {!!groups.length && isName && !pending.length && (
        <div className="avatar-other">
          {external.map(([label, url]) => (
            <a key={label} href={url} target="_blank" rel="noopener noreferrer" className="text-link">
              {label}
              <ExternalLink size={13} aria-hidden="true" />
            </a>
          ))}
        </div>
      )}
    </div>
  );
}
