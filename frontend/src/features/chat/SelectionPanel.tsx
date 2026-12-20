import { AppSelect } from "@/components/ui/app-select";
import {
  type ComponentProps,
  useCallback,
  useEffect,
  useLayoutEffect,
  useRef,
  useState,
} from "react";
import classicIcon from "@/assets/default-icons/classic.png";
import { useAppBrand } from "@/lib/appIconTheme";
import { createPortal } from "react-dom";
import { useTranslation } from "react-i18next";
import { useAuth } from "@/store/auth";
import { useChat } from "@/store/chat";
import {
  rememberSelectionService,
  useSelectionServices,
} from "./useSelectionServices";
import { nativeRequest } from "./useConversationTranslation";

// Match the native selection bubble even when a theme supplies a separate brand mark.
export function SelectionActionButton({
  className,
  ...props
}: ComponentProps<"button">) {
  const desktop = useAppBrand((state) => state.desktop);
  return (
    <button
      {...props}
      type="button"
      className={`${className} grid size-8 place-items-center rounded-lg hover:bg-accent/50 focus-visible:ring-2 focus-visible:ring-ring`}
      onMouseDown={(event) => event.preventDefault()}
    >
      <img
        alt=""
        draggable={false}
        src={desktop ? `data:image/png;base64,${desktop}` : classicIcon}
        className="pointer-events-none size-8 object-contain drop-shadow-sm"
      />
    </button>
  );
}

