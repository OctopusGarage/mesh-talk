import { useLayoutEffect, useRef, useState } from "react";
import { useTranslation } from "react-i18next";
import { Search } from "lucide-react";
import { Input } from "@/components/ui/input";
import { DriveAvatar } from "./DriveAvatar";

export function DriveAudience({
  choices,
  value,
  onChange,
  query: controlledQuery,
  onQuery,
}: {
  choices: { id: string; label: string }[];
  query?: string;
  onQuery?: (query: string) => void;
  value: string;
  onChange: (id: string) => void;
}) {
  const { t } = useTranslation();
  const [localQuery, updateQuery] = useState("");
  const query = controlledQuery ?? localQuery;
  function setQuery(next: string) {
    if (controlledQuery === undefined) updateQuery(next);
    onQuery?.(next);
  }
  const term = query.trim().toLocaleLowerCase();
  const matches = ({ label, id }: (typeof choices)[number], search: string) =>
    label.toLocaleLowerCase().includes(search) ||
    id.split("/")[1]?.toLocaleLowerCase().includes(search);
  const visible = choices.filter(
    (choice) => choice.id === value || matches(choice, term),
  );
  if (
    term &&
    value &&
    !choices.some((c) => c.id === value && matches(c, term))
  ) {
    const selected = visible.findIndex((choice) => choice.id === value);
    if (selected > 0) visible.unshift(...visible.splice(selected, 1));
  }
  const counts = new Map<string, number>();
  for (const { label } of choices)
    counts.set(label, (counts.get(label) ?? 0) + 1);
  const access = choices.some(
    (c) => c.id.startsWith("public/") || c.id.startsWith("bearer/"),
  );
  const list = useRef<HTMLDivElement>(null);
  const lastChoice = useRef({ value, query });
  const position = useRef(0);
  useLayoutEffect(() => {
    if (list.current) list.current.scrollTop = position.current;
  }, []);
  useLayoutEffect(() => {
    if (
      lastChoice.current.value === value &&
      lastChoice.current.query === query
    )
      return;
    lastChoice.current = { value, query };
    const pane = list.current;
    const row = pane?.querySelector("input:checked")?.closest("label");
    if (!pane || !row) return;
    const bounds = pane.getBoundingClientRect();
    const rect = row.getBoundingClientRect();
    if (rect.bottom > bounds.bottom)
      pane.scrollTop += rect.bottom - bounds.bottom;
    else if (rect.top < bounds.top) pane.scrollTop += rect.top - bounds.top;
  }, [value, query]);
  const selected = choices.find((choice) => choice.id === value);
  return (
    <fieldset className="grid w-full min-w-0 gap-2">
      <legend className="sr-only">{t("meshDrive.choose")}</legend>
      <div className="relative">
        <Search
          aria-hidden
          className="pointer-events-none absolute left-3 top-2.5 size-4 text-muted-foreground"
        />
        <Input
          data-workspace-row="drive-recipient-search"
          type="search"
          autoFocus
          className="pl-9"
          aria-label={t(
            access ? "meshDrive.audienceSearch" : "messageForwarding.search",
          )}
          placeholder={t(
            access ? "meshDrive.audienceSearch" : "messageForwarding.search",
          )}
          value={query}
          onChange={(e) => {
            const next = e.target.value;
            setQuery(next);
            if (list.current) list.current.scrollTop = position.current = 0;
          }}
          onKeyDown={(e) => {
            if (e.nativeEvent.isComposing || e.nativeEvent.keyCode === 229)
              return;
            if (e.key === "Escape" && query) {
              e.preventDefault();
              e.stopPropagation();
              setQuery("");
              return;
            }
            if (e.key === "Enter") e.preventDefault();
          }}
        />
      </div>
      <div
        ref={list}
        onScroll={(event) => {
          position.current = event.currentTarget.scrollTop;
        }}
        className="max-h-[32dvh] overflow-y-auto overscroll-contain rounded-md border"
      >
        {visible.map(({ id, label }) => {
          const [kind, key] = id.split("/");
          return (
            <label
              key={id}
              className="flex cursor-pointer items-center gap-3 border-b px-3 py-2 text-sm last:border-0 hover:bg-accent has-[:checked]:bg-muted"
            >
              {!matches({ id, label }, term) && <span aria-hidden>✓</span>}
              <DriveAvatar
                kind={
                  kind === "public" || kind === "bearer" || kind === "group"
                    ? kind
                    : "account"
                }
                id={key}
                size={32}
              />
              <span
                className="min-w-0 flex-1 [overflow-wrap:anywhere]"
                title={label}
              >
                {label}
              </span>
              {(counts.get(label) ?? 0) > 1 && (
                <small className="text-muted-foreground">{key.slice(-6)}</small>
              )}
              <input
                data-workspace-row={"drive-recipient:" + id}
                type="radio"
                className="accent-primary"
                name="drive-audience"
                aria-label={
                  (counts.get(label) ?? 0) > 1
                    ? label + " · " + key.slice(-6)
                    : label
                }
                value={id}
                checked={value === id}
                onChange={() => onChange(id)}
              />
            </label>
          );
        })}
        {!visible.some((choice) => matches(choice, term)) && (
          <p
            role="status"
            className="p-4 text-center text-sm text-muted-foreground"
          >
            {t(
              access
                ? "meshDrive.audienceEmpty"
                : "messageForwarding.noRecipients",
            )}
          </p>
        )}
      </div>
      {selected && (
        <p role="status" className="break-words text-sm font-medium">
          {t(access ? "meshDrive.proposed" : "messageForwarding.recipients")} ·{" "}
          {selected.label}
          {(counts.get(selected.label) ?? 0) > 1 &&
            " · " + selected.id.slice(-6)}
        </p>
      )}
    </fieldset>
  );
}
