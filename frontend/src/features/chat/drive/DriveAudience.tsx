import { useLayoutEffect, useRef, useState } from "react";
import { useTranslation } from "react-i18next";
import { Globe, Link, Search } from "lucide-react";
import { Input } from "@/components/ui/input";
import { GroupAvatar } from "@/components/GroupAvatar";
import { IdentityGlyph } from "@/components/identity";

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
  const visible = choices.filter((choice) => matches(choice, term));
  const counts = new Map<string, number>();
  for (const { label } of choices)
    counts.set(label, (counts.get(label) ?? 0) + 1);
  const access = choices.some(
    (c) => c.id.startsWith("public/") || c.id.startsWith("bearer/"),
  );
  const list = useRef<HTMLDivElement>(null);
  useLayoutEffect(() => {
    const pane = list.current;
    const row = pane?.querySelector("input:checked")?.closest("label");
    if (!pane || !row) return;
    const bounds = pane.getBoundingClientRect();
    const rect = row.getBoundingClientRect();
    if (rect.bottom > bounds.bottom)
      pane.scrollTop += rect.bottom - bounds.bottom;
    else if (rect.top < bounds.top) pane.scrollTop += rect.top - bounds.top;
  }, [value, query, choices]);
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
            if (selected && !matches(selected, next.trim().toLocaleLowerCase()))
              onChange("");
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
        className="max-h-[32dvh] overflow-y-auto overscroll-contain rounded-md border"
      >
        {visible.map(({ id, label }) => {
          const [kind, key] = id.split("/");
          return (
            <label
              key={id}
              className="flex cursor-pointer items-center gap-3 border-b px-3 py-2 text-sm last:border-0 hover:bg-accent has-[:checked]:bg-muted"
            >
              {kind === "account" ? (
                <IdentityGlyph seed={key} size={32} />
              ) : kind === "group" ? (
                <GroupAvatar channelId={key} size={32} />
              ) : (
                <span className="grid size-8 shrink-0 place-items-center rounded-lg bg-secondary text-primary">
                  {kind === "public" ? <Globe size={17} /> : <Link size={17} />}
                </span>
              )}
              <span className="min-w-0 flex-1 truncate" title={label}>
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
        {!visible.length && (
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
          {t(access ? "meshDrive.access" : "messageForwarding.recipients")} ·{" "}
          {selected.label}
          {(counts.get(selected.label) ?? 0) > 1 &&
            " · " + selected.id.slice(-6)}
        </p>
      )}
    </fieldset>
  );
}
