import { DisclosureSummary } from "@/components/ui/disclosure-summary";
import {
  Popover,
  PopoverTrigger,
  PopoverContent,
} from "@/components/ui/popover";
import { preserveNewerFocusOnClose } from "@/components/ui/focus-restoration";
import { Copy, Ellipsis, EyeOff, Settings2 } from "lucide-react";
import { useContext, useState, useRef } from "react";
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
  type ComparisonVote,
  TranslationContext,
  useMessageTranslation,
} from "./useConversationTranslation";
import {
  remoteTranslation,
  profile,
  profileLabel,
  isRelay,
  revisions,
  MAX_EXTRA,
  alternatives,
  type Service,
  type Display,
} from "./translationSession";
import { TranslationPrivacyNotice } from "./RelaySettings";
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
  const detail = relayDetail(source, service);
  return <span title={detail}>{serviceName(service, t, source)}</span>;
}
function relayDetail(source: Display, service?: Service) {
  const config = profile(source, service);
  return config
    ? [new URL(config.endpoint).host, config.model].filter(Boolean).join(" · ")
    : undefined;
}
function serviceName(
  service: Service,
  t: (key: string) => string,
  source: Display,
) {
  if (isRelay(service)) return profileLabel(source, service, t);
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
  const { t } = useTranslation();
  const options = alternatives(state);
  const full = selected.length >= MAX_EXTRA;
  return (
    <>
      {options.length > MAX_EXTRA && (
        <p className="text-xs text-muted-foreground">
          {t("translation.compareLimit")} · {selected.length + 1}/
          {MAX_EXTRA + 1}
        </p>
      )}
      {options.map((s) => (
        <label
          key={s}
          className="flex min-h-9 cursor-pointer items-center gap-2 text-sm [overflow-wrap:anywhere] has-[:disabled]:cursor-default has-[:disabled]:opacity-55"
        >
          <input
            className="size-4 shrink-0 accent-signal focus-visible:outline-2 focus-visible:outline-signal"
            type="checkbox"
            aria-description={relayDetail(state, s)}
            disabled={full && !selected.includes(s)}
            checked={selected.includes(s)}
            onChange={() => toggle(s)}
          />
          <span>
            <ServiceName service={s} source={state} />
            {isRelay(s) && (
              <span
                aria-hidden="true"
                className="hidden text-xs text-muted-foreground [label:has(:focus-visible)_&]:block"
              >
                {relayDetail(state, s)}
              </span>
            )}
          </span>
        </label>
      ))}
    </>
  );
}
export function ComparisonSettings({ state }: { state: State }) {
  const { t } = useTranslation();
  if (!alternatives(state).length) return null;
  const selected = alternatives(state).filter(
    (s) => state.compare?.[s] !== undefined,
  );
  return (
    <details className="border-t pt-2" open={selected.length > 0 || undefined}>
      <DisclosureSummary className="cursor-pointer py-1 font-medium">
        {t("translation.compare")}
        {selected.length > 0 && " · " + (selected.length + 1)}
      </DisclosureSummary>
      <p className="text-xs text-muted-foreground">
        {t("translation.compareVisible")}
      </p>
      {alternatives(state).some((service) =>
        remoteTranslation(state, service),
      ) ? (
        <TranslationPrivacyNotice>
          {t("translation.compareNotice")}
        </TranslationPrivacyNotice>
      ) : (
        <p className="text-xs text-muted-foreground">
          {t("translation.compareNotice")}
        </p>
      )}
      <Choices
        state={state}
        selected={selected}
        toggle={(s) => {
          const compare = { ...state.compare };
          if (compare[s] !== undefined) delete compare[s];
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
  message,
  hidden,
  initial,
  state,
  close,
  confirm,
}: {
  message: React.RefObject<HTMLSpanElement | null>;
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
      <DialogContent
        className="max-w-sm max-h-[calc(100dvh-2rem)] overflow-y-auto"
        onCloseAutoFocus={(event) => {
          const trigger = message.current?.closest<HTMLElement>(
            "[data-context-menu]",
          );
          if (!trigger?.isConnected) return;
          preserveNewerFocusOnClose(event);
          if (event.defaultPrevented) return;
          event.preventDefault();
          trigger.focus({ preventScroll: true });
        }}
      >
        <DialogHeader>
          <DialogTitle>
            {t("translation.compare")} ·{" "}
            {languageName(state.target, i18n.language)}
          </DialogTitle>
          <DialogDescription>{t("translation.compareOnce")}</DialogDescription>
        </DialogHeader>
        <TranslationPrivacyNotice>
          {t("translation.compareNotice")}
        </TranslationPrivacyNotice>
        <div>
          <label className="flex min-h-9 items-center gap-2 text-sm [overflow-wrap:anywhere]">
            <input
              type="checkbox"
              checked
              disabled
              className="size-4 shrink-0"
            />
            <span>
              <ServiceName
                service={state.provider ?? "system"}
                source={state}
              />
              {isRelay(state.provider) && (
                <span className="block text-xs text-muted-foreground">
                  {relayDetail(state, state.provider)}
                </span>
              )}
            </span>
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
  restricted: boolean;
  extra: Service[];
  version: number;
  primary: Service;
  source: Display;
  once: boolean;
  blindOrder?: Service[];
  grouped?: boolean;
  restoredVote?: ComparisonVote;
  saveVote: (vote: ComparisonVote) => void;
  shuffle: (order?: Service[]) => void;
  correctTarget: () => void;
};
function useExtra(
  { id, text, mine, restricted, once, tx }: Props,
  service?: Service,
) {
  return useMessageTranslation(
    id,
    service ? text : "",
    mine,
    restricted ? "restricted" : "message",
    service ? { service, once, visible: tx.visible } : undefined,
  );
}
export function ComparisonResults(
  props: Props & { copy: (text: string) => void },
) {
  const { tx, id, primary, source, version, extra, once } = props;
  return (
    <Results
      key={JSON.stringify([
        tx.scope,
        id,
        primary,
        revisions(source),
        tx.target,
        version,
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
  // Each explicit confirmation owns a fresh selection, even if unchanged.
  // Reset only the vote so reconfirming cannot restart translation requests.
  const round = props.once ? extra : undefined;
  const [preference, pick] = useState({ round, vote: props.restoredVote });
  const rows = [tx, first, second];
  const list = [primary, ...extra];
  const vote =
    preference.round === round &&
    list.every((service, i) => {
      const result = rows[i].result;
      return result && preference.vote?.participants.get(result) === service;
    })
      ? preference.vote?.names
      : undefined;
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

  const [actions, showActions] = useState(false);
  const trigger = useRef<HTMLButtonElement>(null);
  const panel = useRef<HTMLSpanElement>(null);
  const handoff = useRef(false);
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
      ref={panel}
      data-testid="translation-comparison"
      tabIndex={-1}
      role="group"
      aria-label={t("translation.compare")}
      className="relative mt-2 block space-y-2.5 focus-visible:outline-2 focus-visible:outline-offset-2 focus-visible:outline-signal whitespace-normal border-t border-current/15 pt-2 [overflow-wrap:anywhere]"
      onClick={(e) => e.stopPropagation()}
    >
      {/* Only the primary can receive history. A row label or an early
          disclosure during streaming would identify the primary service. */}
      {blind &&
        !!tx.historyWindow &&
        (tx.result?.status === 0 || tx.result?.status === 1) &&
        rows.slice(0, list.length).every((row) => row.result) && (
          <span className="block text-xs opacity-75">
            {t("translation.historyUsed", {
              n: tx.historyCount,
              limit: tx.historyWindow,
            })}
          </span>
        )}
      {blind &&
        tx.oneTimeHistory &&
        groups.some(({ row }) => row.result?.status === 3) && (
          <span className="block text-xs">{t("translation.blindRetry")}</span>
        )}
      {groups.map(({ names, row }, i) => {
        const result = row.result;
        const recovery = t(
          result?.status === 2
            ? "translation.download"
            : result?.status === 4
              ? "translation.target"
              : result?.status === 5
                ? "translation.relaySetup"
                : !blind && row.oneTimeHistory
                  ? "translation.retryWithoutHistory"
                  : "translation.retry",
        );
        // Streaming duplicates can remove a preceding row. Keep the original
        // anonymous slot until reveal. Post-completion shuffles use group order.
        const label = blind
          ? String.fromCharCode(
              65 + (!props.grouped ? blind.indexOf(names[0]) : i),
            )
          : names.map((s) => serviceName(s, t, source)).join(", ");
        return (
          <span key={names[0]} className="group/translation-row block">
            <span
              className={`flex items-center gap-1 text-[0.75rem] font-medium leading-5 ${i === 0 && state && !blind ? "pr-7" : ""}`}
            >
              <span className="min-w-0 opacity-75">
                {blind
                  ? label
                  : names.map((s, index) => (
                      <span key={s} title={serviceName(s, t, source)}>
                        {index > 0 && (
                          <span
                            aria-hidden="true"
                            className="mx-1.5 opacity-65"
                          >
                            ·
                          </span>
                        )}
                        {s === "system" ? (
                          "Apple"
                        ) : s === "google" ? (
                          "Google"
                        ) : (
                          <Popover>
                            <PopoverTrigger asChild>
                              <button
                                type="button"
                                className="underline decoration-dotted underline-offset-2 focus-visible:outline-2"
                              >
                                <ServiceName service={s} source={source} />
                              </button>
                            </PopoverTrigger>
                            <PopoverContent className="max-w-[calc(100vw-2rem)] text-xs [overflow-wrap:anywhere]">
                              {relayDetail(source, s)}
                            </PopoverContent>
                          </Popover>
                        )}
                        {vote?.includes(s) ? " ✓" : ""}
                      </span>
                    ))}
              </span>
              {state && result?.text && (
                <button
                  type="button"
                  className="inline-flex size-6 shrink-0 cursor-pointer items-center justify-center rounded-md hover:bg-current/10 focus-visible:outline-2 [@media(hover:hover)]:opacity-0 group-hover/translation-row:opacity-80 focus-visible:opacity-100"
                  title={t("translation.copy")}
                  aria-label={t("translation.copy") + " · " + label}
                  onClick={() => props.copy(result.text)}
                >
                  <Copy className="size-3.5" />
                </button>
              )}
            </span>
            {!blind &&
              names.map((service) => {
                const original = rows[list.indexOf(service)];
                if (
                  !original.historyWindow ||
                  (original.result?.status !== 0 &&
                    original.result?.status !== 1)
                )
                  return null;
                return (
                  <span key={service} className="block text-xs opacity-75">
                    {serviceName(service, t, source)} ·{" "}
                    {t("translation.historyUsed", {
                      n: original.historyCount,
                      limit: original.historyWindow,
                    })}
                  </span>
                );
              })}
            <span
              role="status"
              aria-atomic="true"
              className="block whitespace-pre-wrap text-sm leading-relaxed"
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
                        : result.status === 4 && !blind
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
                  data-language-recovery={
                    result.status === 2 ? row.target : undefined
                  }
                  aria-label={recovery + " · " + label}
                  onClick={() => {
                    panel.current?.focus({ preventScroll: true });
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
                  const participants = new WeakMap<object, Service>();
                  list.forEach((service, i) => {
                    const result = rows[i].result;
                    if (result) participants.set(result, service);
                  });
                  const vote = { names, participants };
                  pick({ round, vote });
                  props.saveVote(vote);
                }}
              >
                {vote?.includes(names[0]) ? "✓ " : ""}
                {t("translation.prefer")}
              </button>
            )}
          </span>
        );
      })}
      {state &&
        (blind ? (
          <button
            type="button"
            className={action}
            data-language-recovery={
              groups.some((g) => g.row.result?.status === 2)
                ? tx.target
                : undefined
            }
            onClick={() => {
              panel.current?.focus({ preventScroll: true });
              shuffle(undefined);
            }}
          >
            {t(revealToFix ? "translation.revealFix" : "translation.reveal")}
          </button>
        ) : (
          <Popover open={actions} onOpenChange={showActions}>
            <PopoverTrigger asChild>
              <button
                type="button"
                ref={trigger}
                className="absolute right-0 top-2 inline-flex size-6 cursor-pointer items-center justify-center rounded-md opacity-70 hover:bg-current/10 hover:opacity-100 focus-visible:outline-2"
                aria-label={
                  t("translation.compare") + " · " + t("sidebar.moreActions")
                }
                title={t("sidebar.moreActions")}
              >
                <Ellipsis className="size-4" />
              </button>
            </PopoverTrigger>
            <PopoverContent
              align="end"
              className="w-52"
              aria-label={t("translation.compare")}
              onCloseAutoFocus={(event) => {
                if (handoff.current) {
                  event.preventDefault();
                  handoff.current = false;
                }
              }}
            >
              {canVote && (
                <Button
                  type="button"
                  variant="ghost"
                  size="sm"
                  className="h-auto min-h-9 w-full justify-start whitespace-normal text-left"
                  onClick={() => {
                    showActions(false);
                    pick({ round, vote: undefined });
                    panel.current?.focus({ preventScroll: true });
                    shuffle(
                      shuffled(groups.map((group) => group.names)).flat(),
                    );
                  }}
                >
                  <EyeOff />
                  {t("translation.blind")}
                </Button>
              )}
              <Button
                type="button"
                variant="ghost"
                size="sm"
                className="h-auto min-h-9 w-full justify-start whitespace-normal text-left"
                aria-haspopup="dialog"
                onClick={() => {
                  handoff.current = true;
                  showActions(false);
                  state.pickPreferred(list, () =>
                    trigger.current?.focus({ preventScroll: true }),
                  );
                }}
              >
                <Settings2 />
                {t("translation.preferred")}…
              </Button>
            </PopoverContent>
          </Popover>
        ))}
    </span>
  );
}