export function SelectionPanel({
  anchor,
  initial,
  close,
  apply,
}: {
  anchor?: HTMLElement | null;
  initial: string;
  close: () => void;
  apply?: (text: string) => Promise<void>;
}) {
  const { t, i18n } = useTranslation();
  const zh = i18n.language.startsWith("zh");
  const { options, loading } = useSelectionServices();
  const [picked, setChoice] = useState<
    NonNullable<typeof options>["choices"][number] | null
  >();
  // Bind the displayed recipient to the profile revision at open. An
  // unrelated settings refresh must not silently relabel an earlier result.
  if (picked === undefined && options)
    setChoice(
      options.choices.find(
        (c) =>
          c.request.online.purpose.selection.provider === options.preferred,
      ) ?? null,
    );
  const choice = picked;
  // Opening and explicit menu changes authorize a single request. Neither
  // rerenders, profile refreshes nor editing the source should upload again.
  const autoTranslate = useRef(true);
  const saveTicket = useRef(0);
  const [saveFailed, setSaveFailed] = useState(false);
  const online = choice?.request.online;
  const stale = !!choice && !options?.choices.includes(choice);
  const panel = useRef<HTMLDivElement>(null);
  const [input, setInput] = useState(initial);
  const [output, setOutput] = useState("");
  const [pending, setPending] = useState(false);
  const [status, setStatus] = useState(initial ? 0 : -1);
  const [target, setTarget] = useState(
    /\p{Script=Han}/u.test(initial) ? "en" : "zh-Hans",
  );
  const cancel = useRef<(() => void) | undefined>(undefined);
  const [applying, setApplying] = useState(false);
  useLayoutEffect(() => {
    const node = panel.current!;
    const position = () => {
      const rect = (
        anchor ?? document.querySelector('[data-testid="composer-input"]')
      )?.getBoundingClientRect();
      const top = rect && rect.top > 150 ? rect.top : window.innerHeight * 0.72;
      Object.assign(node.style, {
        bottom: Math.max(8, window.innerHeight - top + 10) + "px",
        maxHeight: Math.max(80, top - 48) + "px",
        left:
          Math.max(
            8,
            Math.min(
              rect?.left ?? (window.innerWidth - node.offsetWidth) / 2,
              window.innerWidth - node.offsetWidth - 8,
            ),
          ) + "px",
      });
    };
    position();
    window.addEventListener("resize", position);
    const observer =
      typeof ResizeObserver === "undefined"
        ? null
        : new ResizeObserver(position);
    if (anchor) observer?.observe(anchor);
    return () => {
      observer?.disconnect();
      window.removeEventListener("resize", position);
    };
  }, [anchor]);
  useEffect(() => () => cancel.current?.(), []);
  useEffect(() => {
    if (stale) {
      cancel.current?.();
      setPending(false);
      setOutput("");
    }
  }, [stale]);
  useEffect(() => {
    function escape(e: KeyboardEvent) {
      if (!applying && e.key === "Escape") {
        e.stopPropagation();
        close();
      }
    }
    function outside(e: PointerEvent) {
      if (!applying && !panel.current?.contains(e.target as Node)) close();
    }
    document.addEventListener("keydown", escape, true);
    document.addEventListener("pointerdown", outside, true);
    return () => {
      document.removeEventListener("keydown", escape, true);
      document.removeEventListener("pointerdown", outside, true);
    };
  }, [close, applying]);
  const translate = useCallback(
    (mode = 0) => {
      if (stale || (online && mode !== 0)) return;
      cancel.current?.();
      setPending(true);
      setOutput("");
      setStatus(0);
      const scope = JSON.stringify({
        owner: useAuth.getState().user?.id,
        account: useChat.getState().myAccountId,
        peer: online?.peer,
      });
      cancel.current = nativeRequest(
        scope,
        target,
        input,
        mode,
        (code, value) => {
          setPending(false);
          setStatus(code);
          setOutput(value);
        },
        true,
        online?.purpose,
        undefined,
        online?.relay_revision,
        online?.relay_slot,
      );
    },
    [input, target, online, stale],
  );
  useEffect(() => {
    let live = true;
    void Promise.resolve().then(() => {
      if (live && !loading && !stale && autoTranslate.current && input.trim()) {
        autoTranslate.current = false;
        translate();
      }
    });
    return () => {
      live = false;
    };
  }, [translate, input, stale, loading]);
  const button =
    "rounded-md px-2 py-1 text-xs hover:bg-accent disabled:opacity-50";
  return createPortal(
    <div
      ref={panel}
      role="dialog"
      aria-label={t("smartAssistant.ariaAction")}
      data-testid="composer-selection-panel"
      style={{ position: "fixed" }}
      className="z-[110] w-[min(30rem,calc(100vw-1rem))] overflow-auto rounded-xl border bg-popover p-3 text-popover-foreground shadow-elevation"
    >
      <div className="mb-2 flex items-center gap-2">
        <strong className="text-sm">{zh ? "翻译" : "Translate"}</strong>
        <button
          className={button + " ml-auto"}
          disabled={applying}
          onClick={close}
        >
          {t("common.close")}
        </button>
      </div>
      {initial && (
        <fieldset disabled={applying} className="space-y-2">
          <textarea
            aria-label={zh ? "原文" : "Source"}
            rows={2}
            value={input}
            className="block w-full resize-y rounded-md border bg-background p-2 text-sm"
            onChange={(e) => {
              cancel.current?.();
              setPending(false);
              autoTranslate.current = false;
              setInput(e.target.value);
              setOutput("");
              setStatus(0);
            }}
          />
          <div className="flex flex-wrap items-center gap-1">
            <AppSelect
              aria-label={zh ? "目标语言" : "Target language"}
              className="rounded-md border bg-background p-1 text-xs"
              value={target}
              onChange={(e) => {
                cancel.current?.();
                setPending(false);
                autoTranslate.current = true;
                setTarget(e.target.value);
                setOutput("");
                setStatus(0);
              }}
            >
              {Object.entries({
                ...(online && options?.languages),
                "zh-Hans": "简体中文",
                "zh-Hant": "繁體中文",
                en: "English",
                ja: "日本語",
                ko: "한국어",
                es: "Español",
                pt: "Português",
              }).map(([code, name]) => (
                <option key={code} value={code}>
                  {name}
                </option>
              ))}
            </AppSelect>
            <button
              className={button + " bg-accent"}
              disabled={loading || !input.trim() || pending || stale}
              onClick={() => translate()}
            >
              {pending ? "…" : zh ? "翻译" : "Translate"}
            </button>
            <AppSelect
              aria-label={zh ? "翻译服务" : "Translation service"}
              className="ml-auto max-w-44 rounded-md border bg-background p-1 text-xs"
              value={
                stale
                  ? "stale"
                  : (online?.purpose.selection.provider ?? "system")
              }
              onChange={(e) => {
                cancel.current?.();
                setPending(false);
                setOutput("");
                setStatus(0);
                const next = options?.choices.find(
                  (c) =>
                    c.request.online.purpose.selection.provider ===
                    e.target.value,
                );
                autoTranslate.current = true;
                setChoice(next ?? null);
                const ticket = ++saveTicket.current;
                setSaveFailed(false);
                if (options)
                  void rememberSelectionService(options, next).catch(() => {
                    if (saveTicket.current === ticket) setSaveFailed(true);
                  });
                if (
                  !next &&
                  ![
                    "en",
                    "zh-Hans",
                    "zh-Hant",
                    "ja",
                    "ko",
                    "es",
                    "pt",
                  ].includes(target)
                )
                  setTarget("en");
              }}
            >
              <option value="system">
                {zh ? "Apple · 本机翻译" : "Apple · On device"}
              </option>
              {stale && (
                <option disabled value="stale">
                  {zh ? "配置已变更" : "Service changed"}
                </option>
              )}
              {options?.choices.map((c) => (
                <option
                  key={c.request.online.purpose.selection.provider}
                  value={c.request.online.purpose.selection.provider}
                >
                  {c.label}
                </option>
              ))}
            </AppSelect>
            {saveFailed && (
              <div role="alert" className="text-xs">
                {zh ? "未能保存翻译服务" : "Could not save service"}
              </div>
            )}
            {choice && (
              <div className="w-full break-all text-xs text-muted-foreground">
                {stale
                  ? zh
                    ? "请重新选择服务"
                    : "Choose the service again"
                  : (zh ? "翻译服务 · " : "Translation service · ") +
                    choice.host}
              </div>
            )}
          </div>
          <textarea
            aria-label={zh ? "结果" : "Result"}
            rows={3}
            disabled={pending}
            value={output}
            className="block w-full resize-y rounded-md border bg-muted/35 p-2 text-sm"
            onChange={(e) => setOutput(e.target.value)}
          />
        </fieldset>
      )}
      {status !== 0 && (
        <div role="alert" className="my-2 text-xs">
          {status === -2 ? (
            t("common.copyFailed")
          ) : status < 0 ? (
            zh ? (
              "原选区已变更，请重新选中文字。"
            ) : (
              "Selection changed. Select the original text again."
            )
          ) : status === 2 ? (
            <button className={button} onClick={() => translate(2)}>
              {t("translation.download")}
            </button>
          ) : (
            t("translation.failed")
          )}
        </div>
      )}
      {initial && (
        <div className="mt-2 flex justify-end gap-2">
          <button
            className={button}
            disabled={!output || stale}
            onClick={() =>
              void navigator.clipboard
                .writeText(output)
                .catch(() => setStatus(-2))
            }
          >
            {t("common.copy")}
          </button>
          {apply && (
            <button
              className="rounded-md bg-primary px-3 py-1.5 text-xs text-primary-foreground disabled:opacity-40"
              disabled={
                stale ||
                !output.trim() ||
                output === initial ||
                pending ||
                applying
              }
              onClick={() => {
                setApplying(true);
                void apply(output).then(close, () => {
                  setStatus(-1);
                  setApplying(false);
                });
              }}
            >
              {zh ? "翻译并替换" : "Translate & Replace"}
            </button>
          )}
        </div>
      )}
    </div>,
    document.body,
  );
}

