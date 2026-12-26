import { DisclosureSummary } from "@/components/ui/disclosure-summary";
import { PersonalStatus } from "./PersonalStatus";
import { useAccountProfiles } from "@/store/accountProfiles";
import { useEffect, useId, useRef, useState } from "react";
import { useTranslation } from "react-i18next";
import { QRCodeSVG } from "./chatViews";
import { Button } from "@/components/ui/button";
import {
  accountProfile,
  type AccountProfileView,
} from "@/lib/api/accountProfile";
import { errorMessage } from "@/lib/error";
import { captureRuntimeOwner } from "@/store/ownership";
import { useAuth } from "@/store/auth";

/** Ordinary public profile; account verification stays in the contact dialog. */
export function AccountProfilePanel({
  accountId,
  own = false,
  onBioState,
}: {
  accountId: string;
  own?: boolean;
  onBioState?: (state: "busy" | "dirty" | "clean") => void;
}) {
  const { t } = useTranslation();
  const owner = useAuth((s) => s.user?.id);
  const sessionGeneration = useAuth((s) => s.generation);
  const runtimeEpoch = useAccountProfiles((state) => state.epoch);
  const cachedProfile = useAccountProfiles(
    (state) => state.profiles[accountId],
  );
  const [profile, setProfile] = useState<AccountProfileView | null>(null);
  const [conflict, setConflict] = useState(false);
  const lastSnapshot = useRef<AccountProfileView | null | undefined>(undefined);
  const [bio, setBio] = useState("");
  const [loading, setLoading] = useState(true);
  const [operation, setOperation] = useState<"copy" | "save" | null>(null);
  const busy = operation !== null;
  const draftScope = useRef("");
  const [loadError, setLoadError] = useState<string | null>(null);
  const loadFailed = loadError !== null;
  const [error, setError] = useState<string | null>(null);
  const [message, setMessage] = useState("");
  const [reload, setReload] = useState(0);
  const generation = useRef(0);
  const bioLimitId = useId();
  const bioBytes = new TextEncoder().encode(bio).length;
  const bioTooLong = bioBytes > 2048;
  useEffect(() => {
    const epoch = ++generation.current;
    const lease = captureRuntimeOwner();
    const current = () => generation.current === epoch && lease.current();
    const scope = JSON.stringify([owner, sessionGeneration, accountId, own]);
    const preserve = own && draftScope.current === scope;
    draftScope.current = scope;
    if (!preserve) {
      setConflict(false);
      setProfile(null);
      setBio("");
    }
    setError(null);
    setMessage("");
    setOperation(null);
    setLoading(true);
    setLoadError(null);
    if (owner && accountId) {
      void useAccountProfiles
        .getState()
        .load(accountId)
        .then((value) => {
          if (!current()) return;
          if (preserve) return; // Reconcile this snapshot with any draft below.
          setProfile(value);
          setBio(value?.bio ?? "");
        })
        .catch((e) => {
          if (current()) {
            setLoadError(errorMessage(e));
          }
        })
        .finally(() => {
          if (current()) setLoading(false);
        });
    } else setLoading(false);
    return () => {
      generation.current = epoch + 1;
    };
  }, [owner, sessionGeneration, runtimeEpoch, accountId, reload, own]);
  useEffect(() => {
    if (
      cachedProfile === undefined ||
      loading ||
      busy ||
      lastSnapshot.current === cachedProfile
    )
      return;
    lastSnapshot.current = cachedProfile;
    if (own && cachedProfile?.bio !== profile?.bio) {
      const dirty = bio !== (profile?.bio ?? "");
      if (!dirty) setBio(cachedProfile?.bio ?? "");
      setConflict(dirty && bio !== (cachedProfile?.bio ?? ""));
      setMessage("");
    }
    setProfile(cachedProfile);
  }, [cachedProfile, own, profile, bio, loading, busy]);
  const run = async (
    action: () => Promise<void>,
    success: string,
    onSuccess?: () => void,
  ) => {
    const lease = captureRuntimeOwner();
    const epoch = generation.current;
    if (!owner || owner !== lease.owner || busy || loading) return;
    const current = () => generation.current === epoch && lease.current();
    setOperation(onSuccess ? "save" : "copy");
    setError(null);
    setMessage("");
    try {
      await action();
      if (current()) {
        onSuccess?.();
        setMessage(success);
      }
    } catch (e) {
      if (current()) setError(errorMessage(e));
    } finally {
      if (current()) setOperation(null);
    }
  };
  useEffect(() => {
    onBioState?.(
      busy ? "busy" : bio !== (profile?.bio ?? "") ? "dirty" : "clean",
    );
  }, [busy, bio, profile, onBioState]);
  const date =
    profile?.created_at_ms == null ? null : new Date(profile.created_at_ms);
  const dateLabel =
    date && Number.isFinite(date.getTime())
      ? date.toLocaleDateString()
      : t("accountProfile.unknown");
  return (
    <section
      className="min-w-0 space-y-3 border-t pt-4"
      aria-label={t("accountProfile.details")}
      data-testid="account-profile-panel"
    >
      {own && (
        <PersonalStatus
          key={JSON.stringify([owner, sessionGeneration, accountId])}
          accountId={accountId}
          own
          mode="profile"
        />
      )}
      {loading ? (
        <p role="status" className="text-sm text-muted-foreground">
          {t("accountProfile.loading")}
        </p>
      ) : (
        <>
          <div
            className="space-y-3 text-sm"
            data-testid="account-profile-details"
          >
            {!own && !loadFailed && (
              <PersonalStatus accountId={accountId} own={own} mode="profile" />
            )}
            {own ? (
              <>
                <label className="block space-y-1 text-xs font-medium">
                  {t("accountProfile.about")}
                  <textarea
                    aria-label={t("accountProfile.about")}
                    className="min-h-20 w-full rounded-md border bg-background px-3 py-2 text-sm focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring"
                    value={bio}
                    disabled={busy || loadFailed}
                    maxLength={2048}
                    aria-invalid={bioTooLong}
                    aria-describedby={bioTooLong ? bioLimitId : undefined}
                    onChange={(e) => {
                      setBio(e.target.value);
                      setMessage("");
                    }}
                  />
                </label>
                {conflict && bio !== (profile?.bio ?? "") && (
                  <div role="alert" className="space-y-1 text-xs">
                    <p>{t("profile.bioChanged")}</p>
                    <p className="whitespace-pre-wrap [overflow-wrap:anywhere]">
                      {profile?.bio}
                    </p>
                    <Button
                      size="sm"
                      variant="outline"
                      disabled={busy}
                      onClick={() => {
                        setBio(profile?.bio ?? "");
                        setConflict(false);
                      }}
                    >
                      {t("profile.discard")}
                    </Button>
                  </div>
                )}
                {bioTooLong && (
                  <p
                    id={bioLimitId}
                    role="alert"
                    className="text-xs text-destructive"
                  >
                    {t("accountProfile.bioTooLong", {
                      count: bioBytes,
                      max: 2048,
                    })}
                  </p>
                )}
                <Button
                  size="sm"
                  aria-label={[
                    t("common.save"),
                    t("accountProfile.about"),
                  ].join(" ")}
                  disabled={
                    busy ||
                    loadFailed ||
                    bioTooLong ||
                    bio === (profile?.bio ?? "")
                  }
                  onClick={() =>
                    void run(
                      () => accountProfile.saveBio(owner!, bio),
                      t("accountProfile.saved"),
                      () => {
                        setConflict(false);
                        setProfile((previous) =>
                          previous
                            ? { ...previous, bio }
                            : {
                                account_id: accountId,
                                display_name: "",
                                bio,
                                created_at_ms: null,
                              },
                        );
                      },
                    )
                  }
                >
                  {operation === "save"
                    ? t("accountProfile.saving")
                    : t("common.save")}
                </Button>
              </>
            ) : profile?.bio ? (
              <div className="space-y-1">
                <h3 className="text-xs font-medium text-muted-foreground">
                  {t("accountProfile.about")}
                </h3>
                <p className="whitespace-pre-wrap [overflow-wrap:anywhere]">
                  {profile.bio}
                </p>
              </div>
            ) : null}
            <dl>
              <dt className="text-xs text-muted-foreground">
                {t("accountProfile.created")}
              </dt>
              <dd className="mt-1">{dateLabel}</dd>
            </dl>
          </div>
        </>
      )}
      <details className="text-sm">
        <DisclosureSummary className="cursor-pointer py-1 font-medium">
          {t("accountProfile.accountId")}
        </DisclosureSummary>
        <div className="mt-2 space-y-2">
          <p className="select-text break-all font-mono text-xs">{accountId}</p>
          <div className="w-fit rounded-md bg-white p-3">
            <QRCodeSVG
              value={accountId}
              size={132}
              title={t("accountProfile.qrCode")}
            />
          </div>
          <Button
            size="sm"
            variant="outline"
            disabled={busy || loading || !owner}
            onClick={() =>
              void run(
                () => navigator.clipboard.writeText(accountId),
                t("accountProfile.copied"),
              )
            }
          >
            {t("accountProfile.copyId")}
          </Button>
        </div>
      </details>
      {message && (
        <p role="status" className="text-xs text-muted-foreground">
          {message}
        </p>
      )}
      {error && (
        <p
          role="alert"
          className="text-sm text-destructive [overflow-wrap:anywhere]"
        >
          {error}
        </p>
      )}
      {loadFailed && (
        <div className="space-y-2">
          <p
            role="alert"
            className="text-sm text-destructive [overflow-wrap:anywhere]"
          >
            {loadError}
          </p>
          <Button
            disabled={busy}
            size="sm"
            variant="outline"
            onClick={() => setReload((value) => value + 1)}
          >
            {t("accountProfile.retry")}
          </Button>
        </div>
      )}
    </section>
  );
}
