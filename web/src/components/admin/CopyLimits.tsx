import { useState } from "react";
import { ArrowRight } from "lucide-react";
import { GlassButton, GlassModal, GlassSelect } from "@/components/glass";
import { quotas } from "@/lib/rules";
import type { AccessGroup } from "@/lib/types";

type Limits = AccessGroup["limits"];

export function CopyLimits({
  sources,
  target,
  value,
  close,
  apply,
}: {
  sources: AccessGroup[];
  target: string;
  value: Limits;
  close: () => void;
  apply: (next: Limits) => void;
}) {
  const [id, select] = useState(sources[0]?.group_id);
  const source = sources.find((g) => g.group_id === id);
  const changes = source ? quotas.filter(({ field }) => source.limits[field] !== value[field]) : [];
  return (
    <GlassModal
      open
      title="从其他组复制限额"
      onClose={close}
      footer={
        <>
          <GlassButton variant="ghost" onClick={close}>
            取消
          </GlassButton>
          <GlassButton
            variant="tinted"
            disabled={!changes.length}
            onClick={() => {
              if (!source) return;
              // Only quota numbers travel. The destination keeps its own revision.
              const next = { ...value };
              for (const { field } of changes) next[field] = source.limits[field];
              apply(next);
              close();
            }}
          >
            填入草稿
          </GlassButton>
        </>
      }
    >
      <div className="space-y-4">
        <GlassSelect
          label="来源角色组"
          value={source?.group_id ?? ""}
          onChange={(e) => select(e.target.value)}
        >
          {!source && (
            <option disabled value="">
              请重新选择角色组
            </option>
          )}
          {sources.map((g) => (
            <option key={g.group_id} value={g.group_id}>
              {g.name}
            </option>
          ))}
        </GlassSelect>
        <p className="text-sm leading-6 text-[var(--ink-secondary)]">
          将已保存的限额填入「{target}」的草稿。核对并保存后生效，成员和书库权限保持不变。
        </p>
        {changes.length && source ? (
          <ul className="limit-changes">
            {changes.map(({ field, label, unit }) => (
              <li key={field}>
                <span>{label}</span>
                <span>
                  {value[field] || "未填"} <ArrowRight size={14} aria-hidden="true" />
                  <span className="sr-only">改为</span>
                  <strong>
                    {source.limits[field]} {unit}
                  </strong>
                </span>
              </li>
            ))}
          </ul>
        ) : (
          source && (
            <p role="status" className="text-sm">
              两组当前的限额相同。
            </p>
          )
        )}
      </div>
    </GlassModal>
  );
}
