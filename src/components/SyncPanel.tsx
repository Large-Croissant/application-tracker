import { useEffect, useState, type ReactNode } from "react";
import * as api from "../lib/api";
import type { CloudStatus, SyncInfo } from "../lib/api";
import { estimateStrength, type Strength } from "../lib/strength";

type DialogKind = null | "setup" | "change" | "disable";

/** Settings → Cloud sync. Connection, encryption and data state are shown as
 * three separate facts, and the passphrase is only ever asked for at the two
 * moments it is needed: unlocking, and setting/changing it. */
export default function SyncPanel({ onSynced }: { onSynced: () => void }) {
  const [info, setInfo] = useState<SyncInfo | null>(null);
  const [cloud, setCloud] = useState<CloudStatus | null>(null);
  const [busy, setBusy] = useState(false);
  const [message, setMessage] = useState<string | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [dialog, setDialog] = useState<DialogKind>(null);

  // Dropbox connect fields.
  const [appKey, setAppKey] = useState("");
  const [code, setCode] = useState("");

  // Unlock card.
  const [unlockKey, setUnlockKey] = useState("");
  const [unlockRemember, setUnlockRemember] = useState(true);

  async function refresh() {
    try {
      setInfo(await api.syncGetInfo());
    } catch (e) {
      setError(friendly(e));
    }
  }

  async function loadCloud() {
    try {
      setCloud(await api.syncCheckCloud());
    } catch {
      setCloud(null);
    }
  }

  useEffect(() => {
    void refresh();
  }, []);

  useEffect(() => {
    if (info?.connected) void loadCloud();
  }, [info?.connected]);

  async function run(fn: () => Promise<string | void>) {
    setBusy(true);
    setError(null);
    setMessage(null);
    try {
      const msg = await fn();
      if (typeof msg === "string") setMessage(msg);
      await refresh();
      return true;
    } catch (e) {
      setError(friendly(e));
      return false;
    } finally {
      setBusy(false);
    }
  }

  async function connect() {
    if (!appKey.trim()) {
      setError("Paste your Dropbox app key first.");
      return;
    }
    await run(async () => {
      await api.syncSaveSettings({ appKey: appKey.trim() });
      await api.syncStartConnect();
      setAppKey("");
      return "Dropbox opened in your browser. Paste the authorization code below.";
    });
  }

  async function syncNow() {
    const ok = await run(async () => {
      const msg = await api.syncCycle();
      onSynced();
      return msg;
    });
    if (ok) void loadCloud();
  }

  async function unlock() {
    const ok = await run(() => api.syncUnlock(unlockKey, unlockRemember));
    if (ok) {
      setUnlockKey("");
      void loadCloud();
    }
  }

  async function lockDevice() {
    await run(() => api.syncLock());
  }

  async function toggleRemember(remember: boolean) {
    await run(() => api.syncSetRemember(remember));
  }

  async function setupEncryption(passphrase: string): Promise<string | null> {
    setBusy(true);
    try {
      const msg = await api.syncSetupEncryption(passphrase);
      setMessage(msg);
      await refresh();
      void loadCloud();
      setDialog(null);
      return null;
    } catch (e) {
      await refresh();
      return friendly(e);
    } finally {
      setBusy(false);
    }
  }

  async function changePassphrase(passphrase: string): Promise<string | null> {
    setBusy(true);
    try {
      const msg = await api.syncChangePassphrase(passphrase);
      setMessage(msg);
      await refresh();
      void loadCloud();
      setDialog(null);
      return null;
    } catch (e) {
      return friendly(e);
    } finally {
      setBusy(false);
    }
  }

  async function disableEncryption(): Promise<string | null> {
    setBusy(true);
    try {
      const msg = await api.syncDisableEncryption();
      setMessage(msg);
      await refresh();
      void loadCloud();
      setDialog(null);
      return null;
    } catch (e) {
      return friendly(e);
    } finally {
      setBusy(false);
    }
  }

  async function checkCloud() {
    await run(async () => {
      const status = await api.syncCheckCloud();
      setCloud(status);
      if (!status.exists) return "No sync file in Dropbox yet. Sync once to create it.";
      const kind = status.encrypted ? "encrypted" : "not encrypted";
      const when = status.modified ? `, last modified ${fmt(status.modified)}` : "";
      return `Cloud file exists (${kind}${when}).${
        status.revMatches ? "" : " It changed since this device last synced."
      }`;
    });
  }

  if (!info) {
    return <p className="text-xs text-zinc-600">{error ?? "Loading…"}</p>;
  }

  const cloudEncrypted = cloud?.encrypted === true;
  const locked = !info.unlocked && (info.encrypt || cloudEncrypted);
  const checkingCloud = info.connected && !info.encrypt && cloud === null;

  return (
    <div className="rounded-lg border border-zinc-800 bg-zinc-900/50 p-4">
      {error && (
        <div className="mb-2 rounded-md border border-red-900 bg-red-950/50 px-3 py-2 text-sm text-red-300">
          {error}
        </div>
      )}
      {message && (
        <div className="mb-2 rounded-md border border-sky-900 bg-sky-950/40 px-3 py-2 text-xs text-sky-200">
          {message}
        </div>
      )}

      {!info.connected && (
        <ConnectForm
          info={info}
          busy={busy}
          appKey={appKey}
          setAppKey={setAppKey}
          code={code}
          setCode={setCode}
          onConnect={() => void connect()}
          onFinish={() =>
            void run(async () => {
              await api.syncCompleteConnect(code);
              setCode("");
              const status = await api.syncCheckCloud().catch(() => null);
              setCloud(status);
              const fresh = await api.syncGetInfo();
              setInfo(fresh);
              if (!fresh.encrypt && !status?.encrypted) setDialog("setup");
              return status?.encrypted
                ? "Dropbox connected. This backup is encrypted. Unlock it below."
                : "Dropbox connected. Set up encryption to protect it.";
            })
          }
        />
      )}

      {info.connected && (
        <div className="space-y-3">
          <div className="flex items-center gap-2 text-xs">
            <span className="h-2 w-2 rounded-full bg-emerald-400" />
            <span className="text-zinc-300">Dropbox connected</span>
            {info.lastSyncAt && (
              <span className="text-zinc-600">· last sync {fmt(info.lastSyncAt)}</span>
            )}
            <button
              className="btn-ghost ml-auto px-2 py-0.5 text-xs text-zinc-500 hover:text-red-300"
              disabled={busy}
              onClick={() => {
                if (window.confirm("Disconnect Dropbox? Sync settings are kept.")) {
                  void run(async () => {
                    await api.syncDisconnect();
                    setCloud(null);
                    return "Disconnected.";
                  });
                }
              }}
            >
              Disconnect
            </button>
          </div>

          {checkingCloud && (
            <p className="text-xs text-zinc-500">Checking the Dropbox file…</p>
          )}

          {!checkingCloud && !info.encrypt && !cloudEncrypted && (
            <div className="rounded-md border border-amber-900/60 bg-amber-950/20 p-3">
              <div className="flex items-center gap-2 text-xs font-medium text-amber-200">
                <span className="h-2 w-2 rounded-full bg-amber-400" />
                Encryption off
              </div>
              <p className="mt-1 text-xs text-zinc-400">
                Without encryption, Dropbox stores your data as plain text. Turn it
                on to keep the file unreadable there.
              </p>
              <button
                className="btn-primary mt-2"
                disabled={busy}
                onClick={() => setDialog("setup")}
              >
                Turn on encryption
              </button>
            </div>
          )}

          {locked && (
            <div className="space-y-2 rounded-md border border-amber-900/60 bg-amber-950/20 p-3">
              <div className="flex items-center gap-2 text-xs font-medium text-amber-200">
                <span className="h-2 w-2 rounded-full bg-amber-400" />
                {info.encrypt
                  ? "Encryption on. This device is locked."
                  : "This Dropbox backup is encrypted"}
              </div>
              <p className="text-xs text-zinc-400">
                {info.encrypt
                  ? "Enter your sync passphrase to unlock. Use the one you set on your other device."
                  : "Enter the passphrase for this backup, then press Sync now to bring your data here."}
              </p>
              <div className="flex flex-wrap items-center gap-2">
                <PassField
                  value={unlockKey}
                  onChange={setUnlockKey}
                  placeholder="Sync passphrase"
                  className="w-64"
                />
                <button
                  className="btn-primary"
                  disabled={busy || !unlockKey}
                  onClick={() => void unlock()}
                >
                  Unlock
                </button>
                <label className="flex cursor-pointer items-center gap-2 text-xs text-zinc-400">
                  <input
                    type="checkbox"
                    checked={unlockRemember}
                    onChange={(e) => setUnlockRemember(e.target.checked)}
                    className="h-4 w-4 accent-zinc-600"
                  />
                  Keep this device signed in
                </label>
              </div>
            </div>
          )}

          {info.encrypt && info.unlocked && (
            <div className="space-y-2 rounded-md border border-zinc-800 bg-zinc-900 p-3">
              <div className="flex items-center gap-2 text-xs font-medium text-emerald-300">
                <span className="h-2 w-2 rounded-full bg-emerald-400" />
                Encryption on. This device is unlocked.
              </div>
              <div className="flex flex-wrap items-center gap-2 text-xs">
                <button
                  className="btn-ghost px-2 py-1 text-xs"
                  disabled={busy}
                  onClick={() => setDialog("change")}
                >
                  Change passphrase…
                </button>
                <button
                  className="btn-ghost px-2 py-1 text-xs"
                  disabled={busy}
                  onClick={() => void lockDevice()}
                >
                  Lock this device
                </button>
                <label className="flex cursor-pointer items-center gap-2 text-zinc-400">
                  <input
                    type="checkbox"
                    checked={info.rememberPassphrase}
                    onChange={(e) => void toggleRemember(e.target.checked)}
                    className="h-4 w-4 accent-zinc-600"
                  />
                  Keep this device signed in
                </label>
              </div>
              <button
                className="btn-ghost px-0 py-0 text-[11px] text-zinc-600 hover:text-red-300"
                disabled={busy}
                onClick={() => setDialog("disable")}
              >
                Turn off encryption
              </button>
            </div>
          )}

          <div className="flex flex-wrap items-center gap-3">
            <button
              className="btn-primary"
              disabled={busy || locked}
              onClick={() => void syncNow()}
            >
              {busy ? "Syncing…" : "Sync now"}
            </button>
            <label className="flex cursor-pointer items-center gap-2 text-xs text-zinc-400">
              <input
                type="checkbox"
                checked={info.autoSync}
                onChange={(e) =>
                  void run(async () => {
                    await api.syncSaveSettings({ autoSync: e.target.checked });
                    return undefined;
                  })
                }
                className="h-4 w-4 accent-zinc-600"
              />
              Sync automatically while the app is open
            </label>
          </div>
          <p className="text-[11px] text-zinc-600">
            Pushes a few seconds after you make a change, checks for changes made on
            another device every few minutes, and also syncs when the app closes.
          </p>
          {locked && (
            <p className="text-[11px] text-amber-300/80">
              Automatic sync is paused until this device is unlocked.
            </p>
          )}

          <details className="rounded-md border border-zinc-800 bg-zinc-900 p-3 text-xs text-zinc-500">
            <summary className="cursor-pointer text-zinc-400">Details</summary>
            <div className="mt-2 space-y-2">
              <button
                className="btn-ghost px-2 py-1 text-xs"
                disabled={busy}
                onClick={() => void checkCloud()}
              >
                Check cloud file
              </button>
              {cloud && (
                <p>
                  {cloud.exists
                    ? `Cloud file exists (${cloud.encrypted ? "encrypted" : "not encrypted"}${
                        cloud.modified ? `, last modified ${fmt(cloud.modified)}` : ""
                      }).`
                    : "No cloud file yet."}
                </p>
              )}
            </div>
          </details>
        </div>
      )}

      {dialog === "setup" && (
        <Dialog title="Turn on encryption" onClose={() => setDialog(null)}>
          <PassphraseDialog
            busy={busy}
            submitLabel="Turn on encryption"
            onSubmit={setupEncryption}
            intro="Your data is encrypted before it leaves this PC. Dropbox only stores ciphertext."
            footnote="This device will stay signed in; you can lock it later."
          />
        </Dialog>
      )}
      {dialog === "change" && (
        <Dialog title="Change passphrase" onClose={() => setDialog(null)}>
          <PassphraseDialog
            busy={busy}
            submitLabel="Change passphrase"
            onSubmit={changePassphrase}
            intro="Your current passphrase is checked against Dropbox. Data is merged first, then re-encrypted with the new passphrase."
            footnote="Your other devices will ask for the new passphrase next time they sync."
          />
        </Dialog>
      )}
      {dialog === "disable" && (
        <Dialog title="Turn off encryption" onClose={() => setDialog(null)}>
          <DisableDialog busy={busy} onSubmit={disableEncryption} />
        </Dialog>
      )}
    </div>
  );
}

