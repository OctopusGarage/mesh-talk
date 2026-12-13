// Runtime assertions against the owned native webview, real CLI, and read-only
// production observations. This module does not replace any application IPC.
import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import { setTimeout as delay } from "node:timers/promises";
import { randomBytes } from "node:crypto";
import { mkdir, readFile, writeFile } from "node:fs/promises";
import { join } from "node:path";
import { waitForProcessGroup } from "../validation/stage.mjs";

// The caller creates a private POSIX session for the Linux WebView host.
export async function retireNativeAppGroup(pid, graceMs = 10000) {
  assert.ok(Number.isSafeInteger(pid) && pid > 1);
  const signal = value => {
    try { process.kill(-pid, value); }
    catch (error) { if (error.code !== "ESRCH") throw error; }
  };
  signal("SIGTERM");
  if (await waitForProcessGroup(pid, { attempts: 100, timeoutMs: graceMs })) return;
  signal("SIGKILL");
  assert.ok(await waitForProcessGroup(pid), `Native application process group ${pid} did not retire`);
}

export function writeChildCommand(child, text) {
  return new Promise((resolve, reject) => {
    const stream = child.stdin;
    if (!stream || stream.destroyed || !stream.writable || stream.writableEnded) {
      reject(new Error("Owned child stdin is not writable"));
      return;
    }
    stream.once("error", reject);
    try {
      stream.write(text, error => {
        if (error) reject(error);
        else { stream.removeListener("error", reject); resolve(); }
      });
    } catch (error) { reject(error); }
  });
}

/** Keep attachment output inside the disposable profile, independent of OS home folders. */
export async function prepareNativeDownloadFixture({ fixture, owner, invoke }) {
  assert.ok(owner, "native download setup requires the signed-in fixture owner");
  const directory = join(fixture, "downloads");
  await mkdir(directory, { recursive: true });
  const expectedAccount = await invoke("account_id", {});
  assert.match(typeof expectedAccount === "string" ? expectedAccount : "", /^[0-9a-f]{32}$/, "native download setup requires the current account");
  const settings = await invoke("get_app_settings", { owner });
  await invoke("set_app_settings", { owner, expectedAccount, settings: { ...settings, download_dir: directory }, patch: { download_dir: directory } });
  assert.equal((await invoke("get_app_settings", { owner })).download_dir, directory, "production settings retain the owned download directory");
  return directory;
}

/** Failure-only observations; requests retain the native driver's existing bounds. */
export async function attachmentFailureContext(c, { senderDevice, fileName, outputOffset }) {
  const metadata = rows => rows.slice(-50).map(({ id, from_me, file }) => ({
    id, from_me, file: file ? { file_conv: file.file_conv, name: file.name?.slice(0, 256), size: file.size, media: file.media } : undefined,
  }));
  const reads = [
    ["my_id", {}], ["account_id", {}], ["diag_get_peers", {}],
    ["history", { peer: senderDevice, limit: 50 }],
    ["account_history", { account: c.account, limit: 50 }],
  ];
  const snapshot = Object.fromEntries(await Promise.all(reads.map(async ([name, args]) => {
    try {
      const value = await c.observe(name, args);
      return [name, name.endsWith("history") ? metadata(value)
        : name === "diag_get_peers" ? value.slice(0, 32).map(({ user_id, account_id, ip, tcp_port, last_seen_secs }) => ({ user_id, account_id, ip, tcp_port, last_seen_secs })) : value];
    } catch { return [name, { observationFailed: true }]; }
  })));
  const output = c.peer.output.slice(Math.max(outputOffset, c.peer.output.length - 8192));
  return { ...snapshot, expected: { senderDevice, recipientDevice: c.userId, senderAccount: c.account, fileName },
    send: { accepted: output.split(/\r?\n/u).some((line) => line === `file queued for ${c.userId}` || line === `file sent to ${c.userId}`), failed: /(?:^|\n)file send failed:/u.test(output) } };
}

/** A successful automatic export is durable evidence even after transient chunks retire. */
export async function verifyNativeAttachmentDownload(c, path, expected) {
  return c.until("incoming attachment exact decrypted download bytes available", async () => {
    let actual;
    try { actual = await readFile(path); }
    catch (error) { if (error.code === "ENOENT") return false; throw error; }
    assert.deepEqual(actual, expected, "native download must contain the complete original bytes");
    return true;
  });
}

export function nativeMessageContents(nonce) {
  return [`你好 🌍 café ${nonce}`, `first ${nonce}
second line
第三行`, `long-${nonce}-` + "mesh消息🙂 ".repeat(300) + `end-${nonce}`];
}

const nativeControlKeys = new Map([
  ["\uE004", "Tab"], ["\uE007", "Enter"], ["\uE00C", "Escape"],
  ["\uE00E", "PageUp"], ["\uE00F", "PageDown"],
]);

export function nativeControlKeyName(value) {
  return nativeControlKeys.get(value);
}

// The Linux fixture runs on its own X11 display. Verify the normalized client
// window immediately before a fresh xdotool invocation with an empty window stack.
// Intersect visible PID matches with the managed clients: GTK tooltips share the
// PID but are not the main window. Preserve GTK's raw child focus.
const linuxKeyScript = `
pid=$1
symbol=$2
set -f
validate_x11_ids() {
  ids_seen=' '
  ids_count=0
  for id in $1; do
    case "$id" in ''|0*|*[!0-9]*|???????????*) return 1;; esac
    [ "$id" -le 4294967295 ] || return 1
    case "$ids_seen" in *" $id "*) return 1;; esac
    ids_seen="$ids_seen$id "
    ids_count=$((ids_count + 1))
    [ "$ids_count" -le "$2" ] || return 1
  done
}
windows=$(xdotool search --onlyvisible --pid "$pid" --limit 33)
if ! validate_x11_ids "$windows" 32; then
  echo 'Malformed or over-budget X11 visible window list' >&2; exit 1
fi
# Format-32 values occupy native longs in xprop; 136 bytes observes 17 on LP64.
property=$(xprop -root -len 136 -notype -f _NET_CLIENT_LIST 32c '=$0+\\n' _NET_CLIENT_LIST)
case "$property" in _NET_CLIENT_LIST=*) ;; *) echo 'Missing X11 managed client list' >&2; exit 1;; esac
managed=$(printf '%s\\n' "$property" | cut -d= -f2- | tr ',' ' ')
if ! validate_x11_ids "$managed" 16; then
  echo 'Malformed or over-budget X11 managed client list' >&2; exit 1
fi
window=''
for candidate in $managed; do
  visible=false
  for shown in $windows; do
    if [ "$shown" = "$candidate" ]; then visible=true; fi
  done
  if [ "$visible" = true ] && [ "$(xdotool getwindowpid "$candidate" 2>/dev/null)" = "$pid" ]; then
    if [ -n "$window" ]; then echo 'Ambiguous owned X11 managed windows' >&2; exit 1; fi
    window=$candidate
  fi
done
if [ -z "$window" ]; then echo 'Missing owned X11 managed main window' >&2; exit 1; fi
if ! kill -0 "$pid" 2>/dev/null; then echo 'Owned X11 process is not live' >&2; exit 1; fi
if [ "$(xdotool getwindowpid "$window")" != "$pid" ]; then
  echo 'Owned X11 main window PID changed' >&2; exit 1
fi
if [ "$(xdotool getactivewindow)" != "$window" ]; then
  echo 'Owned X11 main window is not active' >&2; exit 1
fi
if [ "$(xdotool getwindowfocus)" != "$window" ]; then
  echo 'Owned X11 main window lacks keyboard focus' >&2; exit 1
fi
exec xdotool key --clearmodifiers "$symbol"`;

