import { useState } from "react";
import { ChevronDown, ChevronUp } from "lucide-react";
import { useTranslation } from "react-i18next";
import { Button } from "@/components/ui/button";

const labels = new Map([
  ["Before you update", "about.updates.notes.before"],
  ["What's new", "about.updates.notes.new"],
  ["Improvements", "about.updates.notes.improved"],
  ["Fixes", "about.updates.notes.fixed"],
  ["Known issues", "about.updates.notes.issues"],
]);

// Native code supplies bounded text. Only headings and list prefixes have meaning.
function sections(notes: string, expanded: boolean) {
  let ordinary = 0;
  const groups: { title: string; important: boolean; items: string[] }[] = [];
  let title = "";
  for (const line of notes.split("\n")) {
    if (line.startsWith("### ")) {
      title = line.slice(4).trim();
      continue;
    }
    const item = line.replace(/^[-*] /, "").trim();
    if (!item) continue;
    const important = title === "Before you update" || title === "Known issues";
    if (!important) ordinary++;
    if (!important && !expanded && ordinary > 3) continue;
    const last = groups[groups.length - 1];
    if (last?.title === title) last.items.push(item);
    else groups.push({ title, important, items: [item] });
  }
  return { groups, expandable: ordinary > 3 };
}

export function UpdateNotes({ notes }: { notes: string }) {
  const { t } = useTranslation();
  const [expanded, setExpanded] = useState(false);
  const { groups, expandable } = sections(notes, expanded);
  if (!groups.length) return null;
  return (
    <div
      data-testid="update-notes"
      className="space-y-2 rounded-lg bg-muted/50 px-3 py-2.5 text-xs leading-relaxed [overflow-wrap:anywhere]"
    >
      {groups.map(({ title, important, items }, index) => {
        const label = labels.get(title);
        return (
          <section
            key={index}
            className={
              important ? "border-s-2 border-amber-500 ps-2" : undefined
            }
          >
            <h4 className="mb-1 font-semibold">
              {label ? t(label) : title || t("about.updates.notes.new")}
            </h4>
            <ul className="list-disc space-y-1 ps-4 marker:text-muted-foreground">
              {items.map((item, i) => (
                <li key={i}>{item}</li>
              ))}
            </ul>
          </section>
        );
      })}
      {expandable && (
        <Button
          type="button"
          variant="link"
          size="sm"
          className="h-auto p-0 text-xs"
          aria-expanded={expanded}
          onClick={() => setExpanded(!expanded)}
        >
          {expanded
            ? t("about.updates.notes.less")
            : t("about.updates.notes.more")}
          {expanded ? (
            <ChevronUp aria-hidden="true" />
          ) : (
            <ChevronDown aria-hidden="true" />
          )}
        </Button>
      )}
    </div>
  );
}
