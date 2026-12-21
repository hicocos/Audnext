import { Flag, ListPlus, Pencil, Scissors, Settings2, Share2 } from "lucide-react";
import { playbackBlock } from "@/lib/books";
import { ChapterSkipControls } from "@/components/player/ChapterSkipControls";
import { useApp } from "@/contexts/AppContext";
import { useToast } from "@/contexts/ToastContext";
import { bookLink } from "@/lib/position";
import type { BookDetail } from "@/lib/types";
import { GlassButton, GlassModal } from "@/components/glass";
import { AddToQueue, CollectionPicker } from "./CollectionPicker";
import { BookMetadataEditor } from "./BookMetadataEditor";
import { DownloadDialog } from "./DownloadDialog";

export type BookSheet = "more" | "list" | "edit" | "download" | "skip";

interface Props {
  book: BookDetail;
  sheet: BookSheet;
  setSheet: (sheet?: BookSheet) => void;
  downloadVersion?: string;
  reload: () => void;
  onManage: () => void;
}

export function BookMore({ book, sheet, setSheet, downloadVersion, reload, onManage }: Props) {
  const { openFeedback, site } = useApp();
  const canSkip = !playbackBlock(book, site);
  const { notify } = useToast();
  const close = () => setSheet();
  const canShare = typeof navigator.share === "function" && window.matchMedia("(pointer: coarse)").matches;
  async function share() {
    try {
      await navigator.share({ title: book.title, url: bookLink(window.location, book.item_id) });
    } catch (error) {
      if (!(error instanceof DOMException && error.name === "AbortError")) notify("暂时无法分享", "error");
    }
  }
  if (sheet === "download" && downloadVersion)
    return (
      <DownloadDialog itemId={book.item_id} version={downloadVersion} title={book.title} onClose={close} />
    );
  if (sheet === "list") return <CollectionPicker book={book} onClose={close} />;
  if (sheet === "skip" && canSkip)
    return (
      <GlassModal open size="sm" title="跳过片头片尾" onClose={close}>
        <ChapterSkipControls itemId={book.item_id} title={book.title} close={close} />
      </GlassModal>
    );
  if (sheet === "edit" && book.permissions.edit)
    return (
      <BookMetadataEditor
        key={book.revision}
        book={book}
        onClose={close}
        onSaved={() => {
          close();
          reload();
        }}
      />
    );
  return (
    <GlassModal open size="sm" title="更多操作" subtitle={book.title} onClose={close}>
      <div className="book-more">
        {!!book.timeline?.tracks?.length && (
          <>
            <GlassButton variant="ghost" onClick={() => setSheet("list")}>
              <ListPlus size={19} />
              加入书单
            </GlassButton>
            <AddToQueue itemId={book.item_id} />
            {canSkip && (
              <GlassButton variant="ghost" onClick={() => setSheet("skip")}>
                <Scissors size={19} />
                跳过片头片尾
              </GlassButton>
            )}
          </>
        )}
        {canShare && (
          <GlassButton variant="ghost" onClick={share}>
            <Share2 size={18} />
            分享
          </GlassButton>
        )}
        <GlassButton
          variant="ghost"
          onClick={() => {
            close();
            openFeedback({
              source: "detail",
              item_id: book.item_id,
              media_version_id: book.media_version_id || undefined,
              title: book.title,
            });
          }}
        >
          <Flag size={18} />
          反馈
        </GlassButton>
        {book.permissions.edit && (
          <GlassButton variant="ghost" onClick={() => setSheet("edit")}>
            <Pencil size={18} />
            编辑书目元数据
          </GlassButton>
        )}
        {(book.permissions.edit || book.permissions.publish) && (
          <GlassButton
            variant="ghost"
            aria-haspopup="dialog"
            onClick={() => {
              close();
              onManage();
            }}
          >
            <Settings2 size={19} />
            管理此书目
          </GlassButton>
        )}
      </div>
    </GlassModal>
  );
}