// Executed in the owned webview. Key release may land on BODY when keydown
// activates a control that unmounts. Observe this one key without retaining DOM.
function watchLinuxKey(owner, expectedKey) {
  window.__nativeLinuxKey?.stop();
  let phase = "pending";
  const observe = event => {
    if (!event.isTrusted || event.key !== expectedKey || phase === "invalid") return;
    if (event.type === "keydown" && !event.repeat && phase === "pending") phase = "pressed";
    else if (event.type === "keyup" && phase === "pressed") phase = "released";
    else phase = "invalid";
  };
  document.addEventListener("keydown", observe, true);
  document.addEventListener("keyup", observe, true);
  window.__nativeLinuxKey = {
    owner,
    get phase() { return phase; },
    stop() {
      document.removeEventListener("keydown", observe, true);
      document.removeEventListener("keyup", observe, true);
    },
  };
}

export async function sendNativeLinuxKey({ execute, until, input, current }, pid, key) {
  const symbol = new Map([["Enter", "Return"], ["Escape", "Escape"], ["Tab", "Tab"], ["PageUp", "Prior"], ["PageDown", "Next"]]).get(key);
  assert.ok(Number.isSafeInteger(pid) && pid > 0 && symbol, "supported owned Linux control key");
  const owner = randomBytes(8).toString("hex");
  let failure;
  try {
    await execute(`return (${watchLinuxKey}).apply(null,arguments);`, [owner, key]);
    assert.ok(current(), "native key requires its live application owner");
    await input("sh", ["-ec", linuxKeyScript, "native-key", String(pid), symbol]);
    const result = await until(`native ${key} press and release`, () => execute(
      "const w=window.__nativeLinuxKey;if(w?.owner!==arguments[0])return 'replaced';return w.phase==='pending'||w.phase==='pressed'?false:w.phase;",
      [owner],
    ), 10000);
    assert.equal(result, "released", `native ${key} requires exactly one press and release: ${result}`);
  } catch (error) {
    failure = error;
    throw error;
  } finally {
    try {
      await execute("const w=window.__nativeLinuxKey;if(w?.owner===arguments[0]){w.stop();delete window.__nativeLinuxKey;}", [owner]);
    } catch (error) {
      if (!failure) throw error;
    }
  }
}

// CI-only OS input, never DOM keyboard events. INPUT's union includes MOUSEINPUT
// so Marshal.SizeOf retains the native x64 40-byte layout (not keyboard-only 32).
const nativeWindowsControlKeys = new Map([
  ["\uE004", { vk: 9, extended: false }],
  ["\uE007", { vk: 13, extended: false }],
  ["\uE00C", { vk: 27, extended: false }],
  ["\uE00E", { vk: 33, extended: true }],
  ["\uE00F", { vk: 34, extended: true }],
]);
export function nativeWindowsKeyboardScript(pid, key) {
  const vk = nativeWindowsControlKeys.get(key)?.vk;
  const controls = [...nativeWindowsControlKeys.values()];
  const rejected = controls.map(control => `vk != ${control.vk}`).join(" && ");
  const extended = controls.filter(control => control.extended).map(control => `vk == ${control.vk}`).join(" || ");
  assert.ok(Number.isSafeInteger(pid) && pid > 0 && pid <= 0xffffffff, "owned Windows PID");
  assert.ok(vk, "allowlisted native control key");
  return `$ErrorActionPreference = 'Stop';
function Mark($phase) { [Console]::WriteLine('keyboard:' + $phase); [Console]::Out.Flush() }
Mark 'start';
Add-Type -TypeDefinition @'
using System;
using System.Runtime.InteropServices;
using System.Threading;
public static class NativeKeyboard {
  [StructLayout(LayoutKind.Sequential)] public struct KEYBDINPUT { public ushort wVk, wScan; public uint dwFlags, time; public UIntPtr dwExtraInfo; }
  [StructLayout(LayoutKind.Sequential)] public struct MOUSEINPUT { public int dx, dy; public uint mouseData, dwFlags, time; public UIntPtr dwExtraInfo; }
  [StructLayout(LayoutKind.Explicit)] public struct INPUTUNION { [FieldOffset(0)] public KEYBDINPUT ki; [FieldOffset(0)] public MOUSEINPUT mi; }
  [StructLayout(LayoutKind.Sequential)] public struct INPUT { public uint type; public INPUTUNION data; }
  [DllImport("user32.dll")] static extern IntPtr GetForegroundWindow();
  delegate bool EnumWindowsProc(IntPtr window, IntPtr state);
  [DllImport("user32.dll")] static extern bool EnumWindows(EnumWindowsProc callback, IntPtr state);
  [DllImport("user32.dll")] static extern bool IsWindowVisible(IntPtr window);
  [DllImport("user32.dll", CharSet=CharSet.Unicode)] static extern int GetClassName(IntPtr window, System.Text.StringBuilder name, int length);
  [DllImport("user32.dll")] static extern bool ShowWindowAsync(IntPtr window, int command);
  [DllImport("user32.dll", SetLastError=true)] static extern bool SetForegroundWindow(IntPtr window);
  [DllImport("kernel32.dll")] static extern void SetLastError(uint error);
  [StructLayout(LayoutKind.Sequential)] public struct RECT { public int Left, Top, Right, Bottom; }
  [DllImport("user32.dll", SetLastError=true)] static extern bool GetWindowRect(IntPtr window, out RECT rect);
  [DllImport("user32.dll", SetLastError=true)] static extern uint GetWindowThreadProcessId(IntPtr window, out uint process);
  [DllImport("user32.dll", SetLastError=true)] static extern uint SendInput(uint count, INPUT[] inputs, int size);
  static string DescribeWindow(IntPtr window) {
    uint process;
    GetWindowThreadProcessId(window, out process);
    var name = new System.Text.StringBuilder(64);
    GetClassName(window, name, name.Capacity);
    RECT rect;
    bool hasRect = GetWindowRect(window, out rect);
    int? rectError = hasRect ? (int?)null : Marshal.GetLastWin32Error();
    string session;
    try { session = System.Diagnostics.Process.GetProcessById((int)process).SessionId.ToString(); }
    catch (Exception) { session = "unavailable"; }
    return "pid=" + process + ",class=" + name + ",session=" + session + ",rect=" +
      (hasRect ? rect.Left + "," + rect.Top + "," + rect.Right + "," + rect.Bottom : "unavailable(error=" + rectError + ")");
  }
  public static void FocusOwned(uint ownedPid) {
    uint actualPid;
    if (GetWindowThreadProcessId(GetForegroundWindow(), out actualPid) != 0 && actualPid == ownedPid) return;
    IntPtr target = IntPtr.Zero;
    EnumWindows((window, state) => {
      uint process;
      GetWindowThreadProcessId(window, out process);
      var name = new System.Text.StringBuilder(64);
      GetClassName(window, name, name.Capacity);
      if (process == ownedPid && IsWindowVisible(window) && name.ToString() == "Tauri Window") { target = window; return false; }
      return true;
    }, IntPtr.Zero);
    if (target == IntPtr.Zero) throw new InvalidOperationException("Owned application window not found; ownedPid=" + ownedPid + "; foreground={" + DescribeWindow(GetForegroundWindow()) + "}");
    ShowWindowAsync(target, 9);
    SetLastError(0);
    bool activated = SetForegroundWindow(target);
    int? activationError = activated ? (int?)null : Marshal.GetLastWin32Error();
    for (int attempt = 0; attempt < 20; attempt++) {
      if (GetWindowThreadProcessId(GetForegroundWindow(), out actualPid) != 0 && actualPid == ownedPid) return;
      Thread.Sleep(50);
    }
    throw new InvalidOperationException("Owned application did not become foreground; ownedPid=" + ownedPid +
      "; foreground={" + DescribeWindow(GetForegroundWindow()) + "}; ownedTarget={" + DescribeWindow(target) +
      "}; SetForegroundWindow=" + activated + (activationError.HasValue ? "; SetForegroundWindowError=" + activationError.Value : ""));
  }
  public static void SendOwned(uint ownedPid, ushort vk) {
    if (${rejected}) throw new InvalidOperationException("Unsupported control key");
    const uint KEYEVENTF_KEYUP = 2;
    uint extended = ${extended} ? 1u : 0u;
    INPUT[] inputs = new INPUT[2];
    inputs[0].type = inputs[1].type = 1;
    inputs[0].data.ki.wVk = inputs[1].data.ki.wVk = vk;
    inputs[0].data.ki.dwFlags = extended;
    inputs[1].data.ki.dwFlags = extended | KEYEVENTF_KEYUP;
    uint actualPid;
    if (GetWindowThreadProcessId(GetForegroundWindow(), out actualPid) == 0 || actualPid != ownedPid) throw new InvalidOperationException("Foreground window is not owned application");
    Console.WriteLine("keyboard:owned"); Console.Out.Flush();
    if (GetWindowThreadProcessId(GetForegroundWindow(), out actualPid) == 0 || actualPid != ownedPid) throw new InvalidOperationException("Foreground ownership changed before SendInput");
    uint inserted = SendInput(2, inputs, Marshal.SizeOf(typeof(INPUT)));
    if (inserted != 2) throw new InvalidOperationException("SendInput inserted=" + inserted + " Win32Error=" + Marshal.GetLastWin32Error());
  }
}
'@
Mark 'compiled';
[NativeKeyboard]::FocusOwned(${pid});
Mark 'activate';
[NativeKeyboard]::SendOwned(${pid}, ${vk});
Mark 'sent';`;
}

