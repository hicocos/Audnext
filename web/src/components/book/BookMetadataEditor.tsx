import { randomUUID } from "@/lib/browser";
import { useState } from "react";
import { Save } from "lucide-react";
import { useApp } from "@/contexts/AppContext";
import { useToast } from "@/contexts/ToastContext";
import { describeError } from "@/lib/api";
import type { BookDetail } from "@/lib/types";
import { GlassButton, GlassInput, GlassModal, GlassTextarea } from "@/components/glass";

import { descriptionHint, parseValues, validateMetadata } from "@/lib/metadata";
import { UUID_RE } from "@/lib/format";

export function BookMetadataEditor({
  book,
  onSaved,
  onClose,
}: {
  book: BookDetail;
  onSaved: () => void;
  onClose: () => void;
}) {
  const { accountRequest } = useApp();
  const { notify } = useToast();

  const [title, setTitle] = useState(book.title);
  const [description, setDescription] = useState(book.description ?? "");
  const [aliases, setAliases] = useState(book.aliases.join("\n"));
  const [tags, setTags] = useState(book.tags.join("\n"));
  const [workId, setWorkId] = useState(book.work_id);
  const [authors, setAuthors] = useState(book.authors.map((e) => e.name).join("\n"));
  const [narrators, setNarrators] = useState(book.narrators.map((e) => e.name).join("\n"));
  const [series, setSeries] = useState(book.series.map((e) => e.name).join("\n"));
  const [volumes, setVolumes] = useState<Record<string, string>>(() =>
    Object.fromEntries(book.series.map((s) => [s.id, s.volume != null ? String(s.volume) : ""])),
  );
  const [saving, setSaving] = useState(false);

  const handleSubmit = async (event: React.FormEvent) => {
    event.preventDefault();
    const fields: Record<string, unknown> = {};
    if (title !== book.title) fields.title = title;
    if (description !== (book.description ?? "")) fields.description = description || null;
    if (workId !== book.work_id) fields.work_id = workId.trim() || null;

    const listChecks: [string, string[], string][] = [
      ["aliases", book.aliases, aliases],
      ["tags", book.tags, tags],
      ["author_names", book.authors.map((e) => e.name), authors],
      ["narrator_names", book.narrators.map((e) => e.name), narrators],
      ["series_names", book.series.map((e) => e.name), series],
    ];
    for (const [key, prev, raw] of listChecks) {
      const next = parseValues(raw);
      if (JSON.stringify(prev) !== JSON.stringify(next)) fields[key] = next;
    }

    const editedVolumes: Record<string, number | null> = {};
    for (const s of book.series) {
      const raw = volumes[s.id] ?? "";
      const next = raw ? Number(raw) : null;
      if ((s.volume ?? null) !== next) editedVolumes[s.id] = next;
    }
    if (Object.keys(editedVolumes).length > 0) fields.series_volumes = editedVolumes;

    if (Object.keys(fields).length === 0) {
      notify("没有需要保存的修改", "info");
      return;
    }

    const problem = validateMetadata(fields);
    if (problem || (fields.work_id && !UUID_RE.test(String(fields.work_id)))) {
      notify(problem || "请填写有效的作品 ID，或清空以拆为独立作品", "error");
      return;
    }
    if (
      "series_names" in fields &&
      Object.keys(editedVolumes).some(
        (id) => !parseValues(series).includes(book.series.find((s) => s.id === id)?.name || ""),
      )
    ) {
      notify("请先保存系列名称，再设置新系列的卷序", "error");
      return;
    }
    setSaving(true);
    try {
      await accountRequest(
        `/items/${book.item_id}/metadata`,
        "PATCH",
        { expected_revision: book.revision, fields },
        randomUUID(),
      );
      notify("人工元数据已保存", "success");
      onSaved();
    } catch (error) {
      notify(describeError(error), "error");
    } finally {
      setSaving(false);
    }
  };

  return (
    <GlassModal
      open
      size="lg"
      title="编辑书目元数据"
      onClose={() => {
        if (!saving) onClose();
      }}
    >
      <form onSubmit={handleSubmit} className="space-y-4">
        <div className="grid grid-cols-1 sm:grid-cols-2 gap-3.5">
          <GlassInput
            label="书名"
            required
            maxLength={512}
            value={title}
            onChange={(e) => setTitle(e.target.value)}
          />
          <GlassInput
            label="作品 ID（清空可拆为独立作品）"
            maxLength={36}
            value={workId}
            onChange={(e) => setWorkId(e.target.value)}
          />
        </div>
        <GlassTextarea
          label="简介"
          hint={descriptionHint}
          maxLength={8192}
          value={description}
          onChange={(e) => setDescription(e.target.value)}
        />
        <div className="grid grid-cols-1 sm:grid-cols-3 gap-3.5">
          <GlassTextarea
            label="作者（每行一个）"
            value={authors}
            onChange={(e) => setAuthors(e.target.value)}
          />
          <GlassTextarea
            label="演播者（每行一个）"
            value={narrators}
            onChange={(e) => setNarrators(e.target.value)}
          />
          <GlassTextarea
            label="系列（每行一个）"
            value={series}
            onChange={(e) => setSeries(e.target.value)}
          />
        </div>
        <div className="grid grid-cols-1 sm:grid-cols-2 gap-3.5">
          <GlassTextarea
            label="别名（每行一个）"
            value={aliases}
            onChange={(e) => setAliases(e.target.value)}
          />
          <GlassTextarea label="标签（每行一个）" value={tags} onChange={(e) => setTags(e.target.value)} />
        </div>
        {book.series.length > 0 && (
          <div className="grid grid-cols-1 sm:grid-cols-3 gap-3">
            {book.series.map((s) => (
              <GlassInput
                key={s.id}
                label={`《${s.name}》卷序`}
                type="number"
                min={1}
                max={1000000}
                value={volumes[s.id] ?? ""}
                onChange={(e) => setVolumes((prev) => ({ ...prev, [s.id]: e.target.value }))}
              />
            ))}
          </div>
        )}
        <div className="flex justify-end">
          <GlassButton type="submit" variant="tinted" loading={saving}>
            <Save className="h-4 w-4" />
            保存人工元数据
          </GlassButton>
        </div>
      </form>
    </GlassModal>
  );
}
