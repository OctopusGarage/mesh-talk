import { AppSelect } from "@/components/ui/app-select";
import { ChevronDown, Store } from "lucide-react";
import { useState, type ReactNode } from "react";
import { useTranslation } from "react-i18next";
import {
  MarketplaceDrafts,
  MarketplaceSourceFilter,
  type SourceDraft,
} from "@/components/usePackMarketplaces";
import { PackManager } from "@/components/PackManager";
import { SELECT_CLASS } from "./primitives";

const categories = [
  ["theme", "packs.marketThemes"],
  ["app-icon", "settings.appIcon"],
  ["avatar", "packs.marketAvatars"],
  ["sticker", "composer.stickers"],
] as const;

export type AppearanceMarketCategory = (typeof categories)[number][0];

function BrowserSession({ children }: { children: ReactNode }) {
  const filter = useState("");

  return (
    <MarketplaceSourceFilter.Provider value={filter}>
      {children}
    </MarketplaceSourceFilter.Provider>
  );
}

export function AppearanceMarketplace({
  category,
  onCategoryChange,
  iconMarketplace,
}: {
  category: AppearanceMarketCategory | null;
  onCategoryChange: (category: AppearanceMarketCategory | null) => void;
  iconMarketplace: ReactNode;
}) {
  const { t } = useTranslation();
  const [avatarKind, setAvatarKind] = useState<"personal" | "group">(
    "personal",
  );
  const open = category !== null;
  const [drafts] = useState(() => new Map<string, SourceDraft>());
  return (
    <section
      id="appearance-marketplace"
      aria-label={t("packs.marketplace")}
      className="border-t pt-2"
    >
      <button
        type="button"
        data-testid="appearance-marketplace-toggle"
        aria-expanded={open}
        aria-controls="appearance-marketplace-content"
        className="flex min-h-11 w-full items-center gap-3 rounded-md py-2 text-left text-sm font-medium hover:text-primary focus-visible:outline-2 focus-visible:outline-ring"
        onClick={() => onCategoryChange(open ? null : "theme")}
      >
        <Store
          aria-hidden="true"
          className="size-4 shrink-0 text-muted-foreground"
        />
        {t("packs.browseMarket")}
        <ChevronDown
          aria-hidden="true"
          className={open ? "ml-auto size-4 rotate-180" : "ml-auto size-4"}
        />
      </button>
      <div id="appearance-marketplace-content" hidden={!open}>
        <MarketplaceDrafts.Provider value={drafts}>
          {category && (
            <BrowserSession>
              <div className="space-y-4 py-2">
                <div
                  role="group"
                  aria-label={t("packs.marketCategory")}
                  className="flex flex-wrap items-center gap-1"
                >
                  {categories
                    .filter(
                      ([key]) => key !== "app-icon" || iconMarketplace != null,
                    )
                    .map(([key, label]) => (
                      <button
                        type="button"
                        key={key}
                        aria-pressed={key === category}
                        className="min-h-9 rounded-md px-3 text-sm text-muted-foreground hover:bg-muted focus-visible:outline-2 focus-visible:outline-ring aria-pressed:bg-secondary aria-pressed:font-medium aria-pressed:text-secondary-foreground"
                        onClick={() => onCategoryChange(key)}
                      >
                        {t(label)}
                      </button>
                    ))}
                </div>
                {category === "avatar" && (
                  <AppSelect
                    className={SELECT_CLASS}
                    aria-label={t("packs.marketAvatars")}
                    value={avatarKind}
                    onChange={(event) =>
                      setAvatarKind(
                        event.target.value === "group" ? "group" : "personal",
                      )
                    }
                  >
                    <option value="personal">
                      {t("packs.marketPersonalAvatars")}
                    </option>
                    <option value="group">
                      {t("packs.marketGroupAvatars")}
                    </option>
                  </AppSelect>
                )}
                {category === "app-icon" ? (
                  iconMarketplace
                ) : (
                  <PackManager
                    key={category === "avatar" ? avatarKind : category}
                    kind={category}
                    category={category === "avatar" ? avatarKind : undefined}
                  />
                )}
              </div>
            </BrowserSession>
          )}
        </MarketplaceDrafts.Provider>
      </div>
    </section>
  );
}
