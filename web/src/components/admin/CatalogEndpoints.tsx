import { CopyButton } from "@/components/glass";
import type { PluginPackage } from "@/lib/types";

export function CatalogEndpoints({ plugin }: { plugin: PluginPackage }) {
  return (
    <ul className="space-y-2">
      {plugin.endpoints.map((ep) => (
        <li key={ep.name} className="rounded-xl glass-surface-subtle p-3 text-xs space-y-0.5">
          <div className="flex flex-wrap gap-2 items-center justify-between">
            <code className="font-mono text-[var(--accent)]">
              /extensions/{plugin.id}/{ep.name}
            </code>
            <CopyButton
              size="sm"
              variant="ghost"
              value={location.origin + "/extensions/" + plugin.id + "/" + ep.name}
            >
              复制地址
            </CopyButton>
          </div>
          <p className="text-[var(--ink-muted)]">
            单次上限 {ep.limit} 条 · 返回字段 {ep.fields.map((f) => f.name).join("、")}
          </p>
        </li>
      ))}
    </ul>
  );
}
