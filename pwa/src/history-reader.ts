import { borrowDatabase, releaseDatabase } from "./device.js";
import { archivePage, storageKey, type Inbox } from "./message-storage.js";
import type { Contact } from "./recipient.js";
type Refs = NonNullable<Inbox["archive"]>;

// Explicit local search only. Keep matching references, never an extra
// plaintext history index. Invalidate in-flight reads on navigation.
export function historyReader(
  t: Translate,
  current: () => Contact | undefined,
) {
  const dialog = document.querySelector<HTMLDialogElement>("#older-history")!;
  const open = document.getElementById("read-older")!;
  const close = document.getElementById("close-older")!;
  const search = document.querySelector<HTMLInputElement>("#archive-term")!;
  const form = document.querySelector<HTMLFormElement>("#archive-search")!;
  const list = document.getElementById("older-list")!;
  const status = document.getElementById("older-status")!;
  const older = document.querySelector<HTMLButtonElement>("#older-page")!;
  const newer = document.querySelector<HTMLButtonElement>("#newer-page")!;
  let refs: Refs = [],
    visit = 0;
  close.onclick = () => dialog.close();
  function reset() {
    visit++;
    list.replaceChildren();
    search.value = "";
    older.onclick = newer.onclick = form.onsubmit = search.oninput = null;
  }
  dialog.onclose = () => {
    if (!dialog.open) reset();
  };
  open.onclick = () => {
    const owner = current(),
      snapshot = refs;
    if (!owner || !snapshot.length) return;
    reset();
    close.setAttribute("aria-label", t("Close", "关闭"));
    search.placeholder = t("Search earlier messages", "搜索本机较早消息");
    search.setAttribute("aria-label", search.placeholder);
    dialog.showModal();
    async function read(page: number, selected?: Refs, term = "") {
      const token = ++visit;
      const valid = () => token === visit && dialog.open && owner === current();
      list.replaceChildren();
      older.disabled = newer.disabled = true;
      status.textContent = t("Loading…", "读取中…");
      try {
        const db = await borrowDatabase();
        try {
          const key = await storageKey(db);
          if (!selected && term) {
            selected = [];
            for (
              let start = 0;
              start < snapshot.length && valid();
              start += 32
            ) {
              const batch = snapshot.slice(start, start + 32);
              const rows = await archivePage(db, key, batch);
              rows.forEach((row, i) => {
                if (row.text.normalize().toLocaleLowerCase().includes(term))
                  selected!.push(batch[i]);
              });
            }
          }
          if (!valid()) return;
          const matches = selected ?? snapshot;
          if (!matches.length) {
            status.textContent = t("No matches", "无匹配消息");
            return;
          }
          const end = matches.length - page * 32;
          const rows = await archivePage(
            db,
            key,
            matches.slice(Math.max(0, end - 32), end),
          );
          if (!valid()) return;
          for (const row of rows) {
            const li = document.createElement("li"),
              info = document.createElement("small");
            info.textContent =
              (row.own || row.outgoing ? t("You", "我") : owner!.name) +
              " · " +
              new Date(row.clock).toLocaleString();
            li.append(info, document.createTextNode(row.text));
            list.append(li);
          }
          list.scrollTop = list.scrollHeight;
          older.disabled = end <= 32;
          newer.disabled = page === 0;
          older.onclick = () => void read(page + 1, matches);
          newer.onclick = () => void read(page - 1, matches);
          status.textContent =
            page + 1 + " / " + Math.ceil(matches.length / 32);
        } finally {
          releaseDatabase(db);
        }
      } catch {
        if (valid())
          status.textContent = t(
            "Reopen history to retry.",
            "请重新打开历史记录。",
          );
      }
    }
    form.onsubmit = (e) => {
      e.preventDefault();
      void read(
        0,
        undefined,
        search.value.trim().normalize().toLocaleLowerCase(),
      );
    };
    search.oninput = () => {
      if (!search.value) void read(0);
    };
    void read(0);
  };
  return {
    update(next: Refs | undefined, opening: boolean) {
      if (opening) dialog.close();
      refs = next ?? [];
      open.hidden = !refs.length;
    },
  };
}