export function orderedReceiptStatuses(ids, records) {
  assert.equal(records.length, ids.length, "all requested receipt IDs have a projection");
  return ids.map(id => {
    const matches = records.filter(record => record.id === id);
    assert.equal(matches.length, 1, "exactly one projection for original ID");
    assert.ok(["awaiting", "delivered"].includes(matches[0].status));
    return matches[0].status;
  });
}

export async function receiptColdRestartCheckpoint(c, state) {
  assert.equal(c.peerExited(), true, "receiver exited before cold backend checkpoint");
  assert.equal(c.owner, state.owner, "original receipt owner restored");
  const history = await c.observe("owner_account_history", { owner: c.owner, account: c.account, limit: 500 });
  for (const id of state.ids) assert.equal(history.filter(item => item.id === id && item.from_me).length, 1, "cold history retains original ID exactly once");
  const statuses = orderedReceiptStatuses(state.ids, await c.observe("owner_delivery_statuses", { owner: c.owner, account: c.account, ids: state.ids }));
  assert.deepEqual(statuses, ["delivered", "delivered", "delivered"], "Delivered persisted without a live receipt producer");
  assert.equal(c.peerExited(), true, "receiver remained exited throughout cold backend checkpoint");
  return { owner: c.owner, account: c.account, ids: [...state.ids], statuses, offlineBackendDurabilityVerified: true, peerOfflineDuringSourceRestart: true };
}

// Cache only the fixture's already-emitted startup endpoint, never a live
// connectivity claim or an extra CLI command.
export function cliListenerEndpoint(output) {
  const match = /node ([0-9a-f]{32}) listening on tcp\/(\d+)\b/.exec(output);
  const tcpPort = Number(match?.[2]);
  return match && tcpPort > 0 && tcpPort <= 65535 ? { deviceId: match[1], tcpPort } : null;
}

export async function receiptPeerEndpointContext({ observe, expectedAccount, previousPeer, currentPeer }) {
  const context = { expectedAccount, previousPeer, currentPeer, observedPeers: null, observationError: null };
  const deviceId = currentPeer?.deviceId ?? previousPeer?.deviceId;
  try {
    // Use the existing driver/HTTP deadline and await this one request; do
    // not race a detached promise. A request error does not prove backend cancellation.
    const peers = await observe("list_peers");
    context.observedPeers = peers.filter(peer => deviceId && peer.user_id === deviceId).slice(0, 4)
      .map(peer => ({ deviceId: peer.user_id, accountId: peer.account_id, addr: String(peer.addr).slice(0, 256) }));
  } catch (error) {
    context.observationError = String(error.message ?? error).slice(0, 512);
  }
  return context;
}

