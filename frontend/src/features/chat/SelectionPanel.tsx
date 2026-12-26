import { focusWithoutScroll } from "@/components/ui/focus-restoration";
import { useCopyFeedback } from "./useCopyFeedback";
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
  const { options, loading } = useSelectionServices(true, false, true);
  const { t } = useTranslation();
  const recipient = options?.choices.find(
    (c) => c.request.online.purpose.selection.provider === options.preferred,
  );
  const action = t("translation.selectionRecipient", {
    host:
      recipient && recipient.label !== recipient.host
        ? recipient.label + " · " + recipient.host
        : (recipient?.host ?? "Apple"),
  });
  const desktop = useAppBrand((state) => state.desktop);
  return (
    <button
      {...props}
      disabled={loading || props.disabled}
      title={loading ? t("common.loading") : action}
      aria-label={loading ? t("common.loading") : action}
      onClick={(event) => {
        if (!loading) props.onClick?.(event);
      }}
      data-recipient={JSON.stringify(recipient?.request.online ?? null)}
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

export function SelectionPanel(props: ComponentProps<typeof SelectionEditor>) {
  const owner = useAuth((s) => s.user?.id);
  const generation = useAuth((s) => s.generation);
  const account = useChat((s) => s.myAccountId);
  const scope = JSON.stringify([owner, generation, account]);
  const [initialScope] = useState(scope);
  const retired = scope !== initialScope;
  const { close } = props;
  useLayoutEffect(() => {
    if (retired) close();
  }, [retired, close]);
  return retired ? null : <SelectionEditor {...props} />;
}

function SelectionEditor({
  historyContext,
  anchor,
  authorized,
  initial,
  close,
  apply,
}: {
  historyContext?: string;
  anchor?: HTMLElement | null;
  authorized?: string;
  initial: string;
  close: () => void;
  apply?: (text: string) => Promise<void>;
}) {
  const { t, i18n } = useTranslation();
  const zh = i18n.language.startsWith("zh");
  const { options, loading, retry } = useSelectionServices();
  const [picked, setChoice] = useState<
    NonNullable<typeof options>["choices"][number] | null
  >();
  // Bind the displayed recipient to the profile revision at open. An
  // unrelated settings refresh must not silently relabel an earlier result.
  if (picked === undefined && options) {
    const preferred = options.choices.find(
      (c) => c.request.online.purpose.selection.provider === options.preferred,
    );
    setChoice(
      !authorized ||
        authorized === JSON.stringify(preferred?.request.online ?? null)
        ? (preferred ?? null)
        : null,
    );
  }
  const choice = picked;
  // Opening and explicit menu changes authorize a single request. Neither
  // rerenders, profile refreshes nor editing the source should upload again.
  const autoTranslate = useRef(true);
  const saveTicket = useRef(0);
  const [fellBack, setFellBack] = useState(false);
  const [saveFailed, setSaveFailed] = useState(false);
  function persistService(next: typeof picked) {
    const ticket = ++saveTicket.current;
    setSaveFailed(false);
    if (options)
      void rememberSelectionService(options, next ?? undefined).catch(() => {
        if (saveTicket.current === ticket) setSaveFailed(true);
      });
  }
  const online = choice?.request.online;
  const stale =
    !!choice &&
    !options?.choices.some(
      (item) =>
        item.host === choice.host &&
        JSON.stringify(item.request) === JSON.stringify(choice.request),
    );
  const [confirmation, setConfirmation] = useState<"replace" | "close" | null>(
    null,
  );
  const discard = confirmation !== null;
  const confirmOrigin = useRef<HTMLElement | null>(null);
  const askToDiscard = useCallback((action: "close" | "replace") => {
    if (!confirmOrigin.current && document.activeElement instanceof HTMLElement)
      confirmOrigin.current = document.activeElement;
    setConfirmation(action);
  }, []);

  function replaceTranslation() {
    if (
      !apply ||
      stale ||
      applying ||
      pending ||
      !output.trim() ||
      output === initial
    )
      return;
    setConfirmation(null);
    setApplying(true);
    void apply(output).then(close, () => {
      setStatus(-1);
      setApplying(false);
    });
  }
  const panel = useRef<HTMLDivElement>(null);
  const [input, setInput] = useState(initial);
  const [output, setOutput] = useState("");
  const editedResult = useRef(false);
  const [previousDraft, setPreviousDraft] = useState("");
  const historyFull = previousDraft.length >= 32000;
  const clearResult = useCallback(() => {
    if (editedResult.current && output)
      setPreviousDraft((previous) =>
        previous ? previous + "\n\n——\n\n" + output : output,
      );
    editedResult.current = false;
    setOutput("");
  }, [output]);
  const { status: copyStatus, copy, reset: resetCopy } = useCopyFeedback();
  useLayoutEffect(resetCopy, [output, resetCopy]);
  const [pending, setPending] = useState(false);
  const [status, setStatus] = useState(initial ? 0 : -1);
  const [target, setTarget] = useState(
    /\p{Script=Han}/u.test(initial) ? "en" : "zh-Hans",
  );
  const cancel = useRef<(() => void) | undefined>(undefined);
  const [applying, setApplying] = useState(false);
  useLayoutEffect(() => {
    if (discard || !confirmOrigin.current) return;
    const previous = confirmOrigin.current;
    confirmOrigin.current = null;
    if (
      !applying &&
      (!document.activeElement || document.activeElement === document.body)
    ) {
      const target =
        previous.isConnected &&
        !previous.matches(":disabled") &&
        panel.current?.contains(previous)
          ? previous
          : panel.current;
      target?.focus({ preventScroll: true });
    }
  }, [discard, applying]);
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
    const reposition = (event: Event) => {
      if (!node.contains(event.target as Node)) position();
    };
    document.addEventListener("scroll", reposition, true);
    window.addEventListener("resize", position);
    const observer =
      typeof ResizeObserver === "undefined"
        ? null
        : new ResizeObserver(position);
    if (anchor) observer?.observe(anchor);
    return () => {
      observer?.disconnect();
      document.removeEventListener("scroll", reposition, true);
      window.removeEventListener("resize", position);
    };
  }, [anchor]);
  useLayoutEffect(() => {
    const previous = document.activeElement;
    const node = panel.current;
    node?.focus({ preventScroll: true });
    return () => {
      if (
        previous instanceof HTMLElement &&
        previous.isConnected &&
        node?.contains(document.activeElement)
      )
        previous.focus({ preventScroll: true });
    };
  }, []);
  useEffect(() => () => cancel.current?.(), []);
  useEffect(() => {
    if (stale) {
      cancel.current?.();
      setPending(false);
      if (!editedResult.current) {
        setOutput("");

        autoTranslate.current = false;
        ++saveTicket.current;
        setSaveFailed(false);
        setFellBack(true);
        setChoice(null);
        setStatus(0);
        if (
          !["en", "zh-Hans", "zh-Hant", "ja", "ko", "es", "pt"].includes(target)
        )
          setTarget("en");
      }
    }
  }, [stale, target]);
  const requestClose = useCallback(() => {
    if (editedResult.current || previousDraft || input !== initial)
      askToDiscard("close");
    else close();
  }, [previousDraft, input, initial, close, askToDiscard]);
  const lastContext = useRef(historyContext);
  useLayoutEffect(() => {
    if (historyContext === lastContext.current) return;
    lastContext.current = historyContext;
    requestClose();
  }, [historyContext, requestClose]);
  useEffect(() => {
    // AppSelect renders its menu in a portal outside the editor.
    function pickerOpen() {
      return panel.current?.querySelector('select[aria-expanded="true"]');
    }
    function escape(e: KeyboardEvent) {
      if (e.defaultPrevented || pickerOpen()) return;
      if (!applying && !e.isComposing && e.key === "Escape") {
        e.stopPropagation();
        if (discard) setConfirmation(null);
        else requestClose();
      }
    }
    function outside(e: PointerEvent) {
      if (pickerOpen()) return;
      if (!applying && !panel.current?.contains(e.target as Node))
        requestClose();
    }
    document.addEventListener("keydown", escape, true);
    document.addEventListener("pointerdown", outside, true);
    return () => {
      document.removeEventListener("keydown", escape, true);
      document.removeEventListener("pointerdown", outside, true);
    };
  }, [requestClose, applying, discard]);
  const translate = useCallback(
    (mode = 0) => {
      if (historyFull || stale || (online && mode !== 0)) return;
      cancel.current?.();
      setFellBack(false);
      setPending(true);
      clearResult();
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
          editedResult.current = false;
          setOutput(value);
        },
        true,
        online?.purpose,
        undefined,
        online?.relay_revision,
        online?.relay_slot,
      );
    },
    [input, target, online, stale, clearResult, historyFull],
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
      tabIndex={-1}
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
          onClick={requestClose}
        >
          {t("common.close")}
        </button>
      </div>
      {discard && (
        <div role="alert" className="flex flex-wrap items-center gap-2 text-sm">
          {confirmation === "replace"
            ? zh
              ? "替换原文并丢弃之前编辑的译文？"
              : "Replace the selection and discard previous edited translations?"
            : t("notes.discardPrompt")}
          <button
            type="button"
            className={button}
            ref={focusWithoutScroll}
            onClick={() => setConfirmation(null)}
          >
            {t("common.cancel")}
          </button>
          <button
            type="button"
            className={button}
            onClick={confirmation === "replace" ? replaceTranslation : close}
            disabled={confirmation === "replace" && stale}
          >
            {confirmation === "replace"
              ? zh
                ? "替换并丢弃"
                : "Replace and discard"
              : t("notes.discard")}
          </button>
        </div>
      )}
      {initial && (
        <fieldset disabled={applying || discard} className="space-y-2">
          <textarea
            aria-label={zh ? "原文" : "Source"}
            rows={2}
            readOnly={historyFull}
            value={input}
            className="block w-full resize-y rounded-md border bg-background p-2 text-sm"
            onChange={(e) => {
              cancel.current?.();
              setPending(false);
              autoTranslate.current = false;
              setInput(e.target.value);
              clearResult();
              setStatus(0);
            }}
          />
          <div className="flex flex-wrap items-center gap-1">
            <AppSelect
              disabled={historyFull || stale}
              aria-label={zh ? "目标语言" : "Target language"}
              className="rounded-md border bg-background p-1 text-xs"
              value={target}
              onChange={(e) => {
                if (stale || historyFull) return;
                cancel.current?.();
                setPending(false);
                autoTranslate.current = true;
                setTarget(e.target.value);
                clearResult();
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
              disabled={
                historyFull || loading || !input.trim() || pending || stale
              }
              onClick={() => translate()}
            >
              {pending ? "…" : zh ? "翻译" : "Translate"}
            </button>
            <AppSelect
              disabled={historyFull}
              aria-label={zh ? "翻译服务" : "Translation service"}
              title={
                choice && !stale
                  ? [choice.label, choice.host].join(" · ")
                  : undefined
              }
              className="ml-auto max-w-44 rounded-md border bg-background p-1 text-xs"
              value={
                stale
                  ? "stale"
                  : (online?.purpose.selection.provider ?? "system")
              }
              onChange={(e) => {
                cancel.current?.();
                setPending(false);
                clearResult();
                setStatus(0);
                const next = options?.choices.find(
                  (c) =>
                    c.request.online.purpose.selection.provider ===
                    e.target.value,
                );
                autoTranslate.current = true;
                setChoice(next ?? null);
                persistService(next);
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
                  {c.host !== c.label ? " · " + c.host : ""}
                </option>
              ))}
            </AppSelect>
            {fellBack && !choice && (
              <p role="status">
                {zh
                  ? "服务已移除。点击翻译以使用 Apple 本机翻译。"
                  : "Service removed. Press Translate to retry with Apple on device."}
              </p>
            )}
            {options?.loadFailed && (
              <div role="alert" className="text-xs">
                {zh ? "无法读取翻译偏好。" : "Could not load preferences. "}
                {!stale &&
                  (choice
                    ? (zh ? "所选文字将发送至 " : "Selected text is sent to ") +
                      choice.host
                    : zh
                      ? "使用本机翻译。"
                      : "Using on-device translation.")}
                <button className={button} onClick={retry}>
                  {t("common.retry")}
                </button>
              </div>
            )}
            {saveFailed && (
              <div role="alert" className="text-xs">
                {zh ? "未能保存翻译服务" : "Could not save service"}
                {!stale && options && (
                  <button
                    type="button"
                    className={button}
                    onClick={() => persistService(choice)}
                  >
                    {t("common.retry")}
                  </button>
                )}
              </div>
            )}
            {choice && (
              <div className="w-full break-all text-xs text-muted-foreground">
                {stale
                  ? zh
                    ? "服务已变更。请先复制修改后的译文，再选择 Apple 本机翻译或其他服务。"
                    : "Service changed. Copy any edits before choosing Apple on device or another service."
                  : (zh ? "翻译服务 · " : "Translation service · ") +
                    (choice.host === choice.label
                      ? choice.label
                      : choice.label + " · " + choice.host)}
              </div>
            )}
          </div>
          <textarea
            aria-label={zh ? "结果" : "Result"}
            rows={3}
            disabled={pending}
            value={output}
            className="block w-full resize-y rounded-md border bg-muted/35 p-2 text-sm"
            onChange={(e) => {
              autoTranslate.current = false;
              editedResult.current = true;
              setOutput(e.target.value);
            }}
          />
        </fieldset>
      )}
      {historyFull && (
        <p role="alert">
          {zh
            ? "编辑记录已满。请复制记录后重新打开。"
            : "Edit history is full. Copy your edits and reopen the panel."}
        </p>
      )}
      {previousDraft && (
        <details className="my-2 text-sm">
          <summary className="cursor-pointer">
            {zh ? "已编辑的译文" : "Previous edited translations"}
          </summary>
          <textarea
            readOnly
            className="w-full rounded border bg-background p-2"
            aria-label={zh ? "已编辑的译文" : "Previous edited translations"}
            value={previousDraft}
            onFocus={(event) => event.currentTarget.select()}
          />
        </details>
      )}
      {copyStatus === "failed" && (
        <p role="alert" className="my-2 text-xs text-destructive">
          {t("common.copyFailed")}
        </p>
      )}
      {status !== 0 && (
        <div role="alert" className="my-2 text-xs">
          {status < 0 ? (
            zh ? (
              "原选区已变更，请重新选中文字。"
            ) : (
              "Selection changed. Select the original text again."
            )
          ) : status === 2 ? (
            <button
              disabled={historyFull || applying || discard || pending}
              className={button}
              onClick={() => translate(2)}
            >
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
            disabled={!output || pending || discard}
            onClick={() =>
              void copy(() => navigator.clipboard.writeText(output))
            }
          >
            {t("common.copy")}
          </button>
          <span role="status" className="self-center text-xs">
            {copyStatus === "copied" ? t("common.copied") : null}
          </span>
          {apply && (
            <button
              className="rounded-md bg-primary px-3 py-1.5 text-xs text-primary-foreground disabled:opacity-40"
              disabled={
                discard ||
                stale ||
                !output.trim() ||
                output === initial ||
                pending ||
                applying
              }
              onClick={() => {
                if (previousDraft) askToDiscard("replace");
                else replaceTranslation();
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
const historyAuthScope = (s: ReturnType<typeof useAuth.getState>) =>
  JSON.stringify([s.user?.id, s.generation]);
const historyChatScope = (s: ReturnType<typeof useChat.getState>) =>
  JSON.stringify([s.myAccountId, s.runEpoch, s.identityEpoch]);
type HistorySurface = {
  surface: React.RefObject<HTMLElement | null>;
  context?: string;
  enabled?: boolean;
};
export function HistorySelectionAction(props: HistorySurface) {
  const auth = useAuth(historyAuthScope);
  const chat = useChat(historyChatScope);
  const scope = JSON.stringify([auth, chat]);
  return <ScopedHistorySelection key={scope} scope={scope} {...props} />;
}

function ScopedHistorySelection({
  surface,
  scope,
  context,
  enabled = true,
}: HistorySurface & { scope: string }) {
  const { t } = useTranslation();
  const [selection, setSelection] = useState<{
    text: string;
    left: number;
    top: number;
    range: Range;
    owner: Element;
    messageCopy: boolean;
  }>();
  const [authorized, authorize] = useState<string>();
  const [open, setOpen] = useState(false);
  const button = useRef<HTMLButtonElement>(null);
  useEffect(() => {
    const root = surface.current;
    if (!root || open || !enabled) return;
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
      if (!text.trim() || text.length > 4000) return clear();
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
  }, [surface, open, enabled, context]);
  useLayoutEffect(() => {
    if (!open) setSelection(undefined);
  }, [context, enabled, open]);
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
        onClick={(event) => {
          const auth = useAuth.getState();
          const chat = useChat.getState();
          if (
            scope !==
            JSON.stringify([historyAuthScope(auth), historyChatScope(chat)])
          )
            return setSelection(undefined);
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
          authorize(
            event.altKey
              ? "null"
              : (button.current?.dataset.recipient ?? "null"),
          );
          setOpen(true);
        }}
      />
      {open && (
        <SelectionPanel
          anchor={button.current}
          authorized={authorized}
          initial={selection.text}
          historyContext={context}
          close={() => {
            const owner = selection.owner;
            if (
              owner instanceof HTMLElement &&
              surface.current?.contains(owner)
            ) {
              const temporary = !owner.hasAttribute("tabindex");
              if (temporary) owner.tabIndex = -1;
              owner.focus({ preventScroll: true });
              if (temporary) {
                const restore = () => {
                  if (owner.getAttribute("tabindex") === "-1")
                    owner.removeAttribute("tabindex");
                };
                if (document.activeElement === owner)
                  owner.addEventListener("blur", restore, { once: true });
                else restore();
              }
            }
            setOpen(false);
            setSelection(undefined);
          }}
        />
      )}
    </>,
    document.body,
  );
}