function ConnectForm({
  info,
  busy,
  appKey,
  setAppKey,
  code,
  setCode,
  onConnect,
  onFinish,
}: {
  info: SyncInfo;
  busy: boolean;
  appKey: string;
  setAppKey: (v: string) => void;
  code: string;
  setCode: (v: string) => void;
  onConnect: () => void;
  onFinish: () => void;
}) {
  return (
    <div className="space-y-3">
      <details className="rounded-md border border-zinc-800 bg-zinc-900 p-3 text-xs text-zinc-500">
        <summary className="cursor-pointer text-zinc-400">
          One-time setup: create your Dropbox app (2 minutes)
        </summary>
        <ol className="mt-2 list-decimal space-y-1 pl-5">
          <li>
            Go to <span className="text-zinc-300">dropbox.com/developers/apps</span> →{" "}
            <span className="text-zinc-300">Create app</span>
          </li>
          <li>
            Choose <span className="text-zinc-300">Scoped access</span> →{" "}
            <span className="text-zinc-300">App folder</span> → name it{" "}
            <span className="text-zinc-300">JobTracker</span>
          </li>
          <li>
            In <span className="text-zinc-300">Permissions</span>, enable{" "}
            <span className="text-zinc-300">files.content.read</span> and{" "}
            <span className="text-zinc-300">files.content.write</span>, then Submit
          </li>
          <li>
            In <span className="text-zinc-300">Settings</span>, copy the{" "}
            <span className="text-zinc-300">App key</span> and paste it below
          </li>
        </ol>
      </details>

      {info.pendingPkce ? (
        <div className="space-y-2">
          <p className="text-xs text-zinc-400">
            Dropbox should be open in your browser. Approve access, copy the code it
            shows, and paste it here:
          </p>
          <div className="flex gap-2">
            <input
              className={`${inputCls} flex-1`}
              value={code}
              onChange={(e) => setCode(e.target.value)}
              placeholder="Paste authorization code"
            />
            <button className="btn-primary" disabled={busy || !code.trim()} onClick={onFinish}>
              {busy ? "Connecting…" : "Finish connecting"}
            </button>
          </div>
        </div>
      ) : (
        <div className="flex gap-2">
          <input
            className={`${inputCls} flex-1`}
            value={appKey}
            onChange={(e) => setAppKey(e.target.value)}
            placeholder="Dropbox App key"
          />
          <button className="btn-primary" disabled={busy || !appKey.trim()} onClick={onConnect}>
            {busy ? "Opening…" : "Connect Dropbox"}
          </button>
        </div>
      )}
    </div>
  );
}

