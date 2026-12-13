import { GlassSwitch, GlassTabs, GlassTextarea } from "@/components/glass";
import type { EmailFilter } from "@/lib/types";

interface Props {
  filter: EmailFilter;
  onChange: (value: EmailFilter) => void;
  error: string;
}

export function EmailFilterFields({ filter, onChange, error }: Props) {
  return (
    <div className="mt-4 space-y-3 border-t border-[var(--glass-border-subtle)] pt-4">
      <GlassSwitch
        label="用户邮箱限制"
        description="适用于注册、绑定和更换邮箱。已绑定的邮箱不受影响。"
        checked={filter.enabled}
        onChange={(enabled) => onChange({ ...filter, enabled })}
      />
      {(filter.enabled || error) && (
        <div className="grid min-w-0 grid-cols-1 gap-3 sm:pl-[60px]">
          <div className="flex flex-wrap items-center gap-x-3 gap-y-2">
            <GlassTabs<EmailFilter["mode"]>
              ariaLabel="邮箱限制方式"
              size="sm"
              items={[
                { value: "allowlist", label: "白名单" },
                { value: "blocklist", label: "黑名单" },
              ]}
              value={filter.mode}
              onChange={(mode) => onChange({ ...filter, mode })}
            />
            <p className="text-xs leading-relaxed text-[var(--ink-secondary)]">
              {filter.mode === "allowlist"
                ? "只允许匹配任一关键词的邮箱。"
                : "禁止使用匹配任一关键词的邮箱。"}
            </p>
          </div>
          <GlassTextarea
            label="限制关键词"
            hint="用逗号或换行分隔，不区分大小写。以 @ 开头时匹配完整域名，其他关键词按包含匹配。"
            placeholder={"@gmail.com\n@outlook.com\n123123@"}
            autoCapitalize="none"
            autoCorrect="off"
            spellCheck={false}
            rows={3}
            required={filter.enabled}
            aria-invalid={!!error}
            value={filter.keywords}
            onChange={(event) => onChange({ ...filter, keywords: event.target.value })}
          />
          {error && (
            <p role="alert" className="text-xs text-[var(--danger)]">
              {error}
            </p>
          )}
        </div>
      )}
    </div>
  );
}