export async function receiptPhase(c, state, name, expected, historical = false, cold = undefined) {
  assert.equal(c.owner, state.owner, "receipt owner unchanged");
  if (historical) {
    assert.equal(cold?.offlineBackendDurabilityVerified, true, "cold checkpoint precedes receiver restart/UI navigation");
    assert.equal(cold.owner, c.owner);
    assert.equal(cold.account, c.account);
    assert.deepEqual(cold.ids, state.ids);
    assert.deepEqual(cold.statuses, ["delivered", "delivered", "delivered"]);
    assert.equal(c.peerExited(), false, "UI projection verified after receiver rediscovery");
  }
  const history = await c.observe("owner_account_history", { owner: c.owner, account: c.account, limit: 500 });
  for (const id of state.ids) assert.equal(history.filter(item => item.id === id && item.from_me).length, 1, "original accepted history entry retained once");
  const phaseStarted = performance.now();
  let statuses, latestStatuses = null, observationError = null;
  let deliveryObservations = state.ids.slice(0, 3).map(() => ({ kind: "UNKNOWN", age_ms: null, reason: null }));
  try {
    statuses = await c.until(`original IDs become ${expected}`, async () => {
      try {
        const records = await c.observe("owner_delivery_statuses", { owner: c.owner, account: c.account, ids: state.ids });
        const values = orderedReceiptStatuses(state.ids, records);
        deliveryObservations = state.ids.slice(0, 3).map(id => {
          const observation = records.find(record => record.id === id)?.observation;
          return {
            kind: ["attempting", "retry_scheduled"].includes(observation?.kind) ? observation.kind : "UNKNOWN",
            age_ms: Number.isSafeInteger(observation?.age_ms) && observation.age_ms >= 0 ? observation.age_ms : null,
            reason: ["post_office_disabled", "no_known_route", "attempt_timed_out"].includes(observation?.reason) ? observation.reason : null,
          };
        });
        latestStatuses = values;
        return values.every(value => value === expected) && values;
      } catch (error) {
        observationError = String(error.message ?? error).slice(0, 512);
        throw error;
      }
    });
  } catch (error) {
    let endpointContext = null, endpointContextError = null;
    if (c.receiptFailureContext) {
      try { endpointContext = await c.receiptFailureContext(); JSON.stringify(endpointContext); }
      catch (secondary) { endpointContext = null; endpointContextError = String(secondary.message ?? secondary).slice(0, 512); }
    }
    const diagnostic = JSON.stringify({ statuses: latestStatuses, deliveryObservations, observationError, endpointContext, endpointContextError });
    throw new Error(`${error.message}; receipt observation=${diagnostic}`, { cause: error });
  }
  const backendObservedMs = Math.round(performance.now() - phaseStarted);
  const iconObservedMs = [];
  const captures = [];
  for (const [index, label] of [...state.labels].reverse().entries()) {
    if (historical && index > 0) await revealHistoricalNativeMessage(c, label);
    else await revealLatestNativeMessage(c, label);
    await c.until(`native ${label} card is ${expected}`, () => c.execute("const e=Array.from(document.querySelectorAll('[data-testid=message-bubble]')).find(e=>e.textContent.includes(arguments[0]));return !!e&&e.querySelectorAll('[data-delivery]').length===1&&e.querySelector('[data-delivery]')?.getAttribute('data-delivery')===arguments[1];", [label, expected]));
    iconObservedMs.push(Math.round(performance.now() - phaseStarted));
    captures.push(await c.captureReceiptCard(index === 2 ? name : `${name}-${index}`, { label, status: expected }));
  }
  await c.passed(name, { captures, owner: c.owner, account: c.account, ids: state.ids, originalIds: state.ids, statuses, backendObservedMs, iconObservedMs, cardsVerified: true, actualPeerExit: true, sameKeystorePeerRestart: expected === "delivered", actualProcessRestart: historical, peerOfflineDuringSourceRestart: historical && cold.peerOfflineDuringSourceRestart, offlineBackendDurabilityVerified: historical && cold.offlineBackendDurabilityVerified, coldIds: cold?.ids, coldStatuses: cold?.statuses, uiVerifiedAfterPeerRestart: historical, acceptancePath: "text: native composer; sticker/file: real owner IPC plus native history rendering", fileReceiptMeaning: "target durable custody, not user download/read" }, captures);
}

export async function receiptScenarios(c) {
  await c.stopPeer(); // actual exit, deliberately no presence TTL wait
  await c.click(c.row());
  const text = `receipt-text-${c.nonce}`, sticker = `receipt-sticker-${c.nonce}`, fileName = `receipt-file-${c.nonce}.txt`;
  await c.fill("composer-input", text);
  await c.click("composer-send");
  const textEntry = await c.until("offline text accepted with original event ID", async () => (await c.observe("owner_account_history", { owner: c.owner, account: c.account, limit: 500 })).find(item => item.from_me && item.text === text));
  const stickerId = await c.invoke("owner_enqueue_sticker", { owner: c.owner, account: c.account, stickerId: `native-${c.nonce}`, fallback: sticker });
  const path = join(c.fixture, fileName);
  await writeFile(path, `outbound custody fixture ${c.nonce}\n`);
  const file = await c.invoke("owner_enqueue_file", { owner: c.owner, account: c.account, path, media: false });
  const state = { owner: c.owner, ids: [textEntry.id, stickerId, file.id], labels: [text, sticker, fileName] };
  // Real navigation hydrates IPC-created fixtures through production owner history.
  const group = (await c.observe("list_channels"))[0];
  assert.ok(group, "existing native group fixture available for navigation");
  await c.click(`conversation-row-${group.channel_id}`);
  await c.click(c.row());
  await receiptPhase(c, state, "receipt-offline-awaiting", "awaiting");
  await c.restartPeer();
  await receiptPhase(c, state, "receipt-peer-restart-delivered", "delivered");
  return state;
}

export async function receiptRestartScenario(c, state, cold) {
  await c.click(c.row());
  await revealLatestNativeMessage(c, state.labels[state.labels.length - 1]);
  await receiptPhase(c, state, "receipt-source-restart-durable", "delivered", true, cold);
}

export async function signedPeerObservation({ peer, userId, peerName, observe, until, publiclyVisible = true }) {
  // Sign-out/sign-in creates a fresh node. Discovery is asynchronous: the old
  // CLI output is not proof that the replacement UI node has rediscovered it.
  const rawPeer = await until("restarted UI rediscovers signed CLI identity", async () =>
    (await observe("list_peers")).find(p => p.name === peerName));
  // A private UI node keeps its route available without joining the CLI's
  // public roster. The caller verifies the return route with a real DM.
  if (!publiclyVisible) return rawPeer;
  let outputStart = peer.output.length;
  await until("fresh CLI roster sees UI node", async () => {
    if (peer.output.slice(outputStart).includes(`peer ${userId}`)) return true;
    // Discovery in the opposite direction may also lag. A single empty roster
    // response cannot become successful unless we actually query it again.
    outputStart = peer.output.length;
    await writeChildCommand(peer, "/peers\n");
    return peer.output.slice(outputStart).includes(`peer ${userId}`);
  });
  return rawPeer;
}

