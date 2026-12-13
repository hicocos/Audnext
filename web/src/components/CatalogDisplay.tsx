import { Menu } from "@base-ui/react/menu";
import { ArrowDownWideNarrow, Check, Columns3, LayoutGrid, List } from "lucide-react";
import { MenuPanel } from "./layout/AccountMenu";
import { sorts, type Sort } from "@/lib/catalog";
import type { Layout } from "@/lib/wall";

const modes = {
  grid: { label: "封面视图", Icon: LayoutGrid },
  list: { label: "列表视图", Icon: List },
  wall: { label: "封面墙", Icon: Columns3 },
} as const;
const layouts = Object.keys(modes) as Layout[];

interface Props {
  sort: Sort;
  options: Sort[];
  setSort: (sort: Sort) => void;
  layout: Layout;
  setLayout: (layout: Layout) => void;
  count: string;
}

export function CatalogDisplay({ sort, options, setSort, layout, setLayout, count }: Props) {
  const Current = modes[layout].Icon;
  return (
    <div className="catalog-display">
      {options.length > 1 && (
        <div className="results-order">
          <span className="result-count">{count}</span>
          <Menu.Root modal={false}>
            <Menu.Trigger className="catalog-sort" aria-label={"排序方式，按" + sorts[sort] + "排序"}>
              <ArrowDownWideNarrow size={16} />
              {sorts[sort]}
            </Menu.Trigger>
            <MenuPanel label="排序方式" className="view-menu">
              <Menu.RadioGroup value={sort} onValueChange={setSort}>
                {options.map((key) => (
                  <Menu.RadioItem closeOnClick key={key} value={key}>
                    按{sorts[key]}排序
                    <Menu.RadioItemIndicator className="ml-auto">
                      <Check size={16} />
                    </Menu.RadioItemIndicator>
                  </Menu.RadioItem>
                ))}
              </Menu.RadioGroup>
            </MenuPanel>
          </Menu.Root>
        </div>
      )}
      <div role="group" aria-label="书目布局" className="layout-switcher">
        {layouts.map((key) => {
          const { Icon, label } = modes[key];
          return (
            <button
              type="button"
              className="layout-option"
              key={key}
              aria-pressed={layout === key}
              aria-label={label}
              title={label}
              onClick={() => setLayout(key)}
            >
              <Icon size={17} />
            </button>
          );
        })}
        <Menu.Root modal={false}>
          <Menu.Trigger className="layout-picker" aria-label={"切换布局，当前" + modes[layout].label}>
            <Current size={18} />
          </Menu.Trigger>
          <MenuPanel label="书目布局" className="view-menu">
            <Menu.RadioGroup value={layout} onValueChange={setLayout}>
              {layouts.map((key) => {
                const { Icon, label } = modes[key];
                return (
                  <Menu.RadioItem closeOnClick key={key} value={key}>
                    <Icon size={17} />
                    {label}
                    <Menu.RadioItemIndicator className="ml-auto">
                      <Check size={16} />
                    </Menu.RadioItemIndicator>
                  </Menu.RadioItem>
                );
              })}
            </Menu.RadioGroup>
          </MenuPanel>
        </Menu.Root>
      </div>
    </div>
  );
}
