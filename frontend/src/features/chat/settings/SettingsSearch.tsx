import { useId, useLayoutEffect, useRef, useState } from "react";
import { Search } from "lucide-react";
import { useTranslation } from "react-i18next";
import { isTauri } from "@tauri-apps/api/core";
import { Input } from "@/components/ui/input";
import { isMacOverlay, isTauri as hasDesktopHost } from "@/lib/platform";
import {
  SETTINGS_CATEGORIES,
  SETTINGS_CONTROLS,
  SETTINGS_SUBITEMS,
  appIconSurface,
  earlyAccessTargets,
  type SettingsCategory,
} from "./model";

type Match = {
  category: SettingsCategory;
  title: string;
  control?: string;
  destination?: string;
};
const normalize = (text: string) => text.normalize("NFKC").toLowerCase().trim();

function matches(query: string, label: (key: string) => string) {
  const results: Match[] = [];
  const needle = normalize(query);
  const terms = needle.split(/\s+/);
  const includes = (title: string) =>
    terms.every((term) => normalize(title).includes(term));
  for (const category of SETTINGS_CATEGORIES) {
    const name = label("settings.categories." + category);
    if (includes(name)) results.push({ category, title: name });
    for (const [control, key] of Object.entries(SETTINGS_CONTROLS[category])) {
      if (
        category === "permissions" &&
        !isMacOverlay() &&
        ![
          "permission-camera",
          "permission-microphone",
          "permission-notifications",
        ].includes(control)
      )
        continue;
      if (control === "setting-chat-translation" && !hasDesktopHost()) continue;
      if (
        (control === "setting-startup-verification" ||
          control.startsWith("setting-speech-")) &&
        !isMacOverlay()
      )
        continue;
      if (
        control === "setting-app-icon" &&
        !appIconSurface(isTauri(), navigator.userAgent)
      )
        continue;
      const match = [key, ...(SETTINGS_SUBITEMS[control] ?? [])].find((id) =>
        includes(
          id === "translation.relaySearch"
            ? "AI Translation " + label(id)
            : label(id),
        ),
      );
      // Keep technical aliases searchable without listing keywords in the menu.
      const title =
        match &&
        label(
          match === "translation.relaySearch" ? "translation.relay" : match,
        );
      if (!title || title === name) continue;
      // Keep the matching alias for sorting and show which feature it leads to.
      const feature = earlyAccessTargets.find(
        (target) => target.id === control,
      );
      const destination = feature ? label(feature.entry.title) : undefined;
      results.push({ category, title, control, destination });
    }
  }
  // An exact setting such as Language takes priority over Appearance & language.
  return results.sort(
    (a, b) =>
      Number(normalize(b.title) === needle) -
      Number(normalize(a.title) === needle),
  );
}

export function SettingsSearch({
  onSelect,
}: {
  onSelect: (category: SettingsCategory, control?: string) => void;
}) {
  const { t } = useTranslation();
  const [query, setQuery] = useState("");
  const [index, setIndex] = useState(0);
  const list = useRef<HTMLDivElement>(null);
  const id = useId();
  const open = !!query.trim();
  const items = open ? matches(query, (key) => t(key)) : [];
  const current = items[index];
  function change(value: string) {
    setQuery(value);
    setIndex(0);
  }
  function select(item: Match) {
    change("");
    onSelect(item.category, item.control);
  }
  useLayoutEffect(() => {
    list.current
      ?.querySelector('[aria-selected="true"]')
      ?.scrollIntoView({ block: "nearest" });
  }, [index, query]);
  return (
    <div className="min-w-0 w-60 max-w-[62%]">
      <div className="relative">
        <Search
          aria-hidden
          className="pointer-events-none absolute left-2.5 top-1/2 size-4 -translate-y-1/2 text-muted-foreground"
        />
        <Input
          role="combobox"
          aria-label={t("settings.search")}
          placeholder={t("settings.search")}
          autoComplete="off"
          spellCheck={false}
          aria-autocomplete="list"
          aria-expanded={open}
          aria-controls={open ? id : undefined}
          aria-activedescendant={current ? id + "-" + index : undefined}
          className="h-8 rounded-lg bg-muted/40 pl-8"
          value={query}
          maxLength={100}
          onChange={(event) => change(event.target.value)}
          onBlur={() => change("")}
          onKeyDown={(event) => {
            if (
              event.nativeEvent.isComposing ||
              event.nativeEvent.keyCode === 229 ||
              !open
            )
              return;
            if (event.key === "Escape") {
              event.preventDefault();
              change("");
              return;
            }
            if (event.key === "Enter" && current) {
              event.preventDefault();
              select(current);
            }
            if (
              (event.key === "ArrowDown" || event.key === "ArrowUp") &&
              items.length
            ) {
              event.preventDefault();
              setIndex(
                (index + (event.key === "ArrowDown" ? 1 : -1) + items.length) %
                  items.length,
              );
            }
          }}
        />
      </div>
      {open && (
        <div
          id={id}
          ref={list}
          role="listbox"
          aria-label={t("settings.search")}
          className="absolute right-0 top-full z-20 mt-1 max-h-[min(19rem,55dvh)] w-96 max-w-full overflow-y-auto overscroll-none rounded-lg border bg-popover p-1 text-popover-foreground shadow-lg"
          onMouseDown={(event) => event.preventDefault()}
        >
          {items.map((item, i) => (
            <div
              id={id + "-" + i}
              key={item.control ?? item.category}
              role="option"
              aria-selected={i === index}
              onClick={() => select(item)}
              className="flex cursor-default flex-wrap items-center justify-between gap-x-3 rounded-md px-3 py-2 text-[13px] hover:bg-muted aria-selected:bg-accent aria-selected:text-accent-foreground"
            >
              <span>
                {item.destination && item.destination !== item.title
                  ? item.destination + " · " + item.title
                  : item.title}
              </span>
              {item.control && (
                <span className="text-xs text-muted-foreground">
                  {t("settings.categories." + item.category)}
                </span>
              )}
            </div>
          ))}
          {!items.length && (
            <div
              role="option"
              aria-selected={false}
              aria-disabled
              className="p-3 text-[13px] text-muted-foreground"
            >
              {t("settings.noMatches")}
            </div>
          )}
        </div>
      )}
    </div>
  );
}
