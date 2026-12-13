import { SearchExplorer } from "@/components/SearchExplorer";
import { CatalogPage } from "./CatalogPage";

// Keep autocomplete out of the shelf, and load it in parallel with search results.
export function SearchPage() {
  return <CatalogPage explorer={SearchExplorer} />;
}