export async function revealLatestNativeMessage({ execute, until, command, now = Date.now }, text) {
  let jumpRequested = false;
  let jumpAt = 0;
  let domClickFallback = false;
  try { await until("incoming attachment visibly rendered in native message log", async () => {
    const state = await execute("const e=Array.from(document.querySelectorAll('[data-testid=message-bubble]')).find(e=>e.textContent.includes(arguments[0])),r=e?.getBoundingClientRect(),l=document.querySelector('[role=log]')?.getBoundingClientRect(),b=document.querySelector('[data-testid=jump-to-latest]'),q=b?.getBoundingClientRect();return {visible:!!r&&!!l&&r.width>0&&r.height>0&&r.bottom>l.top&&r.top<l.bottom&&r.right>l.left&&r.left<l.right,jump:!!q&&q.width>0&&q.height>0};", [text]);
    if (state.visible) return true;
    // The production virtual list deliberately preserves a history reader's
    // position. Reveal new content through its real user-facing control, not
    // by replacing IPC or directly mutating the scroll position.
    if (state.jump && !jumpRequested) {
      const button = await command("POST", "/element", { using: "css selector", value: '[data-testid="jump-to-latest"]' });
      await command("POST", `/element/${button["element-6066-11e4-a52e-4f735466cecf"]}/click`, {});
      // Repeated clicks restart Virtuoso's smooth scroll, which can keep a
      // large preceding message in view until the whole probe times out.
      jumpRequested = true;
      jumpAt = now();
    } else if (state.jump && jumpRequested && !domClickFallback && now() - jumpAt >= 2000) {
      // Some embedded WebDriver click implementations report success without
      // dispatching the button action. Activate that same visible UI control
      // once through the webview DOM; the message must still become visible.
      domClickFallback = await execute("const b=document.querySelector('[data-testid=jump-to-latest]');if(!b)return false;b.click();return true;");
    }
    return false;
  }); } catch (error) {
    const state = await execute("const log=document.querySelector('[role=log]'),bubbles=Array.from(document.querySelectorAll('[data-testid=message-bubble]')),jump=document.querySelector('[data-testid=jump-to-latest]');return {count:bubbles.length,tails:bubbles.slice(-3).map(e=>e.textContent.slice(-120)),scrollTop:log?.scrollTop,scrollHeight:log?.scrollHeight,clientHeight:log?.clientHeight,jump:!!jump,targetInDom:bubbles.some(e=>e.textContent.includes(arguments[0]))};", [text]);
    throw new Error(`${error.message}; native log state ${JSON.stringify({ ...state, jumpRequested, domClickFallback })}`);
  }
}

export async function revealHistoricalNativeMessage({ execute, until, command, key }, text) {
  // Virtuoso's real scroller is keyboard-focusable. Native paging exercises
  // normal PageUp/PageDown scrolling until the receipt footer clears the log's
  // clipping edges; an intersecting message body cannot certify a clipped badge.
  await until("restarted message log hydrated", () => execute("return !!document.querySelector('[role=log]');"));
  const log = await command("POST", "/element", { using: "css selector", value: '[role="log"]' });
  await command("POST", `/element/${log["element-6066-11e4-a52e-4f735466cecf"]}/click`, {});
  try { await until("historical message receipt visibly rendered after native paging", async () => {
    const state = await execute("const e=Array.from(document.querySelectorAll('[data-testid=message-bubble]')).find(e=>e.textContent.includes(arguments[0])),r=e?.getBoundingClientRect(),l=document.querySelector('[role=log]')?.getBoundingClientRect(),badges=e?.querySelectorAll('[data-delivery]'),b=badges?.length===1?badges[0].getBoundingClientRect():null;const top=Math.max(0,l?.top),bottom=Math.min(innerHeight,l?.bottom),left=Math.max(0,l?.left),right=Math.min(innerWidth,l?.right);const visible=!!r&&!!l&&r.width>0&&r.height>0&&(badges?.length?!!b&&b.width>0&&b.height>0&&b.top>=top&&b.bottom<=bottom&&b.left>=left&&b.right<=right:r.bottom>top&&r.top<bottom&&r.right>left&&r.left<right);return {visible,down:!!l&&(b?b.top>=top&&b.bottom>bottom:r?.top>=bottom)};", [text]);
    if (state.visible) return true;
    assert.equal(await execute("return document.activeElement===document.querySelector('[role=log]');"), true, "native paging targets the focused message log");
    await key(state.down ? "\uE00F" : "\uE00E");
    return false;
  }); } catch (error) {
    const state = await execute("const log=document.querySelector('[role=log]'),bubbles=Array.from(document.querySelectorAll('[data-testid=message-bubble]'));return {count:bubbles.length,tails:bubbles.slice(-3).map(e=>e.textContent.slice(-120)),scrollTop:log?.scrollTop,scrollHeight:log?.scrollHeight,clientHeight:log?.clientHeight,targetInDom:bubbles.some(e=>e.textContent.includes(arguments[0]))};", [text]);
    throw new Error(`${error.message}; native history state ${JSON.stringify({ ...state, target: text })}`);
  }
}

export function nativeMinimumWindowRequest(defaultRect, defaultViewport) {
  const width = defaultRect.width - defaultViewport.width, height = defaultRect.height - defaultViewport.height;
  assert.ok(Number.isFinite(width) && Number.isFinite(height) && width >= 0 && height >= 0, `native window chrome must be measured from valid outer/client dimensions: ${JSON.stringify({ outer: defaultRect, client: defaultViewport })}`);
  return { width: 760 + width, height: 520 + height };
}

export function nativeSettingsTargets(defaultRect, defaultViewport, minimumViewport) {
  for (const rect of [defaultRect, defaultViewport, minimumViewport]) {
    assert.ok(Number.isFinite(rect.width) && Number.isFinite(rect.height) && rect.width >= 760 && rect.height >= 520, "native layout needs a valid minimum-sized desktop viewport");
  }
  assert.ok(defaultViewport.width > minimumViewport.width || defaultViewport.height > minimumViewport.height, "default and minimum native layout tiers must differ");
  return [
    { name: "defaultLayout", request: { width: defaultRect.width, height: defaultRect.height }, viewport: defaultViewport },
    { name: "minimumLayout", request: nativeMinimumWindowRequest(defaultRect, defaultViewport), viewport: minimumViewport },
  ];
}

export async function settledSignedInSession(c, owner) {
  return c.until("signed-in backend and rendered shell ready", async () => {
    const identity = await c.observe("owner_node_identity", { owner });
    if (identity.owner !== owner) return false;
    const shellReady = await c.execute("return !!document.querySelector('[data-testid=chat-shell] main.conversation-canvas')&&!document.querySelector('[data-testid=chat-shell] main .animate-spin');");
    return shellReady && { owner, backendReady: true, shellReady: true };
  });
}

export async function settledIncomingAttachment(c, fileConv, fileName, backendReady = false) {
  return c.until("incoming attachment complete in backend and rendered card", async () => {
    const status = (await c.observe("file_statuses", { fileConvs: [fileConv] })).find(row => row.file_conv === fileConv);
    backendReady ||= status?.ready === true;
    if (!backendReady) return false;
    const rendered = await c.execute("const e=Array.from(document.querySelectorAll('[data-testid=message-bubble]')).find(e=>e.textContent.includes(arguments[0])),action=e?.querySelector('button[title][aria-label]');return !!e&&!e.querySelector('[data-testid=receive-file],[role=progressbar]')&&!!action&&!action.disabled&&!action.hasAttribute('data-download-error')&&action.getBoundingClientRect().width>0;", [fileName]);
    return rendered && { backendReady: true, renderedComplete: true };
  });
}