function PassphraseDialog({
  busy,
  submitLabel,
  intro,
  footnote,
  onSubmit,
}: {
  busy: boolean;
  submitLabel: string;
  intro: string;
  footnote: string;
  onSubmit: (passphrase: string) => Promise<string | null>;
}) {
  const [pass, setPass] = useState("");
  const [confirm, setConfirm] = useState("");
  const [err, setErr] = useState<string | null>(null);
  const [strength, setStrength] = useState<Strength | null>(null);
  const mismatch = confirm.length > 0 && pass !== confirm;
  const valid = pass.length > 0 && pass === confirm;

  // Anything is allowed; the meter only tells the user what they are choosing.
  // Debounced so a long passphrase isn't re-scored on every keystroke.
  useEffect(() => {
    if (!pass) {
      setStrength(null);
      return;
    }
    let live = true;
    const timer = setTimeout(() => {
      void estimateStrength(pass)
        .then((next) => {
          if (live) setStrength(next);
        })
        .catch(() => {});
    }, 150);
    return () => {
      live = false;
      clearTimeout(timer);
    };
  }, [pass]);

  return (
    <form
      className="space-y-3"
      onSubmit={(e) => {
        e.preventDefault();
        if (!valid) return;
        setErr(null);
        void onSubmit(pass).then((msg) => {
          if (msg) setErr(msg);
        });
      }}
    >
      <p className="text-xs text-zinc-400">{intro}</p>
      {err && (
        <div className="rounded-md border border-red-900 bg-red-950/50 px-3 py-2 text-xs text-red-300">
          {err}
        </div>
      )}
      <div>
        <label className="label">New passphrase</label>
        <PassField value={pass} onChange={setPass} placeholder="Choose a passphrase" />
        {strength && <StrengthMeter strength={strength} />}
      </div>
      <div>
        <label className="label">Confirm passphrase</label>
        <PassField value={confirm} onChange={setConfirm} placeholder="Type it again" />
        {mismatch && <p className="mt-1 text-xs text-red-300">The two don't match.</p>}
      </div>
      <div className="rounded-md border border-amber-900/60 bg-amber-950/30 px-3 py-2 text-xs text-amber-200">
        There is no reset. If you lose this passphrase and this device, the Dropbox copy
        can't be recovered. Write it down.
      </div>
      <p className="text-[11px] text-zinc-500">{footnote}</p>
      <div className="flex justify-end gap-2 pt-1">
        <button type="submit" className="btn-primary" disabled={!valid || busy}>
          {busy ? "Working…" : submitLabel}
        </button>
      </div>
    </form>
  );
}

const STRENGTH_STYLES = [
  { bar: "bg-red-500", text: "text-red-300" },
  { bar: "bg-orange-500", text: "text-orange-300" },
  { bar: "bg-amber-400", text: "text-amber-200" },
  { bar: "bg-lime-400", text: "text-lime-300" },
  { bar: "bg-emerald-400", text: "text-emerald-300" },
] as const;

/** Five-segment strength bar with zxcvbn's reason, when it has one. Nothing
 * here blocks the choice — it is there so the trade-off is visible. */
function StrengthMeter({ strength }: { strength: Strength }) {
  const style = STRENGTH_STYLES[strength.score];
  const filled = strength.score + 1;
  const note =
    strength.warning ??
    strength.suggestions[0] ??
    (strength.score <= 1
      ? "Easy to guess. You can still use it, but a few extra words would help."
      : null);

  return (
    <div className="mt-2 space-y-1" aria-live="polite">
      <div className="flex items-center gap-2">
        <div className="flex h-1.5 flex-1 gap-1">
          {STRENGTH_STYLES.map((_, i) => (
            <span
              key={i}
              className={`h-full flex-1 rounded-full ${i < filled ? style.bar : "bg-zinc-800"}`}
            />
          ))}
        </div>
        <span className={`w-20 shrink-0 text-right text-[11px] ${style.text}`}>
          {strength.label}
        </span>
      </div>
      {note && <p className="text-[11px] text-zinc-500">{note}</p>}
    </div>
  );
}

function DisableDialog({
  busy,
  onSubmit,
}: {
  busy: boolean;
  onSubmit: () => Promise<string | null>;
}) {
  const [understood, setUnderstood] = useState(false);
  const [err, setErr] = useState<string | null>(null);
  return (
    <div className="space-y-3">
      <p className="text-xs text-zinc-400">
        The next upload replaces your encrypted Dropbox file with plain text. Anyone with
        access to that Dropbox account could read your data.
      </p>
      {err && (
        <div className="rounded-md border border-red-900 bg-red-950/50 px-3 py-2 text-xs text-red-300">
          {err}
        </div>
      )}
      <label className="flex cursor-pointer items-start gap-2 text-xs text-zinc-300">
        <input
          type="checkbox"
          checked={understood}
          onChange={(e) => setUnderstood(e.target.checked)}
          className="mt-0.5 h-4 w-4 accent-zinc-600"
        />
        I understand Dropbox will store my data as plain text.
      </label>
      <div className="flex justify-end gap-2">
        <button
          className="btn-danger"
          disabled={!understood || busy}
          onClick={() => {
            setErr(null);
            void onSubmit().then((msg) => {
              if (msg) setErr(msg);
            });
          }}
        >
          {busy ? "Working…" : "Turn off encryption"}
        </button>
      </div>
    </div>
  );
}

function Dialog({
  title,
  onClose,
  children,
}: {
  title: string;
  onClose: () => void;
  children: ReactNode;
}) {
  return (
    <div className="fixed inset-0 z-50 flex items-center justify-center bg-black/60 p-8">
      <div className="w-full max-w-md overflow-hidden rounded-xl border border-zinc-800 bg-zinc-900 shadow-2xl">
        <div className="flex items-center justify-between border-b border-zinc-800 px-5 py-3">
          <h2 className="text-sm font-semibold text-zinc-200">{title}</h2>
          <button className="btn-ghost px-2" onClick={onClose} aria-label="Close">
            ✕
          </button>
        </div>
        <div className="px-5 py-4">{children}</div>
      </div>
    </div>
  );
}

/** Password field with the custom Show/Hide eye (the WebView2 one is hidden
 * in CSS because it behaves badly). */
function PassField({
  value,
  onChange,
  placeholder,
  className = "",
}: {
  value: string;
  onChange: (v: string) => void;
  placeholder: string;
  className?: string;
}) {
  const [show, setShow] = useState(false);
  return (
    <div className={`relative ${className}`}>
      <input
        type={show ? "text" : "password"}
        className={`${inputCls} input-action w-full`}
        value={value}
        onChange={(e) => onChange(e.target.value)}
        placeholder={placeholder}
        autoComplete="off"
        spellCheck={false}
      />
      <button
        type="button"
        className="absolute inset-y-0 right-0 flex w-9 cursor-pointer items-center justify-center rounded-r-md text-zinc-500 transition-colors hover:text-zinc-200 focus-visible:text-zinc-200 focus-visible:outline-none"
        onMouseDown={(e) => e.preventDefault()}
        onClick={() => setShow((v) => !v)}
        aria-label={show ? "Hide passphrase" : "Show passphrase"}
        aria-pressed={show}
        title={show ? "Hide passphrase" : "Show passphrase"}
      >
        <svg
          viewBox="0 0 24 24"
          fill="none"
          stroke="currentColor"
          strokeWidth="1.8"
          strokeLinecap="round"
          strokeLinejoin="round"
          className="h-4 w-4"
          aria-hidden="true"
        >
          <path d="M2 12s3.6-7 10-7 10 7 10 7-3.6 7-10 7S2 12 2 12Z" />
          <circle cx="12" cy="12" r="3" />
          {show && <path d="m3 3 18 18" />}
        </svg>
      </button>
    </div>
  );
}

function friendly(e: unknown): string {
  const raw = e instanceof Error ? e.message : String(e);
  if (raw.startsWith("PASSPHRASE_PULL_MISMATCH:")) {
    return "This device's passphrase doesn't match the cloud file. Lock this device, then unlock with the passphrase used on your other device.";
  }
  if (raw.startsWith("PASSPHRASE_MISMATCH:")) {
    return "The cloud file was encrypted with a different passphrase. Lock this device, then unlock with the current one.";
  }
  return raw.replace(/^SYNC_LOCKED:\s*/, "");
}

function fmt(value: string): string {
  return value.slice(0, 16).replace("T", " ");
}

const inputCls = "input px-2 py-1 text-sm";