// One listener per conversation, independent of the number of virtual rows.
export function HistorySelectionAction({
  surface,
}: {
  surface: React.RefObject<HTMLElement | null>;
}) {
  const { t } = useTranslation();
  const [selection, setSelection] = useState<{
    text: string;
    left: number;
    top: number;
    range: Range;
    owner: Element;
    messageCopy: boolean;
  }>();
  const [open, setOpen] = useState(false);
  const button = useRef<HTMLButtonElement>(null);
  useEffect(() => {
    const root = surface.current;
    if (!root || open) return;
    const clear = () => setSelection(undefined);
    const update = (event: Event) => {
      if (event.defaultPrevented) return;
      const messageCopy = event.type === "mesh-message-copied";
      let range: Range;
      if (
        messageCopy &&
        event.target instanceof HTMLElement &&
        event.target.hasAttribute("data-selection-source")
      ) {
        range = document.createRange();
        range.selectNodeContents(event.target);
      } else {
        const current = window.getSelection();
        if (!current || current.isCollapsed || current.rangeCount !== 1)
          return clear();
        range = current.getRangeAt(0);
      }
      const start = range.startContainer;
      const owner = (
        start instanceof Element ? start : start.parentElement
      )?.closest("[data-selection-source]");
      if (
        !owner ||
        !root.contains(owner) ||
        !owner.contains(range.endContainer)
      )
        return clear();
      const text = range.toString();
      if (!text.trim() || text.length > 8000) return clear();
      const rects = range.getClientRects();
      const rect = rects[rects.length - 1];
      if (!rect) return clear();
      setSelection({
        text,
        messageCopy,
        range: range.cloneRange(),
        owner,
        left: Math.max(6, Math.min(rect.right - 24, window.innerWidth - 38)),
        top: Math.max(
          6,
          Math.min(
            rect.top >= 44 ? rect.top - 38 : rect.bottom + 6,
            window.innerHeight - 38,
          ),
        ),
      });
    };
    const outside = (e: Event) => {
      if (!button.current?.contains(e.target as Node)) clear();
    };
    const escape = (e: KeyboardEvent) => {
      if (e.key === "Escape") clear();
    };
    const changed = () => {
      const current = window.getSelection();
      if (!current || current.isCollapsed)
        setSelection((prev) => (prev?.messageCopy ? prev : undefined));
    };
    document.addEventListener("selectionchange", changed);
    root.addEventListener("mouseup", update);
    root.addEventListener("copy", update);
    root.addEventListener("mesh-message-copied", update);
    document.addEventListener("keyup", escape);
    document.addEventListener("pointerdown", outside, true);
    root.addEventListener("scroll", clear, true);
    window.addEventListener("resize", clear);
    return () => {
      document.removeEventListener("selectionchange", changed);
      root.removeEventListener("mouseup", update);
      root.removeEventListener("copy", update);
      root.removeEventListener("mesh-message-copied", update);
      document.removeEventListener("keyup", escape);
      document.removeEventListener("pointerdown", outside, true);
      root.removeEventListener("scroll", clear, true);
      window.removeEventListener("resize", clear);
    };
  }, [surface, open]);
  if (!selection) return null;
  return createPortal(
    <>
      <SelectionActionButton
        ref={button}
        data-testid="history-selection-action"
        aria-label={t("smartAssistant.ariaAction")}
        className="fixed z-[105]"
        style={{
          left: selection.left,
          top: selection.top,
          visibility: open ? "hidden" : "visible",
        }}
        onClick={() => {
          const { owner, range, text } = selection;
          const current = window.getSelection();
          const active =
            current?.rangeCount === 1 ? current.getRangeAt(0) : null;
          if (
            (!selection.messageCopy &&
              (!active ||
                active.startContainer !== range.startContainer ||
                active.startOffset !== range.startOffset ||
                active.endContainer !== range.endContainer ||
                active.endOffset !== range.endOffset)) ||
            !surface.current?.contains(owner) ||
            !owner.hasAttribute("data-selection-source") ||
            !owner.contains(range.commonAncestorContainer) ||
            range.toString() !== text
          )
            return setSelection(undefined);
          setOpen(true);
        }}
      />
      {open && (
        <SelectionPanel
          anchor={button.current}
          initial={selection.text}
          close={() => {
            setOpen(false);
            setSelection(undefined);
          }}
        />
      )}
    </>,
    document.body,
  );
}
