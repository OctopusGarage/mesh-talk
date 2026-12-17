import { TranslationDefaults } from "../ConversationTranslation";
import { flushSync } from "react-dom";
import { useState, useRef } from "react";
import { Palette, Languages } from "lucide-react";
import { useTranslation } from "react-i18next";
import { ThemePicker } from "../ThemePicker";
import {
  AppearanceMarketplace,
  type AppearanceMarketCategory,
} from "./AppearanceMarketplace";
import { AppIconSettings, AppIconMarketplacePanel } from "./AppIconSettings";
import { useAppIconSettings } from "./useAppIconSettings";
import {
  LANGUAGE_LABELS,
  resolveLanguage,
  setLanguage,
  SUPPORTED_LANGUAGES,
  type Language,
} from "@/lib/i18n";
import { SettingsRow, SELECT_CLASS } from "./primitives";
import { ChatLayoutSettings } from "./ChatLayoutSettings";
import type { SettingsController } from "./useSettingsController";

export function AppearanceSettings({
  controller,
}: {
  controller: SettingsController;
}) {
  const { t, i18n } = useTranslation();
  const icons = useAppIconSettings();
  const [category, setCategory] = useState<AppearanceMarketCategory | null>(
    null,
  );
  const marketplace = useRef<HTMLDivElement>(null);
  const openMarketplace = (category: AppearanceMarketCategory) => {
    // Measure after the selected catalog expands. Only the settings pane should scroll.
    flushSync(() => setCategory(category));
    const section = marketplace.current;
    const panel = section?.closest<HTMLElement>("#settings-category-panel");
    section?.querySelector("button")?.focus({ preventScroll: true });
    if (panel && section) {
      panel.scrollTop +=
        section.getBoundingClientRect().top - panel.getBoundingClientRect().top;
    }
  };
  return (
    <>
      <SettingsRow
        id="setting-language"
        icon={<Languages className="h-4 w-4" />}
        title={t("settings.language")}
        desc={t("settings.languageDesc")}
        control={
          <select
            id="setting-language"
            data-testid="settings-language-select"
            value={resolveLanguage(i18n.language) ?? "en"}
            onChange={(e) => setLanguage(e.target.value as Language)}
            className={SELECT_CLASS}
          >
            {SUPPORTED_LANGUAGES.map((language) => (
              <option key={language} value={language} lang={language}>
                {LANGUAGE_LABELS[language]}
              </option>
            ))}
          </select>
        }
      />
      <TranslationDefaults />
      <div id="setting-theme" tabIndex={-1} className="pt-2">
        <div className="flex flex-wrap items-center justify-between gap-2">
          <h3 className="flex items-center gap-2 text-sm font-medium">
            <Palette className="h-4 w-4 text-muted-foreground" />
            {t("packs.marketThemes")}
          </h3>
          <button
            type="button"
            className="min-h-8 text-xs font-medium text-primary hover:underline"
            onClick={() => openMarketplace("theme")}
          >
            {t("packs.browseThemes")}
          </button>
        </div>
        <p className="mb-3 mt-1 text-xs text-muted-foreground">
          {t("settings.themeDesc")}
        </p>
        <ThemePicker />
      </div>
      <AppIconSettings
        controller={icons}
        onBrowse={() => openMarketplace("app-icon")}
      />
      {controller.settings && (
        <ChatLayoutSettings
          settings={controller.settings}
          update={controller.update}
        />
      )}
      <div ref={marketplace}>
        <AppearanceMarketplace
          category={category}
          onCategoryChange={setCategory}
          iconMarketplace={
            icons.surface ? (
              <AppIconMarketplacePanel controller={icons} />
            ) : undefined
          }
        />
      </div>
    </>
  );
}
