/**
 * Flosa import: parses the JSON captured from my.flosa.app (the { list,
 * details } bundle produced by the collection script) and maps it onto
 * JobTracker's model:
 *
 *   list item (jobTitle, jobSalary, jobCompanyName, status 0..6, jobUrl,
 *   parsedLocationStr, date)  →  Application row
 *   detail page milestones ("Application Acknowledgement", "Interview",
 *   "Rejected", "Ghosted", …)  →  timeline events, including the
 *   status_change entries with "old → new" notes that drive the flow chart.
 *
 * Flosa's status enum (from its own JS):
 *   0 No Update · 1 Offer · 2 Rejected · 3 Offer Accepted · 4 Offer Rejected
 *   5 Ghosted · 6 On Going
 */

import type { ApplicationInput, EventKind } from "../types";

/**
 * The one-shot collection script for Flosa users: paste it into the browser
 * console on my.flosa.app (logged in) and it pages through every application,
 * fetches each application's page (its milestone history is embedded), and
 * downloads `flosa_full.json` — the exact shape parseFlosaFile expects.
 * Kept next to the parser so the two stay in sync.
 */
export const FLOSA_SCRIPT = `(async () => {
  const save = (name, text) => {
    const a = document.createElement("a");
    a.href = URL.createObjectURL(new Blob([text], { type: "application/json" }));
    a.download = name;
    a.click();
  };
  const post = (body) =>
    fetch("/api/v1/applications", {
      method: "POST",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify(body),
    }).then((r) => r.json());
  const collect = async (extra = {}) => {
    const out = [];
    for (let page = 0; page < 20; page++) {
      const res = await post({ page, pageSize: 50, ...extra });
      const arr = Array.isArray(res) ? res : (res?.data ?? []);
      if (!arr.length) break;
      out.push(...arr);
      if (arr.length < 50) break;
      await new Promise((r) => setTimeout(r, 250));
    }
    return out;
  };
  const active = await collect();
  console.log("active:", active.length);
  const archived = await collect({ archived: true });
  console.log("archived:", archived.length);
  const seen = new Set();
  const list = [...active, ...archived].filter((a) => (seen.has(a.id) ? false : (seen.add(a.id), true)));
  console.log("TOTAL:", list.length);
  const details = [];
  for (let i = 0; i < list.length; i++) {
    details.push({ id: list[i].id, html: await fetch("/applications/" + list[i].id).then((r) => r.text()).catch(() => "") });
    if (i % 10 === 0) console.log("details", i + 1, "/", list.length);
    await new Promise((r) => setTimeout(r, 200));
  }
  console.log("done:", details.filter((d) => d.html).length, "of", list.length);
  save("flosa_full.json", JSON.stringify({ list, details }));
  console.log("Downloaded flosa_full.json — check your Downloads folder.");
})();`;

export interface FlosaUpdate {
  name: string;
  datetime: number;
  notes?: string;
  cancelled?: boolean;
}

export interface FlosaApp {
  id: string;
  jobTitle: string;
  jobSalary: string | null;
  jobCompanyName: string;
  status: number;
  jobUrl: string | null;
  parsedLocationStr: string | null;
  date: number;
  tags?: unknown[];
}

export interface FlosaDetail {
  id: string;
  html?: string;
  /** already-extracted updates (our normalized dump) */
  updates?: FlosaUpdate[];
}

export interface FlosaFile {
  list: FlosaApp[];
  details?: FlosaDetail[];
}

export interface ParsedEvent {
  occurredAt: string;
  kind: EventKind;
  note: string;
}

export interface ParsedImport {
  input: ApplicationInput;
  /** Prebuilt timeline entries (status trail + milestone events). */
  events: ParsedEvent[];
  /** Pasted emails found on this application's milestones. */
  emails: ParsedEmail[];
  /** Placeholder-only notes that were dropped (`$1a` and friends). */
  placeholders: number;
  /** Extra info shown in the preview, not stored. */
  milestones: number;
}

/** A pasted email body found in a milestone's notes, ready to become a
 * correspondence item instead of a wall of text inside a timeline note. */
export interface ParsedEmail {
  occurredAt: string;
  /** email | call | meeting — the medium of the pasted text. */
  kind: string;
  body: string;
  /** Index into `ParsedImport.events` for the milestone it was pasted onto. */
  eventIndex: number;
  /** Milestone name, used as the timeline note once the body moves out. */
  label: string;
}