/** Bounded fixture-only metadata; never capture text, values or arbitrary keys. */
export async function startPrivacyDialogTrace(c) {
  const owner = randomBytes(8).toString("hex");
  await c.execute(`
window.__nativePrivacyDialogTrace?.stop();
const ids=new Set(['invisible-switch','invisible-cancel','invisible-confirm']);
const events=[],listeners=[],state=()=>{const e=document.querySelector('[data-testid=invisible-confirm]');const focus=document.activeElement?.getAttribute('data-testid');return {state:e?.closest('[role=dialog]')?.getAttribute('data-state')??'absent',focus:ids.has(focus)?focus:null};};
let previous=JSON.stringify(state()),stopped=false;
const record=(kind,target=null,key=null)=>{events.push({at:performance.now(),kind,target,key,...state()});if(events.length>48)events.shift();};
for(const type of ['click','pointerdown','keydown','keyup','focusin','focusout']){const handler=e=>{const id=e.target?.getAttribute?.('data-testid');const key=['Enter','Escape','Tab'].includes(e.key)?e.key:null;if(ids.has(id)||(type==='keyup'&&key)||(type==='pointerdown'&&state().state!=='absent'))record(type,ids.has(id)?id:null,key);};document.addEventListener(type,handler,true);listeners.push([type,handler]);}
const observer=new MutationObserver(()=>{const next=JSON.stringify(state());if(next!==previous){previous=next;record('state');}});
observer.observe(document.body,{subtree:true,childList:true,attributes:true,attributeFilter:['data-state']});
window.__nativePrivacyDialogTrace={owner:"${owner}",events,stop(){if(stopped)return;stopped=true;observer.disconnect();for(const [type,handler] of listeners)document.removeEventListener(type,handler,true);}};
record('started');return true;`);
  return () => c.execute(`const trace=window.__nativePrivacyDialogTrace;if(trace?.owner!=="${owner}")return [];trace.stop();delete window.__nativePrivacyDialogTrace;return trace.events;`);
}

/** Retire both closing modal surfaces and their focus scope before reopening. */
export async function settledPrivacyConfirmationDismissal(c) {
  await c.until("invisible confirmation retires its modal and restores its trigger", () => c.execute("const closing=Array.from(document.querySelectorAll('[data-state=closed]')).some(e=>{const s=getComputedStyle(e),r=e.getBoundingClientRect();return s.position==='fixed'&&s.display!=='none'&&s.visibility!=='hidden'&&r.width>0&&r.height>0&&r.left<=0&&r.top<=0&&r.right>=innerWidth&&r.bottom>=innerHeight;});return !closing&&!document.querySelector('[data-testid=invisible-confirm]')&&document.activeElement?.getAttribute('data-testid')==='invisible-switch';"));
  return { confirmationDismissed: true, triggerFocusRestored: true, closingSurfacesRetired: true };
}

export async function settledPrivacyMode(c) {
  await settledPrivacyConfirmationDismissal(c);
  await c.settledDialog("settings-dialog");
  return { confirmationDismissed: true, dialogSettled: true };
}

export async function wrongPasswordCheckpoint(c) {
  const name = "auth-logout-wrong-password";
  const errorCapture = await c.captureAuthError(`${name}-error`, { kind: "auth-error", texts: c.invalidCredentialTexts });
  const sessionReady = await c.login(c.userName);
  await c.passed(name, { sessionReady, loggedOut: true, wrongPasswordRejected: true, signinRestored: true, invalidCredentialsKey: "login.invalidCredentials", errorCapture }, [errorCapture]);
}

export async function groupReceiptScenario(c) {
  const { execute, observe, until, passed, fill, click, peer, userId } = c;
  const groupName = `core-group-${c.nonce}`;
  await writeChildCommand(peer, `/channel-new ${groupName} ${userId}\n`);
  const group = await until("real CLI group distributed", async () => (await observe("list_channels")).find(g => g.name === groupName));
  const groupText = `real-group-message-${c.nonce}`;
  await writeChildCommand(peer, `/channel-msg ${group.channel_id} ${groupText}\n`);
  await until("group message durable", async () => (await observe("channel_history", { channelId: group.channel_id, limit: 50 })).some(h => h.text === groupText));
  await click(`conversation-row-${group.channel_id}`);
  await revealLatestNativeMessage(c, groupText);
  const outgoingGroupText = `group-copy-${c.nonce}`;
  const groupSentAt = performance.now();
  await fill("composer-input", outgoingGroupText);
  await click("composer-send");
  await until("real CLI receives desktop group message", () => peer.output.includes(outgoingGroupText));
  const localGroup = await until("desktop stores original group event", async () => (await observe("channel_history", { channelId: group.channel_id, limit: 50 })).find(h => h.from_me && h.text === outgoingGroupText));
  const copy = await until("exact member custody confirmed by native backend", async () => (await observe("channel_custody_statuses", { channelId: group.channel_id, ids: [localGroup.id] })).find(result => result.id === localGroup.id && result.replicas === 1 && result.post_offices === 0));
  const custodyObservedAt = performance.now();
  await revealLatestNativeMessage(c, outgoingGroupText);
  await until("native group member-copy icon visible", () => execute("const bubble=Array.from(document.querySelectorAll('[data-testid=message-bubble]')).find(e=>e.textContent.includes(arguments[0])), badge=bubble?.querySelector('[data-custody=\"1\"]');const r=badge?.getBoundingClientRect(),log=document.querySelector('[role=log]')?.getBoundingClientRect();return !!r&&!!log&&r.width>0&&r.height>0&&r.top>=log.top&&r.bottom<=log.bottom&&badge.getAttribute('aria-label')==='Last confirmed: 1 member copy'&&!bubble.querySelector('[data-delivery]');", [outgoingGroupText]));
  await passed("group-message", { channelId: group.channel_id, rendered: true, persisted: true, outgoingCopy: { ...copy, backendObservedMs: Math.round(custodyObservedAt - groupSentAt), iconObservedMs: Math.round(performance.now() - groupSentAt) } });
}

// Observe only the owned Linux host. WebKit helpers and the CLI peer have
// separate lifetimes. Do not poll the app or invoke IPC during this window.
export async function observeSettledLinuxHost(pid, windowMs = 5000) {
  const ticksPerSecond = Number(execFileSync("getconf", ["CLK_TCK"], { encoding: "utf8" }).trim());
  assert.ok(ticksPerSecond > 0);
  async function sample() {
    const [stat, status, io] = await Promise.all(["stat", "status", "io"].map(name =>
      readFile(`/proc/${pid}/${name}`, "utf8")));
    const fields = stat.slice(stat.lastIndexOf(")") + 2).split(/\s+/u);
    const counter = (text, expression) => {
      const match = expression.exec(text);
      assert.ok(match, "missing Linux host counter");
      return Number(match[1]);
    };
    return { start: fields[19], ticks: Number(fields[11]) + Number(fields[12]),
      rssKiB: counter(status, /^VmRSS:\s+(\d+) kB$/mu),
      read: counter(io, /^read_bytes: (\d+)$/mu), write: counter(io, /^write_bytes: (\d+)$/mu) };
  }
  const before = await sample();
  const started = performance.now();
  await delay(windowMs);
  const after = await sample();
  const elapsedMs = performance.now() - started;
  assert.equal(after.start, before.start);
  assert.ok(after.ticks >= before.ticks && after.read >= before.read && after.write >= before.write);
  return { elapsedMs, cpuPercent: (after.ticks - before.ticks) * 100000 / ticksPerSecond / elapsedMs,
    startRssKiB: before.rssKiB, endRssKiB: after.rssKiB,
    readBytes: after.read - before.read, writeBytes: after.write - before.write };
}

