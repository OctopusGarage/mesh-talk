import { Copy } from "lucide-react";
import { useContext, useState } from "react";
import { useTranslation } from "react-i18next";
import { Button } from "@/components/ui/button";
import {
  Dialog,
  DialogContent,
  DialogDescription,
  DialogHeader,
  DialogTitle,
} from "@/components/ui/dialog";
import {
  TranslationContext,
  useMessageTranslation,
} from "./useConversationTranslation";
import { alternatives, type Service, type Display } from "./translationSession";
import { languageName } from "./translationQueue";

type State = NonNullable<React.ContextType<typeof TranslationContext>>;
type Translation = ReturnType<typeof useMessageTranslation>;
export function ServiceName({
  service,
  source,
}: {
  service: Service;
  source: Display;
}) {
  const { t } = useTranslation();
  return <>{serviceName(service, source, t)}</>;
}
function serviceName(
  service: Service,
  source: Display,
  t: (key: string) => string,
) {
  if (service === "relay" && source.relay)
    return [new URL(source.relay.endpoint).host, source.relay.model]
      .filter(Boolean)
      .join(" · ");
  return t(
    service === "system"
      ? "translation.apple"
      : service === "google"
        ? "translation.google"
        : "translation.relay",
  );
}

function Choices({
  state,
  selected,
  toggle,
}: {
  state: State;
  selected: Service[];
  toggle: (s: Service) => void;
}) {
  return (
    <>
      {alternatives(state).map((s) => (
        <label
          key={s}
          className="flex min-h-9 cursor-pointer items-center gap-2 text-sm [overflow-wrap:anywhere]"
        >
          <input
            className="size-4 shrink-0 accent-signal focus-visible:outline-2 focus-visible:outline-signal"
            type="checkbox"
            checked={selected.includes(s)}
            onChange={() => toggle(s)}
          />
          <span>
            <ServiceName service={s} source={state} />
          </span>
        </label>
      ))}
    </>
  );
}
export function ComparisonSettings({ state }: { state: State }) {
  const { t } = useTranslation();
  if (!alternatives(state).length) return null;
  const selected = alternatives(state).filter((s) => state.compare?.[s]);
  return (
    <details className="border-t pt-2" open={selected.length > 0 || undefined}>
      <summary className="cursor-pointer py-1 font-medium">
        {t("translation.compare")}
        {selected.length > 0 && " · " + (selected.length + 1)}
      </summary>
      <p className="text-xs text-muted-foreground">
        {t("translation.compareNew")} {t("translation.compareNotice")}
      </p>
      <Choices
        state={state}
        selected={selected}
        toggle={(s) => {
          const compare = { ...state.compare };
          if (compare[s]) delete compare[s];
          else compare[s] = 0;
          void state.update({ compare });
        }}
      />
    </details>
  );
}

function shuffled<T>(items: T[]) {
  const order = [...items];
  for (let i = order.length - 1; i > 0; i--) {
    const j = Math.floor(Math.random() * (i + 1));
    [order[i], order[j]] = [order[j], order[i]];
  }
  return order;
}
export function CompareDialog({
  hidden,
  initial,
  state,
  close,
  confirm,
}: {
  state: State;
  hidden: boolean;
  initial: Service[];
  close: () => void;
  confirm: (s: Service[], order?: Service[]) => void;
}) {
  const { t, i18n } = useTranslation();
  const [blind, hide] = useState(hidden);
  const [selected, set] = useState<Service[]>(initial);
  return (
    <Dialog
      open
      onOpenChange={(open) => {
        if (!open) close();
      }}
    >
      <DialogContent className="max-w-sm max-h-[calc(100dvh-2rem)] overflow-y-auto">
        <DialogHeader>
          <DialogTitle>
            {t("translation.compare")} ·{" "}
            {languageName(state.target, i18n.language)}
          </DialogTitle>
          <DialogDescription>
            {t("translation.compareOnce")} {t("translation.compareNotice")}
          </DialogDescription>
        </DialogHeader>
        <div>
          <label className="flex min-h-9 items-center gap-2 text-sm [overflow-wrap:anywhere]">
            <input
              type="checkbox"
              checked
              disabled
              className="size-4 shrink-0"
            />
            <ServiceName service={state.provider ?? "system"} source={state} />
          </label>
          <Choices
            state={state}
            selected={selected}
            toggle={(s) =>
              set((old) =>
                old.includes(s) ? old.filter((v) => v !== s) : [...old, s],
              )
            }
          />
        </div>
        <label className="flex min-h-9 cursor-pointer items-center gap-2 border-t pt-2 text-sm">
          <input
            type="checkbox"
            className="size-4 accent-signal focus-visible:outline-2 focus-visible:outline-signal"
            checked={blind}
            onChange={(e) => hide(e.target.checked)}
          />
          {t("translation.blind")}
        </label>
        <Button
          className="h-auto min-h-9 min-w-0 whitespace-normal py-2 [overflow-wrap:anywhere]"
          disabled={!selected.length}
          onClick={() =>
            confirm(
              selected,
              blind
                ? shuffled([state.provider ?? "system", ...selected])
                : undefined,
            )
          }
        >
          {t("translation.compare")}
        </Button>
      </DialogContent>
    </Dialog>
  );
}

