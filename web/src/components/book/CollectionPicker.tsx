import { randomUUID } from "@/lib/browser";
import { useState } from "react";
import { Check, ListMusic, ListPlus, Plus } from "lucide-react";
import { useApp } from "@/contexts/AppContext";
import { useToast } from "@/contexts/ToastContext";
import { useAccountData } from "@/hooks/useAccountData";
import { describeError } from "@/lib/api";
import { appendBook, saveCollection, type Collections } from "@/lib/collections";
import { QUEUE_COLLECTION_ID } from "@/lib/format";
import type { CollectionEntry } from "@/lib/types";
import { GlassButton, GlassInput, GlassModal } from "@/components/glass";
import { LoadError } from "@/components/ReaderState";

export function NewList({ onCreated, book }: { onCreated: (id: string) => void; book?: CollectionEntry }) {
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
        book ? [book.item_id] : [],
      );
      notify(book ? "已创建书单并加入这本书" : "书单已创建", "success");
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
        {book ? "创建并加入" : "创建"}
      </GlassButton>
    </form>
  );
}

export function CollectionPicker({ book, onClose }: { book: CollectionEntry; onClose: () => void }) {
  const { accountRequest } = useApp();
  const { notify } = useToast();
  const { data, error, reload, loading } = useAccountData<Collections>(
    "/me/collections?summary=true&contains_item=" + book.item_id,
  );
  const [busy, setBusy] = useState<string>();
  const lists = data?.items.filter((row) => row.name !== null) || [];
  const add = async (id: string) => {
    if (busy) return;
    setBusy(id);
    try {
      const appended = await appendBook(accountRequest, id, book.item_id);
      notify(appended ? "已加入书单" : "书单里已有这本书", "success");
      onClose();
    } catch (e) {
      notify(describeError(e), "error");
      reload();
    } finally {
      setBusy(undefined);
    }
  };
  return (
    <GlassModal open onClose={onClose} title="加入书单" subtitle={book.title}>
      <div className="space-y-5">
        {error && <LoadError message={error} retry={reload} />}
        {loading && <p role="status">正在加载书单…</p>}
        {data && <NewList onCreated={onClose} book={book} />}
        {lists.length > 0 && (
          <div className="space-y-1">
            <h3 className="mb-1.5 text-[.8125rem] font-medium text-[var(--ink-secondary)]">我的书单</h3>
            {lists.map((list) => {
              const added = list.contains_item ?? list.items.some((i) => i.item_id === book.item_id);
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
                    {added ? "已加入" : (list.item_count ?? list.items.length) + " 本"}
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

export function AddToQueue({ itemId }: { itemId: string }) {
  const { accountRequest } = useApp();
  const { notify } = useToast();
  const [loading, setLoading] = useState(false);
  const add = async () => {
    setLoading(true);
    try {
      const appended = await appendBook(accountRequest, QUEUE_COLLECTION_ID, itemId);
      notify(appended ? "已加入收听队列" : "收听队列中已有这本书", "success");
    } catch (e) {
      notify(describeError(e), "error");
    } finally {
      setLoading(false);
    }
  };
  return (
    <GlassButton onClick={add} loading={loading}>
      <ListMusic size={17} />
      加入队列
    </GlassButton>
  );
}