export async function coreScenarios(c) {
  const { execute, observe, until, passed, fill, click, peer, account, userId,
    fixture, history, row, privacySettings, key, signOut, userName } = c;
  const rendered = text => until("message rendered in real native webview", () => execute(
    "return Array.from(document.querySelectorAll('[data-testid=message-bubble]')).some(e=>e.textContent.includes(arguments[0]));", [text]));
  await passed("auth-register-signin", { registered: true, signedIn: true, owner: c.owner });
  await signOut();
  await fill("login-username", userName);
  await fill("login-password", "incorrect-eval-password");
  await click("login-submit");
  await wrongPasswordCheckpoint(c);
  const defaultWindow = await c.command("GET", "/window/rect");
  const defaultLayout = await profileLayout(c);
  await c.command("POST", "/window/rect", nativeMinimumWindowRequest(defaultWindow, defaultLayout.viewport));
  await until("minimum client layout applied", () => execute("return Math.abs(innerWidth-760)<=1 && Math.abs(innerHeight-520)<=1;"));
  const minimumLayout = await profileLayout(c);
  const settingsTargets = nativeSettingsTargets(defaultWindow, defaultLayout.viewport, minimumLayout.viewport);
  await c.openDialog("open-profile");
  await c.settledDialog("profile-dialog");
  await passed("native-profile-layout", { defaultLayout, minimumLayout, profileDialogVisible: true, profileUsernameVisible: true });
  await key("\uE00C");
  await until("profile evidence dialog dismissed", async () => !await c.exists("profile-dialog"));
  await c.command("POST", "/window/rect", settingsTargets[0].request);
  const rawPeer = await signedPeerObservation(c);
  assert.ok(rawPeer);
  assert.match(rawPeer.user_id, /^[0-9a-f]{32}$/);
  await passed("signed-peer-discovery", { accountId: account, peerUserId: rawPeer.user_id, cliSawGui: true });
  await click(row());
  const ownAccount = await observe("account_id");
  const outbound = `core-outbound-${c.nonce}`;
  await fill("composer-input", outbound);
  await click("composer-send");
  await rendered(outbound);
  await until("real CLI receives outbound text", () => peer.output.includes(outbound));
  await until("outbound persisted", async () => (await history()).some(h => h.text === outbound && h.from_me));
  const inbound = `core-inbound-${c.nonce}`;
  const linuxHostAfterOutbound = process.platform === "linux" ? await observeSettledLinuxHost(c.hostPid) : undefined;
  const inboundStarted = performance.now();
  await writeChildCommand(peer, `/account-msg ${ownAccount} ${inbound}\n`);
  await rendered(inbound);
  const inboundDomObservedMs = performance.now() - inboundStarted;
  await until("inbound persisted", async () => (await history()).some(h => h.text === inbound && !h.from_me));
  await passed("direct-messages", { inboundDomObservedMs, linuxHostAfterOutbound, uiToCliRendered: true, uiToCliPersisted: true, cliToUiRendered: true, cliToUiPersisted: true });
  const contents = nativeMessageContents(c.nonce);
  assert.equal(contents[1].split("\n").length, 3, "real multiline textarea fixture");
  let multilineLayout;
  for (const text of contents) {
    await fill("composer-input", text);
    await click("composer-send");
    await rendered(text);
    await until("message content persisted exactly", async () => (await history()).some(h => h.text === text));
    await until("message content reaches CLI", () => peer.output.includes(text));
    if (text.includes("\n")) {
      multilineLayout = await execute("const text=arguments[0],bubble=Array.from(document.querySelectorAll('[data-testid=message-bubble]')).find(e=>e.textContent.includes(text)),content=bubble&&Array.from(bubble.querySelectorAll('span')).find(e=>e.textContent===text),r=content?.getBoundingClientRect();return {whiteSpace:content&&getComputedStyle(content).whiteSpace,width:r?.width,height:r?.height,lineHeight:content&&parseFloat(getComputedStyle(content).lineHeight),visible:!!r&&r.bottom>0&&r.top<innerHeight&&r.right>0&&r.left<innerWidth};", [text]);
      assert.ok(["pre-wrap", "pre-line", "break-spaces"].includes(multilineLayout.whiteSpace), "rendered multiline message preserves line breaks");
      assert.ok(multilineLayout.width > 0 && multilineLayout.height >= multilineLayout.lineHeight * 2, "multiline message occupies multiple visible lines");
      assert.equal(multilineLayout.visible, true);
    }
  }
  await passed("message-content", { unicodeRendered: true, multilineRendered: true, longRendered: true, persistedCount: contents.length, multilineLayout });
  await groupReceiptScenario(c);
  await click(row());
  const downloadDirectory = await prepareNativeDownloadFixture(c);
  const fileName = `native-attachment-${c.nonce}.txt`;
  const bytes = Buffer.from(`fixture attachment 你好 ${c.nonce}\n`);
  const filePath = join(fixture, fileName);
  await writeFile(filePath, bytes);
  const attachmentOutputOffset = peer.output.length;
  await writeChildCommand(peer, `/sendfile ${userId} ${filePath}\n`);
  const attachment = await until("real incoming attachment manifest durable", async () => (await history()).find(h => h.file?.name === fileName)).catch(async error => {
    const snapshot = await attachmentFailureContext(c, { senderDevice: rawPeer.user_id, fileName, outputOffset: attachmentOutputOffset }).catch(() => ({ observationFailed: true }));
    throw new Error(`${error.message}; attachment failure snapshot ${JSON.stringify(snapshot)}`, { cause: error });
  });
  assert.equal(attachment.file.media, false);
  assert.equal(attachment.file.size, bytes.length);
  await revealLatestNativeMessage(c, fileName);
  const classification = await execute("const e=Array.from(document.querySelectorAll('[data-testid=message-bubble]')).find(e=>e.textContent.includes(arguments[0]));return !!e && !!e.querySelector('button') && !e.querySelector('[data-testid=file-image],[data-testid=file-video]');", [fileName]);
  assert.equal(classification, true);
  await until("incoming attachment awaits recipient approval", () => execute("const e=Array.from(document.querySelectorAll('[data-testid=message-bubble]')).find(e=>e.textContent.includes(arguments[0]));return !!e?.querySelector('[data-testid=receive-file]');", [fileName]));
  const receiveButton = await c.command("POST", "/element", { using: "css selector", value: '[data-testid="message-bubble"] [data-testid="receive-file"]' });
  await c.command("POST", `/element/${receiveButton["element-6066-11e4-a52e-4f735466cecf"]}/click`, {});
  // Automatic export can consume/prune transient chunks before a status poll.
  // Verify the final owned artifact rather than requiring a fleeting ready/read_file window.
  await verifyNativeAttachmentDownload(c, join(downloadDirectory, fileName), bytes);
  const completion = await settledIncomingAttachment(c, attachment.file.file_conv, fileName, true);
  await passed("incoming-attachment", { completion, fileName, manifestPersisted: true, genericFileRendered: true, recipientApproved: true, bytesVerified: true, downloadVerified: true, limitation: "Exact decrypted bytes verified in the configured disposable download directory after recipient approval; OS save picker was not invoked." });
  await privacySettings();
  await click("settings-nav-appearance");
  await c.element("theme-picker");
  const settingsLayouts = {};
  for (const { name, request, viewport } of settingsTargets) {
    const returned = await c.command("POST", "/window/rect", request);
    await until(`settings ${name} client resize`, () => execute("return Math.abs(innerWidth-arguments[0])<=1 && Math.abs(innerHeight-arguments[1])<=1;", [viewport.width, viewport.height]));
    await c.settledDialog("settings-dialog");
    let lastLayout;
    const layout = await until(`settings ${name} dialog contained after resize`, async () => {
      lastLayout = await execute("const e=document.querySelector('[data-testid=settings-dialog]'),r=e.getBoundingClientRect(),p=document.querySelector('[data-testid=theme-picker]'),q=p.getBoundingClientRect();return {viewport:{width:innerWidth,height:innerHeight},dialog:{x:r.x,y:r.y,right:r.right,bottom:r.bottom},themePickerVisible:q.width>0 && q.height>0};");
      return lastLayout.dialog.x >= 0 && lastLayout.dialog.y >= 0 && lastLayout.dialog.right <= lastLayout.viewport.width + 1 && lastLayout.dialog.bottom <= lastLayout.viewport.height + 1 && lastLayout.themePickerVisible && lastLayout;
    }).catch(error => { throw new Error(`${error.message}; settings layout ${JSON.stringify(lastLayout)}`); });
    assert.ok(layout.dialog.x >= 0 && layout.dialog.y >= 0 && layout.dialog.right <= layout.viewport.width + 1 && layout.dialog.bottom <= layout.viewport.height + 1);
    assert.equal(layout.themePickerVisible, true);
    settingsLayouts[name] = { ...layout, requestedWindow: request, returnedWindow: returned, dialogContained: true };
  }
  await passed("native-settings-layout", { ...settingsLayouts, dialogContained: true, themePickerVisible: true });
  await click("theme-light");
  await waitForNativeLightTheme(c);
  await key("\uE00C");
  await c.command("POST", "/window/rect", settingsTargets[0].request);
  return { outbound, inbound, contents, selectedTheme: "light", rendered, minimumWindow: settingsTargets[1].request };
}

