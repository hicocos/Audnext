import { useState } from "react";
import { useApp } from "@/contexts/AppContext";
import { useAccountData } from "@/hooks/useAccountData";
import type { OpItem } from "@/lib/types";
import { CatalogInspector } from "@/components/admin/CatalogInspector";
import { JobInspector } from "@/components/admin/JobInspector";
import { GlassModal } from "@/components/glass";
import { LoadError } from "@/components/ReaderState";

interface Props {
  itemId: string;
  onClose: () => void;
  onChange: (publication?: string) => void;
}

export default function BookManager({ itemId, onClose, onChange }: Props) {
  const { libraries } = useApp();
  const {
    data: item,
    error,
    reload,
    loading,
  } = useAccountData<OpItem>("/operations/items/" + itemId + "?include_audio=true");
  const [jobId, setJobId] = useState<string>();
  function refresh(publication?: string) {
    reload();
    onChange(publication);
  }

  if (!item)
    return (
      <GlassModal open title="管理此书目" onClose={onClose}>
        {error ? <LoadError message={error} retry={reload} /> : <p role="status">正在加载书目…</p>}
      </GlassModal>
    );

  return (
    <>
      <CatalogInspector
        compact
        book={item}
        library={libraries.find((lib) => lib.library_id === item.library_id)?.name || "书库"}
        close={onClose}
        refresh={refresh}
        refreshing={loading}
        refreshError={error}
        onJob={setJobId}
      />
      {jobId && (
        <JobInspector
          key={jobId}
          id={jobId}
          libraries={libraries}
          onJob={setJobId}
          showCatalogLink={false}
          close={() => {
            setJobId(undefined);
            refresh();
          }}
        />
      )}
    </>
  );
}