export interface ParseStats {
  total: number;
  byStatus: Record<string, number>;
  events: number;
  issues: string[];
  /** Rows collapsed because they described the same company + role. */
  mergedRows: number;
  /** Pasted emails that can be filed as correspondence. */
  emails: number;
  /** Placeholder-only notes that will be dropped instead of imported. */
  placeholders: number;
}

// ---------- Next.js flight extraction (detail pages embed milestones) ----------

function scanFlight(html: string): string {
  const MARK = 'self.__next_f.push([1,';
  let flight = "";
  let pos = 0;
  for (;;) {
    const i = html.indexOf(MARK, pos);
    if (i === -1) break;
    let q = i + MARK.length;
    while (html[q] === " ") q++;
    if (html[q] !== '"') {
      pos = i + MARK.length;
      continue;
    }
    let j = q + 1;
    let escaped = false;
    while (j < html.length) {
      const c = html[j];
      if (escaped) escaped = false;
      else if (c === "\\") escaped = true;
      else if (c === '"') break;
      j++;
    }
    try {
      flight += JSON.parse(html.slice(q, j + 1));
    } catch {
      // skip malformed push
    }
    pos = j + 1;
  }
  return flight;
}

/** Extracts the balanced-bracket JSON value starting at `start`. */
function extractBracket(flight: string, start: number): unknown {
  let depth = 0;
  let inStr = false;
  let esc = false;
  for (let i = start; i < flight.length; i++) {
    const c = flight[i];
    if (inStr) {
      if (esc) esc = false;
      else if (c === "\\") esc = true;
      else if (c === '"') inStr = false;
      continue;
    }
    if (c === '"') inStr = true;
    else if (c === "{" || c === "[") depth++;
    else if (c === "}" || c === "]") {
      depth--;
      if (depth === 0) return JSON.parse(flight.slice(start, i + 1));
    }
  }
  return null;
}

function updatesFromDetail(detail: FlosaDetail): FlosaUpdate[] {
  if (Array.isArray(detail.updates)) return detail.updates;
  if (!detail.html) return [];
  const flight = scanFlight(detail.html);
  const i = flight.indexOf("initialUpdates");
  if (i === -1) return [];
  const bracket = flight.indexOf("[", i);
  if (bracket === -1) return [];
  const arr = extractBracket(flight, bracket);
  return Array.isArray(arr) ? (arr as FlosaUpdate[]) : [];
}

/** Pulls the application object embedded in the detail flight (its `notes`
 * field holds the content the user pasted into Flosa). */
export function applicationFromDetail(detail: FlosaDetail): { notes?: string } {
  if (!detail.html) return {};
  const flight = scanFlight(detail.html);
  const i = flight.indexOf("initialApplication");
  if (i === -1) return {};
  const brace = flight.indexOf("{", i);
  if (brace === -1) return {};
  const obj = extractBracket(flight, brace) as { notes?: string } | null;
  return obj && typeof obj.notes === "string" ? { notes: obj.notes } : {};
}

