import { DiscardProfileChanges } from "./PersonalStatus";
import { DeviceName } from "./DeviceName";
import { AccountProfilePanel } from "./AccountProfilePanel";
import { useEffect, useState, useRef } from "react";
import { Check, Loader2, Pencil, X } from "lucide-react";
import { useTranslation } from "react-i18next";
import {
  Dialog,
  DialogContent,
  DialogDescription,
  DialogHeader,
  DialogTitle,
} from "@/components/ui/dialog";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import { AvatarEditMenu } from "@/components/identity/AvatarEditMenu";
import { IdentityGlyph } from "@/components/identity/IdentityGlyph";
import { shortId } from "@/lib/format";
import { useAuth } from "@/store/auth";
import { useChat } from "@/store/chat";

/**
 * ProfileDialog — the user's own "profile card", opened by clicking their avatar/name in
 * the sidebar (the WeChat/Telegram pattern: tap yourself → a profile where you change your
 * photo and name). Avatar editing reuses {@link AvatarEditMenu}; the name is edited inline
 * via `useAuth.rename`. The login username and account id are shown read-only — they're the
 * stable identity. The device name is scoped to this installation.
 */
export function ProfileDialog({
  open,
  onOpenChange,
}: {
  open: boolean;
  onOpenChange: (open: boolean) => void;
}) {
  const { t } = useTranslation();
  const user = useAuth((s) => s.user);
  const rename = useAuth((s) => s.rename);
  const myId = useChat((s) => s.myId);
  const myAccountId = useChat((s) => s.myAccountId);

  const username = user?.username ?? "";
  const displayName = user?.display_name || username;
  // Same seed the sidebar uses, so the photo/glyph matches everywhere.
  const seed = myAccountId || myId || username;

  const [bioState, setBioState] = useState<"busy" | "dirty" | "clean">("clean");
  const [discard, setDiscard] = useState(false);
  const nameEditor = useRef<HTMLDivElement>(null);
  const nameButton = useRef<HTMLButtonElement>(null);
  const wasEditing = useRef(false);
  const [editing, setEditing] = useState(false);
  const [draft, setDraft] = useState(displayName);
  const [busy, setBusy] = useState(false);
  const [saveFailed, setSaveFailed] = useState(false);

  useEffect(() => {
    if (open && wasEditing.current && !editing) nameButton.current?.focus();
    wasEditing.current = editing;
  }, [open, editing]);
  useEffect(() => {
    setDiscard(false);
    setBioState("clean");
  }, [open, myAccountId]);
  const [originalName, setOriginalName] = useState(displayName);
  const nameChanged = editing && draft !== originalName;
  useEffect(() => {
    setEditing(false);
    setSaveFailed(false);
  }, [open, user?.id, myAccountId]);

  const save = async () => {
    if (busy) return;
    const next = draft.trim();
    if (!next) return;
    if (next === displayName) {
      setEditing(false);
      return;
    }
    setSaveFailed(false);
    setBusy(true);
    const ok = await rename(next);
    setBusy(false);
    if (ok) setEditing(false);
    else setSaveFailed(true);
  };

  return (
    <Dialog
      open={open}
      onOpenChange={(next) => {
        if (!next && (busy || bioState === "busy")) return;
        if (!next && (bioState === "dirty" || nameChanged)) setDiscard(true);
        else onOpenChange(next);
      }}
    >
      <DialogContent
        onEscapeKeyDown={(event) => {
          if (editing && nameEditor.current?.contains(document.activeElement)) {
            event.preventDefault();
            if (!busy) setEditing(false);
          }
        }}
        className="max-h-[85dvh] max-w-sm overflow-y-auto"
        data-testid="profile-dialog"
      >
        <DialogHeader>
          <DialogTitle>{t("profile.title")}</DialogTitle>
          <DialogDescription>{t("profile.description")}</DialogDescription>
        </DialogHeader>

        <div className="flex flex-col items-center gap-4 py-1">
          {/* Editable avatar — click to set a photo / pick from the gallery / remove. */}
          <AvatarEditMenu
            id={seed}
            ariaLabel={t("avatar.editOwn")}
            category="personal"
          >
            <IdentityGlyph seed={seed} size={96} title={displayName} />
          </AvatarEditMenu>

          {/* Editable display name (nickname). */}
          {editing ? (
            <div
              ref={nameEditor}
              className="flex w-full max-w-[18rem] items-center gap-1.5"
            >
              <Input
                autoFocus
                data-testid="profile-name-input"
                value={draft}
                readOnly={busy}
                maxLength={50}
                autoComplete="off"
                spellCheck={false}
                aria-describedby={saveFailed ? "profile-name-error" : undefined}
                onChange={(e) => {
                  setDraft(e.target.value);
                  setSaveFailed(false);
                }}
                onKeyDown={(e) => {
                  if (
                    e.nativeEvent.isComposing ||
                    e.nativeEvent.keyCode === 229 ||
                    e.repeat
                  )
                    return;
                  if (e.key === "Enter") void save();
                }}
                className="h-9 text-center"
                aria-label={t("profile.displayName")}
              />
              <Button
                size="icon"
                variant="ghost"
                disabled={busy || !draft.trim()}
                aria-busy={busy}
                onClick={() => void save()}
                data-testid="profile-name-save"
                aria-label={[t("common.save"), t("profile.displayName")].join(
                  " ",
                )}
              >
                {busy ? (
                  <Loader2 className="size-4 animate-spin" />
                ) : (
                  <Check className="h-4 w-4" />
                )}
              </Button>
              <Button
                size="icon"
                variant="ghost"
                disabled={busy}
                onClick={() => setEditing(false)}
                aria-label={t("common.cancel")}
              >
                <X className="h-4 w-4" />
              </Button>
            </div>
          ) : (
            <button
              type="button"
              ref={nameButton}
              data-testid="profile-name"
              onClick={() => {
                setSaveFailed(false);
                setOriginalName(displayName);
                setDraft(displayName);
                setEditing(true);
              }}
              className="group inline-flex max-w-full min-w-0 items-center gap-1.5 rounded-md px-2 py-1 hover:bg-accent"
              title={t("profile.editName")}
            >
              <span
                data-testid="profile-name-text"
                className="min-w-0 font-display text-lg font-semibold tracking-tight [overflow-wrap:anywhere]"
              >
                {displayName}
              </span>
              <Pencil
                aria-hidden="true"
                className="size-3.5 shrink-0 text-muted-foreground opacity-60 group-hover:opacity-100 group-focus-visible:opacity-100"
              />
              <span className="sr-only">{t("profile.editName")}</span>
            </button>
          )}

          {nameChanged && !busy && (
            <p className="text-xs text-muted-foreground">
              {t("profile.pendingName")}
            </p>
          )}
          {busy && (
            <p role="status" className="text-xs text-muted-foreground">
              {t("accountProfile.saving")}
            </p>
          )}
          {editing && !busy && originalName !== displayName && (
            <p role="alert" className="text-sm [overflow-wrap:anywhere]">
              {t("profile.changedElsewhere", { name: displayName })}
            </p>
          )}
          {editing && saveFailed && (
            <p
              id="profile-name-error"
              role="alert"
              className="text-sm text-destructive"
            >
              {t("profile.saveNameFailed")}
            </p>
          )}
          {/* Read-only identity — the stable handle + account fingerprint. The username is
              the LOGIN credential (the nickname above is not), so it's labelled and hinted
              explicitly: users must not think they sign in with their display name. */}
          <dl className="w-full space-y-2 rounded-lg border p-3 text-sm">
            <div className="flex items-center justify-between gap-3">
              <dt className="text-muted-foreground">{t("profile.username")}</dt>
              <dd
                data-testid="profile-username"
                className="select-text truncate font-mono text-xs font-semibold"
                title={username}
              >
                {username}
              </dd>
            </div>
            {myAccountId && (
              <div className="flex items-center justify-between gap-3">
                <dt className="text-muted-foreground">
                  {t("profile.accountId")}
                </dt>
                <dd className="truncate font-mono text-xs" title={myAccountId}>
                  {shortId(myAccountId, 12)}
                </dd>
              </div>
            )}
            <p className="border-t pt-2 text-xs leading-relaxed text-muted-foreground">
              {t("profile.usernameHint")}
            </p>
          </dl>
        </div>
        {open && user && myId && (
          <DeviceName
            key={user.id + ":" + myId}
            owner={user.id}
            device={myId}
          />
        )}
        {open && myAccountId && (
          <AccountProfilePanel
            key={`${user?.id}:${myAccountId}`}
            onBioState={setBioState}
            accountId={myAccountId}
            own
          />
        )}
        <DiscardProfileChanges
          discard={discard}
          setDiscard={setDiscard}
          onDiscard={() => onOpenChange(false)}
        />
      </DialogContent>
    </Dialog>
  );
}
