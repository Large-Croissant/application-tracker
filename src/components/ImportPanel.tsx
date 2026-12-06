import { useRef, useState } from "react";
import { convertEmailNotes, importApplications, importDuplicateReport } from "../lib/api";
import { copyText } from "../lib/clipboard";
import {
  FLOSA_SCRIPT,
  parseFlosaFile,
  type FlosaFile,
  type ParsedImport,
  type ParseStats,
} from "../lib/flosa";
import {
  STATUSES,
  type DuplicateMatch,
  type DuplicateReport,
  type EmailConversionReport,
} from "../types";

/** What to do with an incoming row that already exists in the tracker. */
type Decision = "merge" | "skip" | "new";

interface Props {
  /** Refreshes the applications list after a successful import. */
  onImported: () => void;
}

const STATUS_COLORS: Record<string, string> = {
  applied: "bg-sky-400",
  acknowledged: "bg-cyan-400",
  interviewing: "bg-amber-400",
  offer: "bg-emerald-400",
  accepted: "bg-green-400",
  rejected: "bg-red-400",
  ghosted: "bg-zinc-400",
  withdrawn: "bg-zinc-500",
};

/** Settings → Import from Flosa: pick the captured JSON, review the mapping,
 * import everything in one transaction. */
export default function ImportPanel({ onImported }: Props) {
  const fileRef = useRef<HTMLInputElement>(null);
  const [fileName, setFileName] = useState<string | null>(null);
  const [items, setItems] = useState<ParsedImport[] | null>(null);
  const [stats, setStats] = useState<ParseStats | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [result, setResult] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  const [replace, setReplace] = useState(false);
  const [copiedScript, setCopiedScript] = useState(false);
  const [report, setReport] = useState<DuplicateReport | null>(null);
  const [decisions, setDecisions] = useState<Record<number, Decision>>({});
  /** File pasted emails as correspondence instead of timeline text. */
  const [fileEmails, setFileEmails] = useState(true);
  /** One-off conversion of email-like notes on rows imported earlier. */
  const [conversion, setConversion] = useState<EmailConversionReport | null>(null);
  const [converting, setConverting] = useState(false);

  const matches = report?.matches ?? [];
  const matchByIndex = new Map(matches.map((m) => [m.index, m]));
  const emailCount = items?.reduce((n, it) => n + it.emails.length, 0) ?? 0;
  /** With "replace" on, earlier Flosa rows are deleted first, so merging into
   * one of them is impossible — those matches are forced to a fresh import. */
  const isLocked = (m: DuplicateMatch) => replace && m.sameSource;
  const decisionFor = (m: DuplicateMatch): Decision =>
    isLocked(m) ? "new" : (decisions[m.index] ?? "merge");
  const mergeCount = matches.filter((m) => decisionFor(m) === "merge").length;
  const skipCount = matches.filter((m) => decisionFor(m) === "skip").length;
  const newCount = (items?.length ?? 0) - mergeCount - skipCount;

  function setAll(value: Decision) {
    const next: Record<number, Decision> = { ...decisions };
    for (const m of matches) {
      if (!isLocked(m)) next[m.index] = value;
    }
    setDecisions(next);
  }

  /** The wire payload for one row. With email filing on, the milestone entry
   * keeps only its label and the pasted body travels as correspondence. */
  function payloadFor(it: ParsedImport) {
    const events = it.events.map((ev) => ({ ...ev }));
    const correspondence: unknown[] = [];
    if (fileEmails) {
      for (const mail of it.emails) {
        const ev = events[mail.eventIndex];
        if (ev) ev.note = mail.label;
        correspondence.push({
          occurredAt: mail.occurredAt,
          kind: mail.kind,
          body: mail.body,
          eventIndex: mail.eventIndex,
        });
      }
    }
    return { ...it.input, events, correspondence };
  }

  async function pickFile(file: File) {
    setError(null);
    setResult(null);
    setItems(null);
    setStats(null);
    setReport(null);
    setDecisions({});
    setFileName(file.name);
    try {
      const raw = JSON.parse(await file.text()) as FlosaFile;
      if (!Array.isArray(raw.list)) throw new Error("No application list found in this file.");
      const parsed = parseFlosaFile(raw);
      setItems(parsed.items);
      setStats(parsed.stats);
      const payload = parsed.items.map(payloadFor);
      try {
        const dupes = await importDuplicateReport(payload);
        setReport(dupes);
        const defaults: Record<number, Decision> = {};
        for (const m of dupes.matches) defaults[m.index] = "merge";
        setDecisions(defaults);
      } catch (e) {
        setReport({ matches: [], checked: parsed.items.length });
        setError(
          `Couldn't check for existing applications: ${e instanceof Error ? e.message : String(e)}`,
        );
      }
    } catch (e) {
      setError(e instanceof Error ? e.message : String(e));
    }
  }

  async function runImport() {
    if (!items) return;
    setBusy(true);
    setError(null);
    try {
      const inserts: unknown[] = [];
      const merges: unknown[] = [];
      items.forEach((it, index) => {
        const match = matchByIndex.get(index);
        const decision = match ? decisionFor(match) : "new";
        if (decision === "skip") return;
        const payload = payloadFor(it);
        if (decision === "merge" && match) {
          merges.push({ targetId: match.appId, ...payload });
        } else {
          inserts.push(payload);
        }
      });
      const res = await importApplications(inserts, replace, merges);
      const parts = [
        `${res.imported} applications and ${res.events} timeline events imported`,
      ];
      if (res.merged > 0) {
        parts.push(`${res.merged} merged (${res.mergedEvents} new timeline events)`);
      }
      if (res.emails > 0) parts.push(`${res.emails} pasted emails filed as correspondence`);
      if (res.replaced > 0) parts.push(`${res.replaced} earlier Flosa rows replaced`);
      setResult(`${parts.join(", ")}.`);
      onImported();
    } catch (e) {
      setError(e instanceof Error ? e.message : String(e));
    } finally {
      setBusy(false);
    }
  }

  return (
    <div className="rounded-lg border border-zinc-800 bg-zinc-900/50 p-4">
      {/* Don't have the file yet? Get it from your Flosa account. */}
      <div className="mb-3 rounded-md border border-zinc-800 bg-zinc-900 p-3">
        <div className="mb-2 text-xs font-medium text-zinc-400">
          Don't have the file yet? Get it from your Flosa account:
        </div>
        <ol className="mb-3 list-decimal space-y-1 pl-5 text-xs text-zinc-500">
          <li>
            Log in to <span className="text-zinc-300">my.flosa.app</span> in your browser
          </li>
          <li>
            Press <kbd className="rounded bg-zinc-800 px-1.5 text-zinc-300">F12</kbd> and open the{" "}
            <span className="text-zinc-300">Console</span> tab
          </li>
          <li>
            Paste the script below, press <span className="text-zinc-300">Enter</span>, and wait — it
            gathers every application and its history
          </li>
          <li>
            <span className="text-zinc-300">flosa_full.json</span> downloads automatically — then
            choose it below
          </li>
        </ol>
        <button
          className="btn"
          onClick={async () => {
            if (await copyText(FLOSA_SCRIPT)) {
              setCopiedScript(true);
              setTimeout(() => setCopiedScript(false), 2000);
            }
          }}
        >
          {copiedScript ? "Script copied ✓ — paste it in the console" : "Copy the Flosa export script"}
        </button>
      </div>

      <div className="flex flex-wrap items-center gap-2">
        <button className="btn" onClick={() => fileRef.current?.click()} disabled={busy}>
          {fileName ? `File: ${fileName}` : "Choose JSON file…"}
        </button>
        <input
          ref={fileRef}
          type="file"
          accept=".json,application/json"
          className="hidden"
          onChange={(e) => {
            const f = e.target.files?.[0];
            if (f) void pickFile(f);
            e.target.value = "";
          }}
        />
        {items && (
          <>
            <label className="flex cursor-pointer items-center gap-2 text-xs text-zinc-400">
              <input
                type="checkbox"
                checked={replace}
                onChange={(e) => setReplace(e.target.checked)}
                className="h-4 w-4 accent-zinc-600"
              />
              Replace previously imported Flosa rows
              <span className="text-zinc-600">(deletes them and any edits you made)</span>
            </label>
            {emailCount > 0 && (
              <label className="flex cursor-pointer items-center gap-2 text-xs text-zinc-400">
                <input
                  type="checkbox"
                  checked={fileEmails}
                  onChange={(e) => setFileEmails(e.target.checked)}
                  className="h-4 w-4 accent-zinc-600"
                />
                File {emailCount} pasted email{emailCount === 1 ? "" : "s"} as correspondence
              </label>
            )}
            <button
              className="btn-primary"
              onClick={() => void runImport()}
              disabled={busy || result !== null}
            >
              {busy
                ? "Importing…"
                : result
                  ? "Imported ✓"
                  : `Import ${newCount} new${mergeCount > 0 ? `, merge ${mergeCount}` : ""}${
                      skipCount > 0 ? `, skip ${skipCount}` : ""
                    }`}
            </button>
          </>
        )}
      </div>

      {error && <p className="mt-2 text-sm text-red-300">{error}</p>}
      {result && <p className="mt-2 text-sm text-emerald-300">{result}</p>}

      {items && matches.length > 0 && (
        <div className="mt-3 rounded-md border border-zinc-800 bg-zinc-900 p-3">
          <div className="flex flex-wrap items-center justify-between gap-2">
            <div className="text-xs text-zinc-400">
              {matches.length} of {items.length} rows already exist in your tracker
              {replace && matches.some((m) => m.sameSource) ? " — earlier Flosa rows will be replaced" : ""}
            </div>
            <div className="flex gap-1">
              <button
                className="btn-ghost px-2 py-0.5 text-[11px]"
                disabled={busy}
                onClick={() => setAll("merge")}
              >
                Merge all
              </button>
              <button
                className="btn-ghost px-2 py-0.5 text-[11px]"
                disabled={busy}
                onClick={() => setAll("skip")}
              >
                Skip all
              </button>
              <button
                className="btn-ghost px-2 py-0.5 text-[11px]"
                disabled={busy}
                onClick={() => setAll("new")}
              >
                Import all as new
              </button>
            </div>
          </div>
          <ul className="mt-2 space-y-1.5">
            {matches.map((m) => {
              const incoming = items[m.index];
              const locked = isLocked(m);
              return (
                <li key={m.index} className="flex flex-wrap items-center gap-x-2 gap-y-1 text-xs">
                  <span className="truncate text-zinc-300">
                    {incoming.input.company} — {incoming.input.role}
                  </span>
                  <span className="text-zinc-600">
                    already: {m.status} · {m.appliedAt ?? "no date"} · {m.source || "added by you"}
                    {m.matchedBy === "postingUrl" ? " · same posting link" : ""}
                  </span>
                  {locked ? (
                    <span className="ml-auto rounded border border-amber-900 px-1.5 py-0.5 text-amber-300">
                      replaced
                    </span>
                  ) : (
                    <select
                      className="input ml-auto w-32 py-0.5 text-xs"
                      value={decisionFor(m)}
                      onChange={(e) =>
                        setDecisions((d) => ({ ...d, [m.index]: e.target.value as Decision }))
                      }
                      aria-label={`What to do with ${incoming.input.company} — ${incoming.input.role}`}
                    >
                      <option value="merge">Merge</option>
                      <option value="skip">Skip</option>
                      <option value="new">Import as new</option>
                    </select>
                  )}
                </li>
              );
            })}
          </ul>
          <p className="mt-2 text-[11px] text-zinc-600">
            Merge fills only the fields that are empty on your copy, keeps your status and notes, and
            adds just the timeline events it doesn't already have. Nothing is ever deleted.
          </p>
        </div>
      )}

      {stats && items && (
        <div className="mt-3 space-y-2 border-t border-zinc-800 pt-3">
          <div className="flex flex-wrap gap-2 text-xs">
            {Object.entries(stats.byStatus).map(([status, n]) => (
              <span
                key={status}
                className="inline-flex items-center gap-1.5 rounded-full bg-zinc-800 px-2 py-1 text-zinc-300"
              >
                <span className={`h-1.5 w-1.5 rounded-full ${STATUS_COLORS[status] ?? "bg-zinc-500"}`} />
                {STATUSES.find((s) => s.value === status)?.label ?? status}: {n}
              </span>
            ))}
          </div>
          {stats.mergedRows > 0 && (
            <p className="text-xs text-amber-300">
              {stats.mergedRows} duplicate row{stats.mergedRows === 1 ? "" : "s"} in the file were
              merged into a single application.
            </p>
          )}
          {stats.emails > 0 && (
            <p className="text-xs text-sky-300">
              {stats.emails} pasted email{stats.emails === 1 ? "" : "s"} found — filed as
              correspondence with the full text, keeping the timeline readable.
            </p>
          )}
          {stats.placeholders > 0 && (
            <p className="text-xs text-zinc-500">
              {stats.placeholders} empty Flosa placeholder note
              {stats.placeholders === 1 ? "" : "s"} will be dropped.
            </p>
          )}
          <p className="text-xs text-zinc-500">
            {stats.events} timeline events in this file (status changes drive the flow chart).
            Salaries are parsed into numbers (ranges kept as ranges); the original text is stored
            in each application's notes.
          </p>
          {stats.issues.length > 0 && (
            <ul className="space-y-0.5 text-xs text-amber-300">
              {stats.issues.map((s, i) => (
                <li key={i}>{s}</li>
              ))}
            </ul>
          )}
          <details className="text-xs text-zinc-500">
            <summary className="cursor-pointer text-zinc-400">Preview first 10 rows</summary>
            <ul className="mt-1 space-y-0.5">
              {items.slice(0, 10).map((it, i) => (
                <li key={i} className="truncate">
                  <span className="text-zinc-300">
                    {it.input.company} — {it.input.role}
                  </span>{" "}
                  · {it.input.status} · {it.input.appliedAt ?? "no date"} ·{" "}
                  {it.milestones} milestones
                  {it.emails.length > 0 ? ` · ${it.emails.length} emails` : ""}
                </li>
              ))}
            </ul>
          </details>
        </div>
      )}

      <div className="mt-4 rounded-md border border-zinc-800 bg-zinc-900 p-3">
        <div className="text-xs font-medium text-zinc-400">Already imported from Flosa?</div>
        <p className="mt-1 text-xs text-zinc-600">
          Earlier imports kept the pasted emails inside timeline notes. This moves them into
          correspondence in place — nothing is deleted and your edits are kept.
        </p>
        <div className="mt-2 flex flex-wrap items-center gap-2">
          {conversion && !conversion.dryRun ? (
            <span className="text-xs text-emerald-300">
              Done: {conversion.emails} email{conversion.emails === 1 ? "" : "s"} filed,{" "}
              {conversion.placeholders} placeholder note
              {conversion.placeholders === 1 ? "" : "s"} cleaned.
            </span>
          ) : (
            <>
              <button
                className="btn"
                disabled={converting}
                onClick={async () => {
                  setConverting(true);
                  setError(null);
                  try {
                    setConversion(await convertEmailNotes(true));
                  } catch (e) {
                    setError(e instanceof Error ? e.message : String(e));
                  } finally {
                    setConverting(false);
                  }
                }}
              >
                {converting ? "Checking…" : "Check existing imports"}
              </button>
              {conversion && (
                <button
                  className="btn-primary"
                  disabled={converting || conversion.emails + conversion.placeholders === 0}
                  onClick={async () => {
                    setConverting(true);
                    setError(null);
                    try {
                      setConversion(await convertEmailNotes(false));
                      onImported();
                    } catch (e) {
                      setError(e instanceof Error ? e.message : String(e));
                    } finally {
                      setConverting(false);
                    }
                  }}
                >
                  {conversion.emails + conversion.placeholders === 0
                    ? "Nothing to convert"
                    : `Convert ${conversion.emails} email${conversion.emails === 1 ? "" : "s"}${
                        conversion.placeholders > 0
                          ? ` + clean ${conversion.placeholders} placeholder${
                              conversion.placeholders === 1 ? "" : "s"
                            }`
                          : ""
                      }`}
                </button>
              )}
              {conversion && (
                <span className="text-xs text-zinc-500">
                  across {conversion.applications} application
                  {conversion.applications === 1 ? "" : "s"}
                </span>
              )}
            </>
          )}
        </div>
      </div>
    </div>
  );
}