export async function profileLayout(c) {
  await c.focusOwnedWindow();
  const layout = await c.until("profile trigger receives pointer input after modal retirement", async () => {
    const observed = await c.execute("const e=document.querySelector('[data-testid=open-profile]');if(!e)return null;const r=e.getBoundingClientRect(),hit=document.elementFromPoint(r.x+r.width/2,r.y+1);return {viewport:{width:innerWidth,height:innerHeight},avatar:{x:r.x,y:r.y,right:r.right,bottom:r.bottom},topEdgeHit:!!hit && (hit===e || e.contains(hit))};");
    return observed?.topEdgeHit && observed;
  });
  assert.equal(layout.topEdgeHit, true, "own avatar top edge receives pointer input");
  layout.chrome = null;
  if (process.platform === "darwin") {
    const payload = await c.command("POST", "/execute/async", {
      script: `const done=arguments[arguments.length-1];
        const ipc=window.__TAURI_INTERNALS__,event='native-contact-chrome-result';
        let eventId;
        const handler=ipc.transformCallback(e=>{
          ipc.invoke('plugin:event|unlisten',{event,eventId})
            .then(()=>done(e.payload.result),error=>done({Err:String(error)}));
        });
        ipc.invoke('plugin:event|listen',{event,target:{kind:'Any'},handler})
          .then(id=>{eventId=id;return ipc.invoke('plugin:event|emit',{event:'native-contact-chrome',payload:'bounds'});})
          .catch(error=>done({Err:String(error)}));`,
      args: [],
    });
    assert.ok(payload.Ok, `actual AppKit chrome observation failed: ${payload.Err}`);
    layout.chrome = payload.Ok;
    assert.equal(layout.chrome.buttons.length, 3);
    for (const b of layout.chrome.buttons) {
      const a = layout.avatar;
      assert.ok(a.right <= b.x || a.x >= b.right || a.bottom <= b.y || a.y >= b.bottom, "own avatar clears actual native traffic-light bounds");
    }
  }
  layout.chromeClear = process.platform === "darwin" ? true : null;
  await c.openDialog("open-profile");
  await c.settledDialog("profile-dialog");
  await c.element("profile-username");
  await c.key("\uE00C");
  await c.until("profile dialog dismissed", async () => !await c.exists("profile-dialog"));
  return layout;
}

export async function waitForNativeLightTheme({ owner, invoke, until, execute }) {
  const account = await invoke("account_id", {});
  assert.ok(owner && account, "theme verification requires the signed-in profile");
  await until("light theme selected, applied and saved in the native profile", async () => {
    const visible = await execute("return document.querySelector('[data-testid=theme-light]')?.getAttribute('aria-pressed')==='true' && !document.documentElement.classList.contains('dark');");
    if (!visible) return false;
    const snapshot = await invoke("local_appearance", { owner, account, operation: { kind: "read" } });
    return snapshot.values.theme === "light";
  });
}

export async function restartedCoreScenarios(c, state) {
  await c.click(c.row());
  for (const text of [state.outbound, state.inbound, ...state.contents].reverse()) {
    await revealHistoricalNativeMessage(c, text);
    assert.ok((await c.history()).some(h => h.text === text));
  }
  await c.passed("history-process-restart", { actualProcessRestart: true, rendered: true, persisted: true });
  await c.privacySettings();
  await c.click("settings-nav-appearance");
  await c.element("theme-picker");
  await waitForNativeLightTheme(c);
  await c.passed("settings-theme-persistence", { selected: state.selectedTheme, visibleSelection: true, persistedAfterRestart: true });
  await c.key("\uE00C");
}

/** Exercise the real creation/sign-in form once, then dismiss only the optional
 * recovery reminder so subsequent native scenarios retain their normal layout. */
export async function enterNativeAccount(ui, username, password, register = false) {
  if (register) await ui.click("login-tab-register");
  await ui.fill("login-username", username);
  await ui.fill("login-password", password);
  await ui.click("login-submit");
  await ui.element("chat-shell");
  if (register) await ui.click("account-protection-later");
}
