import { Link } from "react-router";
import { personTypes, type EntityKind } from "@/lib/catalog";
import "@/styles/catalog.css";

export function CatalogNav({ active = "catalog" }: { active?: "catalog" | EntityKind }) {
  return (
    <nav className="catalog-nav" aria-label="浏览书架">
      <Link to="/reader/catalog" aria-current={active === "catalog" ? "page" : undefined}>
        全部书目
      </Link>
      {personTypes.map(({ kind, label }) => (
        <Link key={kind} to={"/reader/entities/" + kind} aria-current={active === kind ? "page" : undefined}>
          {label}
        </Link>
      ))}
    </nav>
  );
}