/** Very small HTML → text converter for pasted editor content. */
export function htmlToText(html: string): string {
  return html
    .replace(/<br\s*\/?>/gi, "\n")
    .replace(/<\/(p|div|li|h[1-6])>/gi, "\n")
    .replace(/<li[^>]*>/gi, "• ")
    .replace(/<[^>]+>/g, "")
    .replace(/&nbsp;/gi, " ")
    .replace(/&amp;/gi, "&")
    .replace(/&lt;/gi, "<")
    .replace(/&gt;/gi, ">")
    .replace(/&#39;|&apos;/gi, "'")
    .replace(/&quot;/gi, '"')
    .replace(/\n{3,}/g, "\n\n")
    .trim();
}

// ---------- salary ----------

export function parseSalary(
  raw: string | null | undefined,
): { amount: number | null; max: number | null; period: string } {
  if (!raw || !raw.trim()) return { amount: null, max: null, period: "" };
  const s = raw.replace(/[–—]/g, "-").replace(/\s+/g, " ").toLowerCase();
  const period = /per hour|per hr|\/hr|hourly|\/h\b/.test(s)
    ? "hourly"
    : /per year|per yr|\/yr|annum|annual|per annum/.test(s)
      ? "yearly"
      : "";
  const number = (part: string): number | null => {
    const m = part.replace(/[$,\s]/g, "").match(/^(\d+(?:\.\d+)?)([km])?/i);
    if (!m) return null;
    let v = parseFloat(m[1]);
    if (m[2]?.toLowerCase() === "k") v *= 1000;
    else if (m[2]?.toLowerCase() === "m") v *= 1_000_000;
    return v;
  };
  const parts = s.split("-");
  const amount = number(parts[0]);
  let max = parts.length > 1 ? number(parts[1]) : null;
  // "$26.44 - $33.66" with no stated period is hourly by inspection.
  const impliedHourly = !period && amount !== null && amount < 200 && (max ?? 0) < 200;
  return {
    amount,
    max,
    period: period || (impliedHourly ? "hourly" : ""),
  };
}

// ---------- dates ----------

function epochToIso(ms: number | undefined): string | null {
  if (!ms) return null;
  const d = new Date(ms);
  if (Number.isNaN(d.getTime())) return null;
  return `${d.getFullYear()}-${String(d.getMonth() + 1).padStart(2, "0")}-${String(
    d.getDate(),
  ).padStart(2, "0")}`;
}

/** `YYYY-MM-DDTHH:MM` in local time — Flosa milestones carry real times. */
function epochToIsoTime(ms: number | undefined): string | null {
  if (!ms) return null;
  const d = new Date(ms);
  if (Number.isNaN(d.getTime())) return null;
  const date = epochToIso(ms) ?? "";
  const time = `${String(d.getHours()).padStart(2, "0")}:${String(d.getMinutes()).padStart(2, "0")}`;
  return `${date}T${time}`;
}

// ---------- status mapping ----------

const INTERVIEW_RE = /interview|prescreen/i;

/** Maps Flosa's status int + milestone names onto our status vocabulary. */
export function mapStatus(
  flosaStatus: number,
  updates: FlosaUpdate[],
): { status: string; why: string } {
  const live = updates.filter((u) => !u.cancelled);
  const hasAck = live.some((u) => /acknowledg/i.test(u.name));
  const hasInterview = live.some((u) => INTERVIEW_RE.test(u.name));
  switch (flosaStatus) {
    case 0:
      return { status: "applied", why: "No Update → sent, no response" };
    case 1:
      return { status: "offer", why: "Offer" };
    case 2:
      return { status: "rejected", why: "Rejected" };
    case 3:
      return { status: "accepted", why: "Offer accepted" };
    case 4:
      return { status: "withdrawn", why: "Offer rejected (you declined) → withdrawn" };
    case 5:
      return { status: "ghosted", why: "Ghosted" };
    case 6:
      return hasInterview
        ? { status: "interviewing", why: "On Going + interview milestone" }
        : hasAck
          ? { status: "acknowledged", why: "On Going + acknowledgement" }
          : { status: "applied", why: "On Going with no milestones → applied" };
    default:
      return { status: "applied", why: `Unknown Flosa status ${flosaStatus}` };
  }
}

// ---------- pasted-email detection ----------
//
// Flosa stores what the user pasted into a milestone's notes: usually a whole
// acknowledgement or rejection email, with no From:/Subject: headers. Detection
// is therefore content-based: a greeting plus a sign-off or application
// boilerplate. Short personal notes must stay notes.

const EMAIL_GREETINGS = [
  "dear ",
  "hello",
  "hi ",
  "hi!",
  "hey",
  "greetings",
  "good morning",
  "good afternoon",
  "good evening",
  "thank you",
];

const EMAIL_SIGNOFFS = [
  "sincerely",
  "best regards",
  "kind regards",
  "warm regards",
  "regards,",
  "best,",
  "thanks,",
  "thank you,",
  "cheers,",
];

const EMAIL_BOILERPLATE = [
  "thank you",
  "thank you for",
  "your application",
  "we have received",
  "we received your",
  "we will review",
  "we'll review",
  "we are reviewing",
  "unfortunately",
  "moving forward",
  "next steps",
  "regret to inform",
  "appreciate your interest",
  "your interest in",
  "application has been received",
  "confirm that we have received",
];

/** True when the text is nothing but Flosa's editor placeholder tokens
 * (`$1a`, `$1b`, …). Those are junk, not content. */
export function isPlaceholderNote(text: string): boolean {
  const tokens = text.trim().split(/\s+/);
  return tokens.length > 0 && tokens.every((t) => /^\$1[a-z]$/.test(t));
}

/** Content-based check for a pasted email body. The greeting may sit after a
 * date/address block (formal letters), so it is also looked for in the first
 * few lines. */
export function looksLikeEmail(text: string): boolean {
  const body = text.trim();
  if (body.length < 80) return false;
  const lower = body.toLowerCase();
  const head = lower.slice(0, 400);
  const first = lower.split("\n").find((l) => l.trim()) ?? "";
  const greeting =
    EMAIL_GREETINGS.some((g) => first.startsWith(g)) ||
    EMAIL_GREETINGS.some((g) => head.includes(`\n${g}`));
  const signoff = EMAIL_SIGNOFFS.some((s) => lower.includes(s));
  const boiler = EMAIL_BOILERPLATE.filter((b) => lower.includes(b)).length;
  const hasAddress = /[\w.+-]+@[\w-]+\.[\w.]+/.test(lower);
  return (
    (greeting && (boiler >= 1 || signoff || hasAddress)) ||
    boiler >= 2 ||
    (hasAddress && boiler >= 1)
  );
}

/** Composes an event note: milestone name, then the user's pasted content
 * (acknowledgement emails, interview notes, …) as readable text below it. */
function eventNote(u: FlosaUpdate): string {
  const body = u.notes ? htmlToText(String(u.notes)) : "";
  return body ? `${u.name}\n\n${body}` : u.name;
}

/** Turns one milestone into a timeline event (kind + note), no status change. */
function milestoneEvent(u: FlosaUpdate): ParsedEvent | null {
  const date = epochToIsoTime(u.datetime);
  if (!date) return null;
  if (/acknowledg/i.test(u.name)) {
    return { occurredAt: date, kind: "email", note: eventNote(u) };
  }
  if (/phone interview/i.test(u.name)) {
    return { occurredAt: date, kind: "call", note: eventNote(u) };
  }
  if (/prescreen/i.test(u.name)) {
    return { occurredAt: date, kind: "call", note: eventNote(u) };
  }
  if (/interview/i.test(u.name)) {
    return { occurredAt: date, kind: "interview", note: eventNote(u) };
  }
  if (/^rejected$/i.test(u.name)) {
    return { occurredAt: date, kind: "decision", note: eventNote(u) };
  }
  if (/offer/i.test(u.name)) {
    return { occurredAt: date, kind: "offer", note: eventNote(u) };
  }
  return { occurredAt: date, kind: "note", note: eventNote(u) };
}

const ARROW = " → ";

/**
 * Builds the status_change trail ("old → new" notes, strictly forward) that
 * the flow chart replays, plus the milestone events themselves.
 */
function buildEvents(
  updates: FlosaUpdate[],
  appliedAt: string | null,
  finalStatus: string,
): { events: ParsedEvent[]; emails: ParsedEmail[]; placeholders: number } {
  const events: ParsedEvent[] = [];
  const emails: ParsedEmail[] = [];
  let placeholders = 0;
  const live = updates
    .filter((u) => !u.cancelled)
    .sort((a, b) => a.datetime - b.datetime);

  if (appliedAt) {
    events.push({ occurredAt: appliedAt, kind: "note", note: "Applied (imported from Flosa)" });
  }

  let last = "applied";
  const change = (to: string, when: string) => {
    if (to === last) return;
    events.push({ occurredAt: when, kind: "status_change", note: `${last}${ARROW}${to}` });
    last = to;
  };

  // Every live milestone becomes a timeline event (with its pasted notes),
  // and the ones that mark a stage also drive the status trail. Chronological.
  for (const u of live) {
    const ev = milestoneEvent(u);
    if (ev) {
      const body = u.notes ? htmlToText(String(u.notes)) : "";
      if (body && isPlaceholderNote(body)) {
        // Flosa's editor leaves bare `$1a` tokens behind — drop them.
        ev.note = u.name;
        placeholders++;
      } else if (body && looksLikeEmail(body)) {
        // Keep the full text on the event for now; the import panel decides
        // whether it moves into a correspondence item.
        emails.push({
          occurredAt: ev.occurredAt,
          kind: ev.kind === "call" || ev.kind === "meeting" ? ev.kind : "email",
          body,
          eventIndex: events.length,
          label: u.name,
        });
      }
      events.push(ev);
    }
    const when = epochToIsoTime(u.datetime) ?? "";
    if (!when) continue;
    if (/acknowledg/i.test(u.name)) change("acknowledged", when);
    else if (INTERVIEW_RE.test(u.name)) change("interviewing", when);
    else if (/^rejected$/i.test(u.name)) change("rejected", when);
    else if (/^ghosted$/i.test(u.name)) change("ghosted", when);
  }

  // Terminal states without a milestone date (e.g. "No Update" + Rejected
  // status recorded later, or nothing recorded): anchor them on the applied
  // date so the app still reaches its current stage in the chart.
  if (last !== finalStatus) {
    const terminal = ["rejected", "ghosted", "withdrawn", "accepted", "offer"];
    if (terminal.includes(finalStatus)) {
      events.push({
        occurredAt: appliedAt ?? "",
        kind: "status_change",
        note: `${last}${ARROW}${finalStatus}`,
      });
    } else if (finalStatus === "acknowledged" || finalStatus === "interviewing") {
      events.push({
        occurredAt: appliedAt ?? "",
        kind: "status_change",
        note: `${last}${ARROW}${finalStatus}`,
      });
    }
  }
  return { events, emails, placeholders };
}

// ---------- duplicate handling ----------

/** Case/punctuation/whitespace-insensitive "same company + role" key. */
export function companyRoleKey(company: string, role: string): string {
  const norm = (s: string) => s.toLowerCase().replace(/[^\p{L}\p{N}]+/gu, " ").trim();
  return `${norm(company)}\u0001${norm(role)}`;
}

/** Folds a duplicate row into the one already collected: earliest applied
 * date, empty fields filled, and the timeline unioned (no repeated events). */
function mergeParsedInto(base: ParsedImport, extra: ParsedImport) {
  // The later application attempt describes where things stand, so its status
  // wins; the earliest date is still what the row is dated by.
  const newer =
    extra.input.appliedAt != null &&
    (base.input.appliedAt == null || extra.input.appliedAt > base.input.appliedAt);
  const status = newer ? extra.input.status : base.input.status;
  const dates = [base.input.appliedAt, extra.input.appliedAt]
    .filter((d): d is string => Boolean(d))
    .sort();
  if (dates.length) base.input.appliedAt = dates[0];
  base.input.status = status;

  if (!base.input.postingUrl && extra.input.postingUrl) base.input.postingUrl = extra.input.postingUrl;
  if (!base.input.location && extra.input.location) base.input.location = extra.input.location;
  if (!base.input.workMode && extra.input.workMode) base.input.workMode = extra.input.workMode;
  if (!base.input.salaryPeriod && extra.input.salaryPeriod) base.input.salaryPeriod = extra.input.salaryPeriod;
  if (base.input.salaryAmount == null && extra.input.salaryAmount != null) {
    base.input.salaryAmount = extra.input.salaryAmount;
  }
  if (base.input.salaryAmountMax == null && extra.input.salaryAmountMax != null) {
    base.input.salaryAmountMax = extra.input.salaryAmountMax;
  }
  if (!base.input.contactName && extra.input.contactName) base.input.contactName = extra.input.contactName;
  if (!base.input.contactEmail && extra.input.contactEmail) base.input.contactEmail = extra.input.contactEmail;
  if (!base.input.postingText && extra.input.postingText) base.input.postingText = extra.input.postingText;
  const extraNotes = extra.input.notes.trim();
  if (extraNotes) {
    if (!base.input.notes.trim()) base.input.notes = extra.input.notes;
    else if (!base.input.notes.includes(extraNotes)) {
      base.input.notes = `${base.input.notes.trimEnd()}\n\n${extraNotes}`;
    }
  }

  const seen = new Set(base.events.map((e) => `${e.occurredAt}|${e.kind}|${e.note}`));
  // Emails point at events by index, so keep the association by object while
  // the two timelines are folded together and re-sorted.
  const emailForEvent = new Map<ParsedEvent, ParsedEmail>();
  for (const m of base.emails) emailForEvent.set(base.events[m.eventIndex], m);
  for (const m of extra.emails) emailForEvent.set(extra.events[m.eventIndex], m);
  for (const ev of extra.events) {
    const key = `${ev.occurredAt}|${ev.kind}|${ev.note}`;
    if (!seen.has(key)) {
      seen.add(key);
      base.events.push(ev);
    }
  }
  base.events.sort((a, b) => a.occurredAt.localeCompare(b.occurredAt));
  base.emails = [];
  base.events.forEach((ev, index) => {
    const mail = emailForEvent.get(ev);
    if (mail) base.emails.push({ ...mail, eventIndex: index });
  });
  base.placeholders += extra.placeholders;
  base.milestones = Math.max(base.milestones, extra.milestones);
}

// ---------- top-level parse ----------

export function parseFlosaFile(raw: FlosaFile): {
  items: ParsedImport[];
  stats: ParseStats;
} {
  const issues: string[] = [];
  const items: ParsedImport[] = [];

  const updatesFor = (app: FlosaApp): FlosaUpdate[] => {
    const d = raw.details?.find((x) => x.id === app.id);
    return d ? updatesFromDetail(d) : [];
  };

  for (const app of raw.list) {
    const company = (app.jobCompanyName ?? "").trim();
    const role = (app.jobTitle ?? "").trim();
    if (!company || !role) {
      issues.push(`Skipped a row without company/role (${company || "?"} / ${role || "?"}).`);
      continue;
    }
    const appliedAt = epochToIso(app.date);
    const updates = updatesFor(app);
    const { status, why } = mapStatus(app.status, updates);

    // The user's own notes from Flosa (pasted email contents etc.).
    const detail = raw.details?.find((x) => x.id === app.id);
    const ownNotes = detail ? htmlToText(applicationFromDetail(detail).notes ?? "") : "";

    const pay = parseSalary(app.jobSalary);
    const salaryNote = app.jobSalary?.trim()
      ? `\n\nSalary as listed in Flosa: "${app.jobSalary.trim()}"`
      : "";
    const importNote = ownNotes ? salaryNote : `Imported from Flosa (${why}).${salaryNote}`;
    const input: ApplicationInput = {
      company,
      role,
      status,
      source: "Flosa import",
      postingUrl: app.jobUrl ?? "",
      location: (app.parsedLocationStr ?? "").trim(),
      workMode: /remote/i.test(app.parsedLocationStr ?? "") ? "remote" : "",
      salaryAmount: pay.amount,
      salaryAmountMax: pay.max,
      salaryCurrency: "USD",
      salaryPeriod: pay.period,
      contactName: "",
      contactEmail: "",
      notes: [ownNotes, importNote.trim()].filter((s) => s).join("\n\n"),
      postingText: "",
      appliedAt,
      nextFollowupAt: null,
    };
    const built = buildEvents(updates, appliedAt, status);
    items.push({
      input,
      events: built.events,
      emails: built.emails,
      placeholders: built.placeholders,
      milestones: updates.filter((u) => !u.cancelled).length,
    });
  }

  // The same job can exist twice in Flosa (re-applied, duplicate record).
  // Collapse rows with the same company + role so the tracker doesn't get two
  // copies; the merged row keeps the earliest date and the union of events.
  const byKey = new Map<string, ParsedImport>();
  const unique: ParsedImport[] = [];
  let mergedRows = 0;
  for (const item of items) {
    const key = companyRoleKey(item.input.company, item.input.role);
    const first = byKey.get(key);
    if (!first) {
      byKey.set(key, item);
      unique.push(item);
      continue;
    }
    mergedRows++;
    mergeParsedInto(first, item);
  }

  const byStatus: Record<string, number> = {};
  let uniqueEvents = 0;
  let emails = 0;
  let placeholders = 0;
  for (const item of unique) {
    byStatus[item.input.status] = (byStatus[item.input.status] ?? 0) + 1;
    uniqueEvents += item.events.length;
    emails += item.emails.length;
    placeholders += item.placeholders;
  }
  return {
    items: unique,
    stats: {
      total: unique.length,
      byStatus,
      events: uniqueEvents,
      issues,
      mergedRows,
      emails,
      placeholders,
    },
  };
}
