import { useEffect, useRef, useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import { open, save } from "@tauri-apps/plugin-dialog";
import { useTranslation } from "react-i18next";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import { errorMessage } from "@/lib/error";

interface Props {
  owner: string;
  working: (busy: boolean) => void;
  onDone: (mode: "backup" | "recover", path: string) => void;
  onClose: () => void;
}

export function DriveBackup({ owner, working, onDone, onClose }: Props) {
  const { t } = useTranslation();
  const [mode, choose] = useState<"backup" | "recover">();
  const [key, setKey] = useState("");
  const [saved, confirm] = useState(false);
  const [error, fail] = useState("");
  const visit = useRef(Symbol());
  useEffect(() => {
    return () => {
      visit.current = Symbol();
    };
  }, []);
  async function create() {
    const started = visit.current;
    working(true);
    fail("");
    try {
      const result = await invoke<{ recovery_key: string }>("owner_drive", {
        owner,
        action: { op: "generateKey" },
      });
      if (started !== visit.current) return;
      setKey(result.recovery_key);
      choose("backup");
    } catch (e) {
      fail(errorMessage(e));
    } finally {
      working(false);
    }
  }
  async function run() {
    const started = visit.current;
    if (!key.trim() || !mode || (mode === "backup" && !saved)) return;
    working(true);
    fail("");
    try {
      const path =
        mode === "backup"
          ? await save({ defaultPath: "mesh-drive.mtdrive" })
          : await open({ directory: false, multiple: false });
      if (!path || started !== visit.current) return;
      await invoke("owner_drive", { owner, action: { op: mode, path, key } });
      // Once dispatched, the operation belongs to this owner even while hidden.
      setKey("");
      onDone(mode, path);
    } catch (e) {
      fail(errorMessage(e));
    } finally {
      working(false);
    }
  }
  return (
    <section className="grid gap-3 p-2 text-sm">
      <p>{t("meshDrive.backupInfo")}</p>
      {mode === "backup" && (
        <>
          <code className="select-text break-all rounded-md bg-muted p-3">
            {key}
          </code>
          <label className="flex gap-2">
            <input
              type="checkbox"
              checked={saved}
              onChange={(e) => confirm(e.target.checked)}
            />
            {t("meshDrive.keySaved")}
          </label>
        </>
      )}
      {mode === "recover" && (
        <Input
          type="password"
          autoComplete="off"
          spellCheck={false}
          maxLength={128}
          aria-label={t("meshDrive.key")}
          placeholder={t("meshDrive.key")}
          value={key}
          onChange={(e) => setKey(e.target.value)}
        />
      )}
      <div className="flex flex-wrap gap-2">
        {mode ? (
          <Button
            size="sm"
            disabled={!key.trim() || (mode === "backup" && !saved)}
            onClick={() => void run()}
          >
            {t("meshDrive." + mode)}
          </Button>
        ) : (
          <>
            <Button size="sm" onClick={() => void create()}>
              {t("meshDrive.backup")}
            </Button>
            <Button
              size="sm"
              variant="outline"
              onClick={() => {
                fail("");
                choose("recover");
              }}
            >
              {t("meshDrive.recover")}
            </Button>
          </>
        )}
        <Button size="sm" variant="ghost" onClick={onClose}>
          {t("meshDrive.cancel")}
        </Button>
      </div>
      {error && <p role="alert">{error}</p>}
    </section>
  );
}
