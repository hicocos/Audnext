import { ListChecks, Smartphone } from "lucide-react";
import { GlassInput } from "@/components/glass";
import { quotas } from "@/lib/rules";
import type { AccessGroup } from "@/lib/types";

const sections = [
  { title: "设备与收听", Icon: Smartphone, fields: quotas.slice(0, 4) },
  { title: "任务与同步", Icon: ListChecks, fields: quotas.slice(4) },
];

type Limits = AccessGroup["limits"];

export function GroupLimitFields({
  value,
  original,
  disabled,
  update,
}: {
  value: Limits;
  original: Limits;
  disabled: boolean;
  update: (next: Limits) => void;
}) {
  return (
    <>
      {sections.map(({ title, Icon, fields }) => (
        <fieldset key={title} disabled={disabled} className="limit-section">
          <legend>
            <Icon size={16} />
            {title}
          </legend>
          <div className="limit-grid">
            {fields.map(({ field, label, min, max, unit }) => {
              const changed = original[field] !== value[field];
              const invalid =
                !!changed && (!Number.isInteger(value[field]) || value[field] < min || value[field] > max);
              return (
                <GlassInput
                  key={field}
                  type="number"
                  id={"limit-" + field}
                  inputMode="numeric"
                  label={label}
                  min={min}
                  max={max}
                  required
                  data-changed={changed || undefined}
                  aria-invalid={invalid || undefined}
                  value={value[field] || ""}
                  onChange={(event) => update({ ...value, [field]: Number(event.target.value) })}
                  hint={
                    invalid
                      ? "请输入 " + min + "–" + max + " 的整数"
                      : changed
                        ? "原值 " + original[field] + " " + unit
                        : min + "–" + max + " " + unit
                  }
                />
              );
            })}
          </div>
        </fieldset>
      ))}
    </>
  );
}