type Props = {
  tx: Translation;
  id: string;
  text: string;
  mine: boolean;
  authoredAt: number;
  expiring: boolean;
  extra: Service[];
  primary: Service;
  source: Display;
  once: boolean;
  blindOrder?: Service[];
  grouped?: boolean;
  restoredVote?: Service[];
  saveVote: (names: Service[]) => void;
  shuffle: (order?: Service[]) => void;
  correctTarget: () => void;
};
function useExtra(
  { id, text, mine, expiring, once, authoredAt, tx }: Props,
  service?: Service,
) {
  return useMessageTranslation(
    id,
    service ? text : "",
    mine,
    expiring ? "expiring" : "message",
    service ? { service, once, authoredAt, anchor: tx.ref } : undefined,
  );
}
export function ComparisonResults(
  props: Props & { copy: (text: string) => void },
) {
  const { tx, id, primary, source, text, extra, once } = props;
  return (
    <Results
      key={JSON.stringify([
        tx.scope,
        id,
        primary,
        source.relay?.revision,
        tx.target,
        text,
        extra,
        once,
      ])}
      {...props}
    />
  );
}
function Results(props: Props & { copy: (text: string) => void }) {
  const { tx, primary, source, extra } = props;
  const state = useContext(TranslationContext);
  const { t, i18n } = useTranslation();
  const first = useExtra(props, extra[0]);
  const second = useExtra(props, extra[1]);
  const { blindOrder: blind, shuffle } = props;
  const [vote, pick] = useState<Service[] | undefined>(props.restoredVote);
  const rows = [tx, first, second];
  const list = [primary, ...extra];
  const ready = rows
    .slice(0, list.length)
    .every((r) => r.result?.status === 0 || r.result?.status === 1);

  const groups: { names: Service[]; row: Translation }[] = [];
  for (const service of blind ?? list) {
    const row = rows[list.indexOf(service)];
    if (!state && !row.result) continue;
    const same =
      row.result?.text &&
      groups.find((g) => g.row.result?.text === row.result?.text);
    if (same) same.names.push(service);
    else groups.push({ names: [service], row });
  }

  if (!groups.length) return null;
  const canVote =
    ready &&
    groups.filter((g) => g.row.result?.status === 0 && g.row.result.text)
      .length > 1;
  const revealToFix =
    blind &&
    groups.some(({ row }) => [2, 4, 5].includes(row.result?.status ?? 0));
  const action =
    "inline-flex min-h-7 items-center justify-center rounded-md border border-current/30 bg-background/60 px-2 py-1 text-xs font-medium text-foreground hover:bg-background focus-visible:outline-2 disabled:opacity-50";
  return (
    <span
      data-testid="translation-comparison"
      tabIndex={-1}
      role="group"
      aria-label={t("translation.compare")}
      className="mt-2 block focus-visible:outline-2 focus-visible:outline-offset-2 focus-visible:outline-signal whitespace-normal border-t border-current/20 pt-2 [overflow-wrap:anywhere]"
      onClick={(e) => e.stopPropagation()}
    >
      {groups.map(({ names, row }, i) => {
        const result = row.result;
        const recovery = t(
          result?.status === 2
            ? "translation.download"
            : result?.status === 4
              ? "translation.target"
              : result?.status === 5
                ? "translation.relaySetup"
                : "translation.retry",
        );
        // Streaming duplicates can remove a preceding row. Keep the original
        // anonymous slot until reveal. Post-completion shuffles use group order.
        const label = blind
          ? String.fromCharCode(
              65 + (!props.grouped ? blind.indexOf(names[0]) : i),
            )
          : names.map((s) => serviceName(s, source, t)).join(", ");
        return (
          <span key={names[0]} className="mb-2 block">
            <span className="flex flex-wrap items-center gap-x-2 gap-y-1 text-xs font-medium">
              {blind
                ? label
                : names.map((s) => (
                    <span key={s} className="min-w-0">
                      <ServiceName service={s} source={source} />
                      {vote?.includes(s) ? " ✓" : ""}
                    </span>
                  ))}
              {state && result?.text && (
                <button
                  type="button"
                  className="ml-auto rounded p-1 hover:bg-background/50 focus-visible:outline-2"
                  title={t("translation.copy")}
                  aria-label={t("translation.copy") + " · " + label}
                  onClick={() => props.copy(result.text)}
                >
                  <Copy className="size-3.5" />
                </button>
              )}
            </span>
            <span
              role="status"
              aria-atomic="true"
              className="block whitespace-pre-wrap"
              dir="auto"
              lang={result?.text ? tx.target : i18n.language}
            >
              {result?.text ||
                t(
                  !result
                    ? "translation.translating"
                    : result.status === 1
                      ? "translation.unchanged"
                      : result.status === 2 && !blind
                        ? "translation.pack"
                        : result.status === 4
                          ? "translation.unsupported"
                          : result.status === 5 && !blind
                            ? "translation.relayError_rejectedModel"
                            : "translation.failed",
                )}
            </span>
            {state &&
              result &&
              result.status > 1 &&
              (!blind || result.status === 3) && (
                <button
                  type="button"
                  className={action}
                  data-language-recovery={result.status === 2 ? "" : undefined}
                  aria-label={recovery + " · " + label}
                  onClick={(event) => {
                    event.currentTarget
                      .closest<HTMLElement>(
                        '[data-testid="translation-comparison"]',
                      )
                      ?.focus({ preventScroll: true });
                    if (result.status === 5) row.setupRelay();
                    else if (result.status === 4) props.correctTarget();
                    else row.request(true);
                  }}
                >
                  {recovery}
                </button>
              )}
            {state && blind && canVote && result?.text && (
              <button
                type="button"
                aria-label={t("translation.prefer") + " · " + label}
                aria-pressed={!!vote?.includes(names[0])}
                className={action}
                onClick={() => {
                  pick(names);
                  props.saveVote(names);
                }}
              >
                {vote?.includes(names[0]) ? "✓ " : ""}
                {t("translation.prefer")}
              </button>
            )}
          </span>
        );
      })}
      {state && (
        <span className="flex flex-wrap items-center gap-2">
          {(blind || canVote) && (
            <button
              type="button"
              className={action}
              data-language-recovery={
                blind && groups.some((g) => g.row.result?.status === 2)
                  ? ""
                  : undefined
              }
              onClick={() => {
                if (blind) {
                  shuffle(undefined);
                  return;
                }
                const order = shuffled(groups.map((group) => group.names));
                pick(undefined);
                shuffle(order.flat());
              }}
            >
              {t(
                revealToFix
                  ? "translation.revealFix"
                  : blind
                    ? "translation.reveal"
                    : "translation.blind",
              )}
            </button>
          )}
          {!blind && (
            <button
              className={action}
              type="button"
              aria-haspopup="dialog"
              onClick={(e) => {
                const trigger = e.currentTarget;
                state.pickPreferred(list, () => {
                  if (trigger.isConnected)
                    trigger.focus({ preventScroll: true });
                });
              }}
            >
              {t("translation.preferred")}…
            </button>
          )}
        </span>
      )}
    </span>
  );
}
