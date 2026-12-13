import { Link } from "react-router";
import { entityTypes, type EntityKind } from "@/lib/catalog";
import "@/styles/catalog.css";

export function CatalogNav({ active = "catalog" }: { active?: "catalog" | EntityKind }) {
  return (
    <nav className="catalog-nav" aria-label="浏览书架">
      <Link to="/reader/catalog" aria-current={active === "catalog" ? "page" : undefined}>
        全部书目
      </Link>
      {entityTypes.map(({ kind, label }) => (
        <Link key={kind} to={"/reader/entities/" + kind} aria-current={active === kind ? "page" : undefined}>
          {label}
        </Link>
      ))}
    </nav>
  );
}
