import { randomUUID } from "@/lib/browser";
import { useState } from "react";
import { Check, ListPlus, Plus } from "lucide-react";
import { useApp } from "@/contexts/AppContext";
import { useToast } from "@/contexts/ToastContext";
import { useAccountData } from "@/hooks/useAccountData";
import { describeError } from "@/lib/api";
import { appendBooks, episodeSelection, isNamedList, listSize, saveCollection, type Collections } from "@/lib/collections";
import type { BookDetail, Track } from "@/lib/types";
import { EpisodePicker } from "./EpisodePicker";
import { GlassButton, GlassInput, GlassModal } from "@/components/glass";
import { trackLabel } from "@/lib/trackFavorites";
import { LoadError } from "@/components/ReaderState";

export function NewList({ onCreated, keys = [] }: { onCreated: (id: string) => void; keys?: string[] }) {
  const { accountRequest } = useApp();
  const { notify } = useToast();
  const [name, setName] = useState("");
  const [id, setId] = useState(() => randomUUID());
  const [creating, setCreating] = useState(false);
  const create = async () => {
    if (creating || !name.trim()) return;
    setCreating(true);
    try {
      await saveCollection(
        accountRequest,
        { collection_id: id, items: [], name: name.trim(), revision: 0 },
        keys.slice(0, 384),
      );
      if (keys.length > 384) {
        try {
          await appendBooks(accountRequest, id, keys.slice(384));
        } catch (error) {
          notify("书单已创建，部分内容未添加。" + describeError(error), "error");
          onCreated(id);
          return;
        }
      }
      notify(keys.length ? "已创建书单并添加所选内容" : "书单已创建", "success");
      setName("");
      setId(randomUUID());
      onCreated(id);
    } catch (e) {
      notify(describeError(e), "error");
    } finally {
      setCreating(false);
    }
  };
  return (
    <form
      className="flex flex-wrap items-end gap-2"
      onSubmit={(e) => {
        e.preventDefault();
        void create();
      }}
    >
      <div className="min-w-32 flex-1">
        <GlassInput
          label="新建书单"
          required
          maxLength={100}
          placeholder="书单名称"
          value={name}
          disabled={creating}
          onChange={(e) => setName(e.target.value)}
        />
      </div>
      <GlassButton variant="tinted" type="submit" disabled={!name.trim()} loading={creating}>
        <Plus size={16} />
        {keys.length ? "创建并加入" : "创建"}
      </GlassButton>
    </form>
  );
}

type PickerTarget = { book: BookDetail; current?: never } |
  { book: Pick<BookDetail, "item_id" | "title">; current: Track };

export function CollectionPicker({ book, current, onClose }: PickerTarget & { onClose: () => void }) {
  const { accountRequest, site } = useApp();
  const { notify } = useToast();
  const [tracks, setTracks] = useState<Track[]>(current ? [current] : []);
  const canPick = !current && !!site?.collection_tracks && !!book.timeline?.tracks.length;
  const [step, setStep] = useState<"initial" | "edit" | "lists">(canPick ? "initial" : "lists");
  const keys = tracks.length ? tracks.map((t) => book.item_id + "/" + t.track_id) : [book.item_id];
  const { data, error, reload, loading } = useAccountData<Collections>(
    "/me/collections?summary=true&named_only=true&include_tracks=true&contains_item=" + book.item_id +
      (current ? "&contains_track=" + current.track_id : ""),
  );
  const [busy, setBusy] = useState<string>();
  const lists = data?.items.filter(isNamedList) || [];
  const add = async (id: string) => {
    if (busy) return;
    setBusy(id);
    try {
      const count = await appendBooks(accountRequest, id, keys);
      notify(count ? (tracks.length ? "已加入 " + count + " 集" : "已加入书单") : "所选内容已在书单中", "success");
      onClose();
    } catch (e) {
      notify(describeError(e), "error");
      reload();
    } finally {
      setBusy(undefined);
    }
  };
  if (!current && step !== "lists") return (
    <EpisodePicker book={book} initial={tracks} onBack={() => step === "initial" ? onClose() : setStep("lists")}
      onPick={(rows) => { setTracks(rows); setStep("lists"); }} />
  );
  return (
    <GlassModal open onClose={onClose} title="加入书单"
      subtitle={current ? trackLabel(current) + " · " + book.title : book.title}>
      <div className="space-y-5">
        {canPick && (
          <GlassButton className="w-full justify-between" disabled={!!busy} variant="subtle" onClick={() => setStep("edit")}>
            <span className="min-w-0 flex-1 truncate text-left">{episodeSelection(tracks)}</span>
            <span className="text-[var(--accent)]">修改选集</span>
          </GlassButton>
        )}
        {error && <LoadError message={error} retry={reload} />}
        {loading && <p role="status">正在加载书单…</p>}
        {data && <NewList onCreated={onClose} keys={keys} />}
        {lists.length > 0 && (
          <div className="space-y-1">
            <h3 className="mb-1.5 text-[.8125rem] font-medium text-[var(--ink-secondary)]">我的书单</h3>
            {lists.map((list) => {
              const added = current ? !!list.contains_item : !tracks.length &&
                (list.contains_item ?? list.items.some((i) => !i.track && i.item_id === book.item_id));
              return (
                <GlassButton
                  className="w-full justify-start"
                  key={list.collection_id}
                  disabled={added || !!busy}
                  loading={list.collection_id === busy}
                  variant="subtle"
                  onClick={() => add(list.collection_id)}
                >
                  {added ? <Check size={18} /> : <ListPlus size={18} />}
                  <span className="min-w-0 flex-1 truncate text-left">{list.name}</span>
                  <span className="text-xs text-[var(--ink-muted)]">
                    {added ? "已加入" : listSize(list)}
                  </span>
                </GlassButton>
              );
            })}
          </div>
        )}
      </div>
    </GlassModal>
  );
}
