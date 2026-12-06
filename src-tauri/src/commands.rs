use crate::db::{
    in_transaction, now_iso, record_tombstones, tombstone_app_tree, tombstone_by_ids, DbState,
};
use crate::models::{
    AnswerInput, Application, ApplicationCorrespondence, ApplicationEvent, ApplicationInput,
    CorrespondenceInput, DuplicateMatch, DuplicateReport, EmailConversionReport, EventInput,
    ImportApplicationInput, ImportBatch, ImportMerge, ImportResult, PreparedAnswer, ProfileField,
    ReferenceContact, ReferenceInput, ResumeInput, ResumeVersion,
};
use std::collections::{HashMap, HashSet};
use std::sync::MutexGuard;
use rusqlite::{params, Connection, Row};
use tauri::State;

/// Maps database errors to user-facing messages.
fn err_msg(e: rusqlite::Error) -> String {
    match e {
        rusqlite::Error::QueryReturnedNoRows => "Application not found.".to_string(),
        e => e.to_string(),
    }
}

/// Locks the shared connection; the guard lives for the duration of the command.
fn lock_db<'a>(state: &'a State<'a, DbState>) -> Result<MutexGuard<'a, Connection>, String> {
    state
        .0
        .lock()
        .map_err(|_| "Database connection poisoned".to_string())
}

fn application_from_row(row: &Row) -> rusqlite::Result<Application> {
    Ok(Application {
        id: row.get("id")?,
        company: row.get("company")?,
        role: row.get("role")?,
        status: row.get("status")?,
        salary_amount: row.get("salary_amount")?,
        salary_amount_max: row.get("salary_amount_max")?,
        salary_currency: row.get("salary_currency")?,
        salary_period: row.get("salary_period")?,
        source: row.get("source")?,
        posting_url: row.get("posting_url")?,
        location: row.get("location")?,
        work_mode: row.get("work_mode")?,
        contact_name: row.get("contact_name")?,
        contact_email: row.get("contact_email")?,
        notes: row.get("notes")?,
        posting_text: row.get("posting_text")?,
        applied_at: row.get("applied_at")?,
        next_followup_at: row.get("next_followup_at")?,
        created_at: row.get("created_at")?,
        updated_at: row.get("updated_at")?,
        last_activity_at: row.get("last_activity_at")?,
    })
}

fn event_from_row(row: &Row) -> rusqlite::Result<ApplicationEvent> {
    Ok(ApplicationEvent {
        id: row.get("id")?,
        application_id: row.get("application_id")?,
        occurred_at: row.get("occurred_at")?,
        kind: row.get("kind")?,
        note: row.get("note")?,
        correspondence_id: row.get("correspondence_id")?,
        created_at: row.get("created_at")?,
        updated_at: row.get("updated_at")?,
    })
}

fn event_kind_valid(kind: &str) -> bool {
    matches!(
        kind,
        "note" | "call" | "interview" | "offer" | "decision" | "status_change" | "email" | "meeting"
    )
}

/// Every application read goes through this projection so `last_activity_at`
/// is available: the newest timeline entry that isn't still in the future.
const APPLICATION_SELECT: &str = "SELECT a.*, (
        SELECT MAX(substr(e.occurred_at, 1, 10))
        FROM application_events e
        WHERE e.application_id = a.id
          AND substr(e.occurred_at, 1, 10) <= date('now', 'localtime')
    ) AS last_activity_at
    FROM applications a";

fn fetch_application(conn: &Connection, id: i64) -> rusqlite::Result<Application> {
    conn.query_row(
        &format!("{APPLICATION_SELECT} WHERE a.id = ?1"),
        params![id],
        application_from_row,
    )
}

fn insert_application(conn: &Connection, input: &ApplicationInput) -> rusqlite::Result<i64> {
    let now = now_iso();
    conn.execute(
        "INSERT INTO applications
            (company, role, status, source, posting_url, location, work_mode,
             salary_amount, salary_amount_max, salary_currency, salary_period,
             contact_name, contact_email, notes, posting_text,
             applied_at, next_followup_at, created_at, updated_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17, ?18, ?18)",
        params![
            input.company,
            input.role,
            input.status,
            input.source,
            input.posting_url,
            input.location,
            input.work_mode,
            input.salary_amount,
            input.salary_amount_max,
            input.salary_currency,
            input.salary_period,
            input.contact_name,
            input.contact_email,
            input.notes,
            input.posting_text,
            input.applied_at,
            input.next_followup_at,
            now,
        ],
    )?;
    Ok(conn.last_insert_rowid())
}

/// Updates the given application and returns its fresh row.
/// When the status changes, a `status_change` timeline event is auto-written.
fn save_and_fetch(
    conn: &Connection,
    id: i64,
    input: &ApplicationInput,
) -> rusqlite::Result<Application> {
    let previous_status: Option<String> = conn
        .query_row(
            "SELECT status FROM applications WHERE id = ?1",
            params![id],
            |row| row.get(0),
        )
        .ok();

    conn.execute(
        "UPDATE applications SET
            company = ?1, role = ?2, status = ?3, source = ?4,
            posting_url = ?5, location = ?6, work_mode = ?7,
            salary_amount = ?8, salary_amount_max = ?9, salary_currency = ?10, salary_period = ?11,
            contact_name = ?12, contact_email = ?13, notes = ?14,
            posting_text = ?15, applied_at = ?16, next_followup_at = ?17,
            updated_at = ?18
         WHERE id = ?19",
        params![
            input.company,
            input.role,
            input.status,
            input.source,
            input.posting_url,
            input.location,
            input.work_mode,
            input.salary_amount,
            input.salary_amount_max,
            input.salary_currency,
            input.salary_period,
            input.contact_name,
            input.contact_email,
            input.notes,
            input.posting_text,
            input.applied_at,
            input.next_followup_at,
            now_iso(),
            id,
        ],
    )?;
    let deleted = conn.query_row("SELECT changes() = 0", [], |row| row.get::<_, bool>(0))?;
    if deleted {
        return Err(rusqlite::Error::QueryReturnedNoRows);
    }
    // Log stage transitions so the timeline keeps history alive.
    if let Some(old) = previous_status
        && old != input.status
    {
        let now = to_local_datetime();
        insert_event(
            conn,
            id,
            &now,
            "status_change",
            &format!("{old} → {}", input.status),
        )?;
    }
    fetch_application(conn, id)
}

/// Current local calendar date as `YYYY-MM-DD`.
fn to_local_date() -> String {
    use chrono::Local;
    Local::now().format("%Y-%m-%d").to_string()
}

/// Current local date and time as `YYYY-MM-DDTHH:MM`.
fn to_local_datetime() -> String {
    use chrono::Local;
    Local::now().format("%Y-%m-%dT%H:%M").to_string()
}

fn validate(input: &ApplicationInput) -> Result<(), String> {
    if input.company.trim().is_empty() {
        return Err("Company is required.".into());
    }
    if input.role.trim().is_empty() {
        return Err("Role is required.".into());
    }
    if input.status.trim().is_empty() {
        return Err("Status is required.".into());
    }
    // A range only makes sense with its low end above its high end checked out.
    if let (Some(min), Some(max)) = (input.salary_amount, input.salary_amount_max)
        && max < min
    {
        return Err("The top of the pay range can't be below the bottom.".into());
    }
    Ok(())
}

#[tauri::command]
pub fn list_applications(state: State<DbState>) -> Result<Vec<Application>, String> {
    let conn = lock_db(&state)?;
    let mut stmt = conn
        .prepare(&format!(
            "{APPLICATION_SELECT} ORDER BY a.created_at DESC, a.id DESC"
        ))
        .map_err(err_msg)?;
    let rows = stmt.query_map([], application_from_row).map_err(err_msg)?;
    rows.collect::<rusqlite::Result<Vec<_>>>().map_err(err_msg)
}

#[tauri::command]
pub fn create_application(
    input: ApplicationInput,
    state: State<DbState>,
) -> Result<Application, String> {
    validate(&input)?;
    let conn = lock_db(&state)?;
    let id = insert_application(&conn, &input).map_err(err_msg)?;
    fetch_application(&conn, id).map_err(err_msg)
}

#[tauri::command]
pub fn update_application(
    id: i64,
    input: ApplicationInput,
    state: State<DbState>,
) -> Result<Application, String> {
    validate(&input)?;
    let conn = lock_db(&state)?;
    save_and_fetch(&conn, id, &input).map_err(err_msg)
}

/// Tombstones every application matching a WHERE clause, including its
/// cascaded timeline events and correspondence. Returns how many matched.
fn tombstone_app_selection(
    conn: &Connection,
    where_sql: &str,
    params: &[&dyn rusqlite::ToSql],
) -> rusqlite::Result<usize> {
    let ids: Vec<i64> = {
        let mut stmt = conn.prepare(&format!("SELECT id FROM applications WHERE {where_sql}"))?;
        let rows = stmt.query_map(params, |row| row.get(0))?;
        rows.collect::<rusqlite::Result<_>>()?
    };
    for id in &ids {
        tombstone_app_tree(conn, *id)?;
    }
    Ok(ids.len())
}

#[tauri::command]
pub fn delete_application(id: i64, state: State<DbState>) -> Result<bool, String> {
    let conn = lock_db(&state)?;
    in_transaction(&conn, |c| {
        tombstone_app_tree(c, id)?;
        c.execute("DELETE FROM applications WHERE id = ?1", params![id])?;
        Ok(())
    })
    .map_err(err_msg)?;
    Ok(true)
}

/// Deletes a batch of applications in one transaction (timeline events and
/// correspondence go with them via FK cascade). Returns rows deleted.
#[tauri::command]
pub fn delete_applications(ids: Vec<i64>, state: State<DbState>) -> Result<usize, String> {
    if ids.is_empty() {
        return Ok(0);
    }
    let conn = lock_db(&state)?;
    let tx = conn.unchecked_transaction().map_err(err_msg)?;
    let mut deleted = 0_usize;
    for id in &ids {
        tombstone_app_tree(&tx, *id).map_err(err_msg)?;
    }
    {
        let mut stmt = tx
            .prepare("DELETE FROM applications WHERE id = ?1")
            .map_err(err_msg)?;
        for id in &ids {
            deleted += stmt.execute(params![id]).map_err(err_msg)?;
        }
    }
    tx.commit().map_err(err_msg)?;
    Ok(deleted)
}

/// Inserts a timeline event row and returns its id.
fn insert_event(
    conn: &Connection,
    application_id: i64,
    occurred_at: &str,
    kind: &str,
    note: &str,
) -> rusqlite::Result<i64> {
    insert_event_linked(conn, application_id, occurred_at, kind, note, None)
}

fn insert_event_linked(
    conn: &Connection,
    application_id: i64,
    occurred_at: &str,
    kind: &str,
    note: &str,
    correspondence_id: Option<i64>,
) -> rusqlite::Result<i64> {
    let now = now_iso();
    conn.execute(
        "INSERT INTO application_events
            (application_id, occurred_at, kind, note, correspondence_id, created_at, updated_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?6)",
        params![application_id, occurred_at, kind, note, correspondence_id, now],
    )?;
    Ok(conn.last_insert_rowid())
}

fn fetch_event(conn: &Connection, id: i64) -> rusqlite::Result<ApplicationEvent> {
    conn.query_row(
        "SELECT * FROM application_events WHERE id = ?1",
        params![id],
        event_from_row,
    )
}

#[tauri::command]
pub fn list_events(
    application_id: i64,
    state: State<DbState>,
) -> Result<Vec<ApplicationEvent>, String> {
    let conn = lock_db(&state)?;
    let mut stmt = conn
        .prepare(
            "SELECT * FROM application_events WHERE application_id = ?1
             ORDER BY occurred_at DESC, id DESC",
        )
        .map_err(err_msg)?;
    let rows = stmt
        .query_map(params![application_id], event_from_row)
        .map_err(err_msg)?;
    rows.collect::<rusqlite::Result<Vec<_>>>().map_err(err_msg)
}

#[tauri::command]
pub fn list_all_events(state: State<DbState>) -> Result<Vec<ApplicationEvent>, String> {
    let conn = lock_db(&state)?;
    let mut stmt = conn
        .prepare(
            "SELECT * FROM application_events
             ORDER BY application_id ASC, occurred_at ASC, id ASC",
        )
        .map_err(err_msg)?;
    let rows = stmt.query_map([], event_from_row).map_err(err_msg)?;
    rows.collect::<rusqlite::Result<Vec<_>>>().map_err(err_msg)
}

#[tauri::command]
pub fn add_event(
    application_id: i64,
    input: EventInput,
    state: State<DbState>,
) -> Result<ApplicationEvent, String> {
    if !event_kind_valid(&input.kind) {
        return Err("Unknown event kind.".into());
    }
    let conn = lock_db(&state)?;
    let occurred = input
        .occurred_at
        .filter(|date| !date.trim().is_empty())
        .unwrap_or_else(to_local_date);
    let id = insert_event(&conn, application_id, &occurred, &input.kind, &input.note)
        .map_err(err_msg)?;
    fetch_event(&conn, id).map_err(err_msg)
}

#[tauri::command]
pub fn delete_event(id: i64, state: State<DbState>) -> Result<bool, String> {
    let conn = lock_db(&state)?;
    in_transaction(&conn, |c| {
        tombstone_by_ids(c, "application_events", &[id])?;
        c.execute("DELETE FROM application_events WHERE id = ?1", params![id])?;
        Ok(())
    })
    .map_err(err_msg)?;
    Ok(true)
}

fn correspondence_kind_valid(kind: &str) -> bool {
    matches!(kind, "email" | "call" | "meeting")
}

fn correspondence_from_row(row: &Row) -> rusqlite::Result<ApplicationCorrespondence> {
    Ok(ApplicationCorrespondence {
        id: row.get("id")?,
        application_id: row.get("application_id")?,
        kind: row.get("kind")?,
        occurred_at: row.get("occurred_at")?,
        meeting_mode: row.get("meeting_mode")?,
        body: row.get("body")?,
        created_at: row.get("created_at")?,
        updated_at: row.get("updated_at")?,
    })
}

fn fetch_correspondence(conn: &Connection, id: i64) -> rusqlite::Result<ApplicationCorrespondence> {
    conn.query_row(
        "SELECT * FROM application_correspondence WHERE id = ?1",
        params![id],
        correspondence_from_row,
    )
}

fn insert_correspondence(
    conn: &Connection,
    application_id: i64,
    kind: &str,
    occurred_at: &str,
    meeting_mode: Option<&str>,
    body: &str,
) -> rusqlite::Result<i64> {
    let now = now_iso();
    conn.execute(
        "INSERT INTO application_correspondence
            (application_id, kind, occurred_at, meeting_mode, body, created_at, updated_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?6)",
        params![application_id, kind, occurred_at, meeting_mode, body, now],
    )?;
    Ok(conn.last_insert_rowid())
}

/// Validates the correspondence payload and returns the normalized parts.
fn validate_correspondence(input: &CorrespondenceInput) -> Result<(String, Option<String>), String> {
    if input.body.trim().is_empty() {
        return Err("Details/body is required.".into());
    }
    let kind = input
        .kind
        .as_deref()
        .unwrap_or("email")
        .trim()
        .to_lowercase();
    if !correspondence_kind_valid(&kind) {
        return Err("Unknown correspondence type.".into());
    }
    let meeting_mode: Option<String> = if kind == "meeting" {
        match input.meeting_mode.as_deref().map(str::trim).filter(|m| !m.is_empty()) {
            Some(m) => {
                if !matches!(m, "virtual" | "in_person") {
                    return Err("Meeting mode must be virtual or in_person.".into());
                }
                Some(m.to_string())
            }
            None => None,
        }
    } else {
        None
    };
    Ok((kind, meeting_mode))
}

#[tauri::command]
pub fn list_correspondence(
    application_id: i64,
    state: State<DbState>,
) -> Result<Vec<ApplicationCorrespondence>, String> {
    let conn = lock_db(&state)?;
    let mut stmt = conn
        .prepare(
            "SELECT * FROM application_correspondence WHERE application_id = ?1
             ORDER BY occurred_at DESC, id DESC",
        )
        .map_err(err_msg)?;
    let rows = stmt
        .query_map(params![application_id], correspondence_from_row)
        .map_err(err_msg)?;
    rows.collect::<rusqlite::Result<Vec<_>>>().map_err(err_msg)
}

#[tauri::command]
pub fn add_correspondence(
    application_id: i64,
    input: CorrespondenceInput,
    state: State<DbState>,
) -> Result<ApplicationCorrespondence, String> {
    let (kind, meeting_mode) = validate_correspondence(&input)?;
    let conn = lock_db(&state)?;
    let exists = conn
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM applications WHERE id = ?1)",
            params![application_id],
            |row| row.get::<_, bool>(0),
        )
        .unwrap_or(false);
    if !exists {
        return Err("Application not found.".to_string());
    }
    let occurred = input
        .occurred_at
        .filter(|value| !value.trim().is_empty())
        .unwrap_or_else(to_local_date);
    let id = insert_correspondence(
        &conn,
        application_id,
        &kind,
        &occurred,
        meeting_mode.as_deref(),
        &input.body,
    )
    .map_err(err_msg)?;

    // A first-line preview keeps the intro readable inside the body.
    let first_line: String = first_line_of(&input.body);
    insert_event_linked(
        &conn,
        application_id,
        &occurred,
        &kind,
        &first_line,
        Some(id),
    )
    .map_err(err_msg)?;

    // Optional one-step status bump together with the correspondence item.
    if let Some(new_status) = input
        .follow_up_status
        .filter(|value| !value.trim().is_empty())
    {
        let previous: String = conn
            .query_row(
                "SELECT status FROM applications WHERE id = ?1",
                params![application_id],
                |row| row.get(0),
            )
            .unwrap_or_default();
        if new_status != previous {
            conn.execute(
                "UPDATE applications SET status = ?1, updated_at = ?2 WHERE id = ?3",
                params![new_status, now_iso(), application_id],
            )
            .map_err(err_msg)?;
            insert_event(
                &conn,
                application_id,
                &occurred,
                "status_change",
                &format!("{previous} → {new_status}"),
            )
            .map_err(err_msg)?;
        }
    }

    fetch_correspondence(&conn, id).map_err(err_msg)
}

#[tauri::command]
pub fn update_correspondence(
    id: i64,
    input: CorrespondenceInput,
    state: State<DbState>,
) -> Result<ApplicationCorrespondence, String> {
    let (kind, meeting_mode) = validate_correspondence(&input)?;
    let conn = lock_db(&state)?;
    let occurred = input
        .occurred_at
        .filter(|value| !value.trim().is_empty())
        .unwrap_or_else(to_local_date);
    conn.execute(
        "UPDATE application_correspondence
         SET kind = ?1, occurred_at = ?2, meeting_mode = ?3, body = ?4, updated_at = ?5
         WHERE id = ?6",
        params![kind, occurred, meeting_mode, input.body, now_iso(), id],
    )
    .map_err(err_msg)?;
    // Keep the linked timeline entry in step with the edited item.
    let first_line: String = first_line_of(&input.body);
    conn.execute(
        "UPDATE application_events
         SET occurred_at = ?1, kind = ?2, note = ?3, updated_at = ?4
         WHERE correspondence_id = ?5",
        params![occurred, kind, first_line, now_iso(), id],
    )
    .map_err(err_msg)?;
    fetch_correspondence(&conn, id).map_err(err_msg)
}

#[tauri::command]
pub fn delete_correspondence(id: i64, state: State<DbState>) -> Result<bool, String> {
    let conn = lock_db(&state)?;
    in_transaction(&conn, |c| {
        tombstone_by_ids(c, "application_correspondence", &[id])?;
        // The linked timeline entry travels with the item (single source of truth).
        let uuids: Vec<String> = {
            let mut stmt = c.prepare("SELECT uuid FROM application_events WHERE correspondence_id = ?1")?;
            let rows = stmt.query_map(params![id], |row| row.get(0))?;
            rows.collect::<rusqlite::Result<_>>()?
        };
        record_tombstones(c, "application_events", &uuids)?;
        c.execute(
            "DELETE FROM application_events WHERE correspondence_id = ?1",
            params![id],
        )?;
        c.execute(
            "DELETE FROM application_correspondence WHERE id = ?1",
            params![id],
        )?;
        Ok(())
    })
    .map_err(err_msg)?;
    Ok(true)
}

/// First non-empty line of a body, trimmed for use as a preview note.
fn first_line_of(body: &str) -> String {
    body.lines()
        .find(|line| !line.trim().is_empty())
        .unwrap_or("")
        .trim()
        .chars()
        .take(80)
        .collect()
}

// ---------- Sample data (evaluate Insights before real data arrives) ----------
//
// Everything created here is prefixed "Sample · " so it can be removed again
// with one click without touching real rows. Transitions recorded as
// status_change events use the same "old → new" note shape the app writes.

const SAMPLE_PREFIX: &str = "Sample · ";
const ARROW_SEP: &str = " → ";

/// Tiny deterministic RNG: repeat clicks reproduce the same dataset.
struct SampleRng(u64);
impl SampleRng {
    fn pick(&mut self, n: u64) -> u64 {
        let mut x = self.0.max(1);
        x ^= x >> 12;
        x ^= x << 25;
        x ^= x >> 27;
        self.0 = x;
        (x.wrapping_mul(0x2545_F491_4F6C_DD1D)) % n
    }
}

/// The forward-only, event chain consistent with a final status.
fn sample_transitions(final_status: &str, rng: &mut SampleRng) -> Vec<(&'static str, &'static str)> {
    let mut through_ack = |_from: &str, to: &'static str, ack: &'static str| -> Vec<(&'static str, &'static str)> {
        if rng.pick(2) == 0 {
            vec![("applied", to)]
        } else {
            vec![("applied", ack), (ack, to)]
        }
    };
    match final_status {
        "applied" => vec![],
        "acknowledged" => vec![("applied", "acknowledged")],
        "interviewing" => vec![
            ("applied", "acknowledged"),
            ("acknowledged", "interviewing"),
        ],
        "offer" => vec![
            ("applied", "acknowledged"),
            ("acknowledged", "interviewing"),
            ("interviewing", "offer"),
        ],
        "accepted" => vec![
            ("applied", "acknowledged"),
            ("acknowledged", "interviewing"),
            ("interviewing", "offer"),
            ("offer", "accepted"),
        ],
        "rejected" => through_ack("applied", "rejected", "acknowledged"),
        "ghosted" => through_ack("applied", "ghosted", "acknowledged"),
        "withdrawn" => vec![("applied", "withdrawn")],
        _ => vec![],
    }
}

#[tauri::command]
pub fn seed_sample_data(state: State<DbState>) -> Result<usize, String> {
    use chrono::{Duration, Local, Months};

    const COMPANIES: [&str; 24] = [
        "Netflix", "Stripe", "Figma", "Notion", "Airbnb", "Shopify", "Linear", "Datadog",
        "Plaid", "Ramp", "Vercel", "Retool", "Anthropic", "OpenAI", "Gusto", "Brex",
        "DoorDash", "Uber", "Lyft", "Coinbase", "Roblox", "Snowflake", "Twilio", "Atlassian",
    ];
    const ROLES: [&str; 14] = [
        "Senior Software Engineer",
        "Software Engineer, Fullstack",
        "Staff Backend Engineer",
        "Software Engineer II",
        "Frontend Engineer",
        "Platform Engineer",
        "DevOps Engineer",
        "Software Engineer, Infrastructure",
        "Fullstack Engineer",
        "Backend Engineer",
        "Software Engineer III",
        "Senior Fullstack Developer",
        "Machine Learning Engineer",
        "Site Reliability Engineer",
    ];
    const LOCATIONS: [&str; 8] = [
        "New York, NY", "San Francisco, CA", "Seattle, WA", "Austin, TX",
        "Boston, MA", "Chicago, IL", "Denver, CO", "Atlanta, GA",
    ];
    const SOURCES: [&str; 6] = [
        "LinkedIn", "Indeed", "Company site", "Referral", "Wellfound", "Hiring cafe",
    ];

    // Fixed status distribution across 42 sample applications.
    let statuses: [&str; 42] = [
        "wishlist", "wishlist", "wishlist", "wishlist", "wishlist", "wishlist",
        "applied", "applied", "applied", "applied", "applied",
        "acknowledged", "acknowledged", "acknowledged", "acknowledged",
        "interviewing", "interviewing", "interviewing", "interviewing",
        "offer", "offer", "accepted", "rejected", "rejected", "rejected", "rejected",
        "rejected", "rejected", "rejected", "rejected", "rejected", "rejected",
        "rejected", "ghosted", "ghosted", "ghosted", "ghosted", "ghosted", "ghosted",
        "withdrawn", "withdrawn", "applied",
    ];

    let conn = lock_db(&state)?;
    let tx = conn.unchecked_transaction().map_err(err_msg)?;
    let mut rng = SampleRng(0x53a1_e12b_00d5_c4fe);
    let today = Local::now().date_naive();
    let earliest = today - Duration::days(235);
    let now = now_iso();
    let mut inserted = 0_usize;

    for (i, status) in statuses.iter().enumerate() {
        let mut company = COMPANIES[i % COMPANIES.len()].to_string();
        if i >= COMPANIES.len() {
            company.push_str(" — round 2");
        }
        let role = ROLES[(i * 5 + 3) % ROLES.len()];
        let location = LOCATIONS[rng.pick(LOCATIONS.len() as u64) as usize];
        let source = SOURCES[rng.pick(SOURCES.len() as u64) as usize];
        let work_mode = ["", "onsite", "hybrid", "remote"][rng.pick(4) as usize];

        let is_wishlist = *status == "wishlist";
        // Applied date: seeded over the last ~8 months.
        let mut applied: Option<chrono::NaiveDate> = None;
        if !is_wishlist {
            let months_back = rng.pick(8) as u32;
            let base = today.checked_sub_months(Months::new(months_back)).unwrap_or(today);
            applied = Some((base - Duration::days(rng.pick(26) as i64)).max(earliest));
        }
        let applied_at = applied.map(|d| d.format("%Y-%m-%d").to_string());

        // Pay: mostly a yearly number, sometimes a range, occasionally hourly.
        let mut salary: Option<f64> = None;
        let mut salary_max: Option<f64> = None;
        let mut period = "";
        if !is_wishlist || rng.pick(4) == 0 {
            match rng.pick(7) {
                0 => {
                    // Hourly contract role.
                    let rate = 35 + rng.pick(31) as i64;
                    salary = Some(rate as f64);
                    if rng.pick(4) == 0 {
                        salary_max = Some(rate as f64 + rng.pick(11) as f64 + 5.0);
                    }
                    period = "hourly";
                }
                _ => {
                    let base_salary = 72000 + rng.pick(26) as i64 * 5000;
                    salary = Some(base_salary as f64);
                    if rng.pick(4) == 0 {
                        salary_max =
                            Some((base_salary + 5000 + rng.pick(6) as i64 * 5000) as f64);
                    }
                    period = "yearly";
                }
            }
        }

        tx.execute(
            "INSERT INTO applications
                (company, role, status, source, posting_url, location, work_mode,
                 salary_amount, salary_amount_max, salary_currency, salary_period,
                 contact_name, contact_email, notes, posting_text,
                 applied_at, next_followup_at, created_at, updated_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17, ?18, ?18)",
            params![
                format!("{SAMPLE_PREFIX}{company}"),
                role,
                status,
                source,
                "",
                location,
                work_mode,
                salary,
                salary_max,
                "USD",
                period,
                "",
                "",
                if is_wishlist { "Wishlist — not sent yet." } else { "Sample application." },
                "",
                applied_at,
                Option::<String>::None,
                now,
            ],
        )
        .map_err(err_msg)?;
        inserted += 1;
        if is_wishlist {
            continue;
        }
        let app_id = tx.last_insert_rowid();
        let applied_day = applied.unwrap_or(today);

        // Starting note + forward transcript of moves.
        let mut events: Vec<(String, &'static str, String)> =
            vec![(applied_day.format("%Y-%m-%d").to_string(), "note", "Applied online".into())];
        let mut day = applied_day + Duration::days(1 + rng.pick(4) as i64);
        for (from, to) in sample_transitions(status, &mut rng) {
            if day > today {
                break; // never record events in the future
            }
            events.push((day.format("%Y-%m-%d").to_string(), "status_change", format!("{from}{ARROW_SEP}{to}")));
            day += Duration::days(1 + rng.pick(7) as i64);
            if to == "interviewing" {
                events.push((day.format("%Y-%m-%d").to_string(), "interview", "Technical interview with the team".into()));
            }
        }
        if *status == "offer" && day <= today {
            events.push((day.format("%Y-%m-%d").to_string(), "offer", "Verbal offer received".into()));
        }
        if *status == "accepted" && day <= today {
            events.push((day.format("%Y-%m-%d").to_string(), "decision", "Signed the offer letter".into()));
        }

        for (occurred, kind, note) in events {
            tx.execute(
                "INSERT INTO application_events
                    (application_id, occurred_at, kind, note, correspondence_id, created_at, updated_at)
                 VALUES (?1, ?2, ?3, ?4, NULL, ?5, ?5)",
                params![app_id, occurred, kind, note, now],
            )
            .map_err(err_msg)?;
        }
    }
    tx.commit().map_err(err_msg)?;
    Ok(inserted)
}

/// Removes everything the sample seeder created (matched by company prefix).
#[tauri::command]
pub fn delete_sample_data(state: State<DbState>) -> Result<usize, String> {
    let conn = lock_db(&state)?;
    let prefix = format!("{SAMPLE_PREFIX}%");
    in_transaction(&conn, |c| {
        let deleted = tombstone_app_selection(c, "company LIKE ?1", &[&prefix])?;
        c.execute(
            "DELETE FROM applications WHERE company LIKE ?1",
            params![prefix],
        )?;
        Ok(deleted)
    })
    .map_err(err_msg)
}

// ---------- Flosa import: duplicate detection + merge ----------

/// Case/punctuation/whitespace-insensitive form of a string, so
/// "Acme, Inc." and "acme inc" compare equal.
fn norm_text(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut pending_space = false;
    for ch in s.chars() {
        if ch.is_alphanumeric() {
            if pending_space && !out.is_empty() {
                out.push(' ');
            }
            pending_space = false;
            out.extend(ch.to_lowercase());
        } else {
            pending_space = true;
        }
    }
    out
}

fn company_role_key(company: &str, role: &str) -> String {
    format!("{}\u{1}{}", norm_text(company), norm_text(role))
}

/// Host + path of a posting URL, ignoring scheme, `www.`, tracking query
/// strings, fragments and a trailing slash.
fn url_key(url: &str) -> String {
    let mut s = url.trim().to_lowercase();
    for prefix in ["https://", "http://"] {
        if let Some(rest) = s.strip_prefix(prefix) {
            s = rest.to_string();
        }
    }
    if let Some(rest) = s.strip_prefix("www.") {
        s = rest.to_string();
    }
    if let Some(i) = s.find(['?', '#']) {
        s.truncate(i);
    }
    while s.ends_with('/') {
        s.pop();
    }
    s
}

/// Pure matching pass, kept separate from the command so the rules can be
/// tested without a database.
fn find_duplicates(
    existing: &[Application],
    incoming: &[ImportApplicationInput],
) -> Vec<DuplicateMatch> {
    let mut by_key: HashMap<String, &Application> = HashMap::new();
    let mut by_url: HashMap<String, &Application> = HashMap::new();
    for app in existing {
        by_key
            .entry(company_role_key(&app.company, &app.role))
            .or_insert(app);
        let uk = url_key(&app.posting_url);
        if uk.len() > 10 {
            by_url.entry(uk).or_insert(app);
        }
    }

    let mut matches = Vec::new();
    for (index, item) in incoming.iter().enumerate() {
        let key = company_role_key(&item.app.company, &item.app.role);
        let mut hit = by_key.get(&key).map(|a| (*a, "companyRole"));
        if hit.is_none() {
            let uk = url_key(&item.app.posting_url);
            if uk.len() > 10 {
                hit = by_url.get(&uk).map(|a| (*a, "postingUrl"));
            }
        }
        if let Some((app, matched_by)) = hit {
            matches.push(DuplicateMatch {
                index,
                app_id: app.id,
                company: app.company.clone(),
                role: app.role.clone(),
                status: app.status.clone(),
                applied_at: app.applied_at.clone(),
                source: app.source.clone(),
                matched_by: matched_by.to_string(),
                same_source: app.source == "Flosa import",
            });
        }
    }
    matches
}

/// Reports which incoming rows already exist in the tracker, so the preview can
/// offer merge / skip / import-as-new per row. Read-only.
#[tauri::command]
pub fn import_duplicate_report(
    batch: ImportBatch,
    state: State<DbState>,
) -> Result<DuplicateReport, String> {
    let conn = lock_db(&state)?;
    let mut stmt = conn.prepare(APPLICATION_SELECT).map_err(err_msg)?;
    let mut existing: Vec<Application> = stmt
        .query_map([], application_from_row)
        .map_err(err_msg)?
        .collect::<rusqlite::Result<_>>()
        .map_err(err_msg)?;
    // Prefer a row the user created by hand over an earlier Flosa import, and
    // the most recently touched row among equals.
    existing.sort_by(|a, b| {
        (a.source == "Flosa import")
            .cmp(&(b.source == "Flosa import"))
            .then_with(|| b.updated_at.cmp(&a.updated_at))
    });
    Ok(DuplicateReport {
        checked: batch.applications.len(),
        matches: find_duplicates(&existing, &batch.applications),
    })
}

// ---------- pasted-email detection (mirrors src/lib/flosa.ts) ----------
//
// Flosa stores what the user pasted into a milestone's notes: usually a whole
// acknowledgement or rejection email, with no From:/Subject: headers. Detection
// is content-based: a greeting plus a sign-off or application boilerplate.

const EMAIL_GREETINGS: [&str; 10] = [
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

const EMAIL_SIGNOFFS: [&str; 9] = [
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

const EMAIL_BOILERPLATE: [&str; 16] = [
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

/// True when the text is nothing but Flosa's editor placeholder tokens
/// (`$1a`, `$1b`, …). Those are junk, not content.
fn is_placeholder_note(text: &str) -> bool {
    let tokens: Vec<&str> = text.split_whitespace().collect();
    !tokens.is_empty()
        && tokens.iter().all(|t| {
            let b = t.as_bytes();
            b.len() == 3 && b[0] == b'$' && b[1] == b'1' && b[2].is_ascii_lowercase()
        })
}

fn looks_like_email(text: &str) -> bool {
    let body = text.trim();
    if body.chars().count() < 80 {
        return false;
    }
    let lower = body.to_lowercase();
    let head: String = lower.chars().take(400).collect();
    let first = lower.lines().find(|l| !l.trim().is_empty()).unwrap_or("");
    let greeting = EMAIL_GREETINGS.iter().any(|g| first.starts_with(g))
        || EMAIL_GREETINGS
            .iter()
            .any(|g| head.contains(&format!("\n{g}")));
    let signoff = EMAIL_SIGNOFFS.iter().any(|s| lower.contains(s));
    let boiler = EMAIL_BOILERPLATE
        .iter()
        .filter(|b| lower.contains(*b))
        .count();
    let has_address = lower
        .split_whitespace()
        .any(|w| w.split_once('@').is_some_and(|(l, d)| !l.is_empty() && d.contains('.')));
    (greeting && (boiler >= 1 || signoff || has_address)) || boiler >= 2 || (has_address && boiler >= 1)
}

/// Splits an imported event note into the milestone label and the pasted text
/// below it — the importer writes "label\n\nbody".
fn split_imported_note(note: &str) -> Option<(&str, &str)> {
    let (label, body) = note.split_once("\n\n")?;
    let label = label.trim();
    let body = body.trim();
    (!label.is_empty() && !body.is_empty()).then_some((label, body))
}

/// One in-place fix for an already-imported timeline entry.
enum NoteFix {
    /// Placeholder-only note: keep the milestone label, drop the junk.
    Placeholder {
        event_id: i64,
        app_id: i64,
        label: String,
    },
    /// Pasted email: move the body into correspondence, label the event.
    Email {
        event_id: i64,
        app_id: i64,
        occurred_at: String,
        kind: String,
        label: String,
        body: String,
    },
}

/// Decides what to do with each already-imported event note. Pure, so the
/// dry-run count and the real pass can share it.
fn plan_note_fixes(rows: &[(i64, i64, String, String, String)]) -> Vec<NoteFix> {
    let mut fixes = Vec::new();
    for (event_id, app_id, occurred_at, kind, note) in rows {
        let Some((label, body)) = split_imported_note(note) else {
            continue;
        };
        if is_placeholder_note(body) {
            fixes.push(NoteFix::Placeholder {
                event_id: *event_id,
                app_id: *app_id,
                label: label.to_string(),
            });
        } else if looks_like_email(body) {
            let mail_kind = if correspondence_kind_valid(kind) {
                kind.clone()
            } else {
                "email".to_string()
            };
            fixes.push(NoteFix::Email {
                event_id: *event_id,
                app_id: *app_id,
                occurred_at: occurred_at.clone(),
                kind: mail_kind,
                label: label.to_string(),
                body: body.to_string(),
            });
        }
    }
    fixes
}

/// Applies the planned fixes inside one transaction.
fn apply_note_fixes(conn: &Connection, fixes: &[NoteFix]) -> rusqlite::Result<()> {
    for fix in fixes {
        match fix {
            NoteFix::Placeholder { event_id, label, .. } => {
                conn.execute(
                    "UPDATE application_events SET note = ?1, updated_at = ?2 WHERE id = ?3",
                    params![label, now_iso(), event_id],
                )?;
            }
            NoteFix::Email {
                event_id,
                app_id,
                occurred_at,
                kind,
                label,
                body,
            } => {
                let correspondence_id =
                    insert_correspondence(conn, *app_id, kind, occurred_at, None, body)?;
                conn.execute(
                    "UPDATE application_events
                     SET note = ?1, correspondence_id = ?2, updated_at = ?3
                     WHERE id = ?4",
                    params![label, correspondence_id, now_iso(), event_id],
                )?;
            }
        }
    }
    Ok(())
}

/// Merges one incoming row into an existing application: fills only fields
/// that are empty locally, appends notes that aren't already there, and adds
/// only the timeline events the target doesn't have. An email that supersedes
/// an older entry (body still inside the note) upgrades that entry in place
/// instead of adding a duplicate. The local status, source, created date and
/// all existing content are never overwritten or removed.
/// Returns (events added, emails filed).
fn merge_import_row(conn: &Connection, merge: &ImportMerge) -> rusqlite::Result<(usize, usize)> {
    let existing = fetch_application(conn, merge.target_id)?;
    let incoming = &merge.item.app;
    let incoming_notes = incoming.notes.trim();
    let notes = if incoming_notes.is_empty() || existing.notes.contains(incoming_notes) {
        existing.notes.clone()
    } else if existing.notes.trim().is_empty() {
        incoming.notes.clone()
    } else {
        format!("{}\n\n{}", existing.notes.trim_end(), incoming_notes)
    };
    conn.execute(
        "UPDATE applications SET
            posting_url       = CASE WHEN posting_url       = '' THEN ?1 ELSE posting_url END,
            location          = CASE WHEN location          = '' THEN ?2 ELSE location END,
            work_mode         = CASE WHEN work_mode         = '' THEN ?3 ELSE work_mode END,
            contact_name      = CASE WHEN contact_name      = '' THEN ?4 ELSE contact_name END,
            contact_email     = CASE WHEN contact_email     = '' THEN ?5 ELSE contact_email END,
            posting_text      = CASE WHEN posting_text      = '' THEN ?6 ELSE posting_text END,
            salary_amount     = COALESCE(salary_amount, ?7),
            salary_amount_max = COALESCE(salary_amount_max, ?8),
            salary_period     = CASE WHEN salary_period     = '' THEN ?9 ELSE salary_period END,
            applied_at        = COALESCE(applied_at, ?10),
            next_followup_at  = COALESCE(next_followup_at, ?11),
            notes = ?12,
            updated_at = ?13
         WHERE id = ?14",
        params![
            incoming.posting_url,
            incoming.location,
            incoming.work_mode,
            incoming.contact_name,
            incoming.contact_email,
            incoming.posting_text,
            incoming.salary_amount,
            incoming.salary_amount_max,
            incoming.salary_period,
            incoming.applied_at,
            incoming.next_followup_at,
            notes,
            now_iso(),
            merge.target_id,
        ],
    )?;

    // Existing timeline, with the ids and link state needed to upgrade entries.
    let existing_events: Vec<(i64, String, String, String, Option<i64>)> = {
        let mut stmt = conn.prepare(
            "SELECT id, occurred_at, kind, note, correspondence_id
             FROM application_events WHERE application_id = ?1",
        )?;
        let rows = stmt.query_map(params![merge.target_id], |r| {
            Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?))
        })?;
        rows.collect::<rusqlite::Result<_>>()?
    };
    let email_indexes: HashSet<usize> = merge
        .item
        .correspondence
        .iter()
        .filter_map(|m| m.event_index)
        .collect();
    let mut linked: HashSet<i64> = existing_events
        .iter()
        .filter_map(|(id, _, _, _, correspondence_id)| correspondence_id.map(|_| *id))
        .collect();

    let mut event_ids: Vec<Option<i64>> = vec![None; merge.item.events.len()];
    let mut added = 0_usize;
    for (index, ev) in merge.item.events.iter().enumerate() {
        if let Some(row) = existing_events.iter().find(|(_, at, kind, note, _)| {
            *at == ev.occurred_at && *kind == ev.kind && *note == ev.note
        }) {
            event_ids[index] = Some(row.0);
            continue;
        }
        // An old-style entry (label + full body in the note) that this email
        // supersedes: relabel it in place rather than adding a second entry.
        if email_indexes.contains(&index)
            && let Some(row) = existing_events.iter().find(|(_, at, kind, note, _)| {
                *at == ev.occurred_at && *kind == ev.kind && note.starts_with(&ev.note)
            })
        {
            conn.execute(
                "UPDATE application_events SET note = ?1, updated_at = ?2 WHERE id = ?3",
                params![ev.note, now_iso(), row.0],
            )?;
            event_ids[index] = Some(row.0);
            continue;
        }
        event_ids[index] = Some(insert_event(
            conn,
            merge.target_id,
            &ev.occurred_at,
            &ev.kind,
            &ev.note,
        )?);
        added += 1;
    }

    let mut emails = 0_usize;
    for mail in &merge.item.correspondence {
        let body = mail.body.trim();
        if body.is_empty() || mail.occurred_at.trim().is_empty() {
            continue;
        }
        let event_id = mail
            .event_index
            .and_then(|i| event_ids.get(i).copied().flatten());
        // The target already links this entry to an email: nothing to do.
        if event_id.is_some_and(|id| linked.contains(&id)) {
            continue;
        }
        let already = conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM application_correspondence
                           WHERE application_id = ?1 AND occurred_at = ?2 AND body = ?3)",
            params![merge.target_id, mail.occurred_at, mail.body],
            |r| r.get::<_, bool>(0),
        )?;
        if already {
            continue;
        }
        let kind = if correspondence_kind_valid(&mail.kind) {
            mail.kind.as_str()
        } else {
            "email"
        };
        let id = insert_correspondence(conn, merge.target_id, kind, &mail.occurred_at, None, body)?;
        if let Some(event_id) = event_id {
            conn.execute(
                "UPDATE application_events SET correspondence_id = ?1 WHERE id = ?2",
                params![id, event_id],
            )?;
            linked.insert(event_id);
        }
        emails += 1;
    }
    Ok((added, emails))
}

/// Writes one import row — application, timeline, pasted emails — and sets the
/// real-history timestamps. Returns (events written, emails filed).
fn insert_import_row(
    conn: &Connection,
    item: &ImportApplicationInput,
) -> rusqlite::Result<(usize, usize)> {
    let id = insert_application(conn, &item.app)?;

    // Real-history timestamps: applied date as creation, latest event (or the
    // applied date) as last update. Dates are `YYYY-MM-DD`.
    let created_at = item
        .app
        .applied_at
        .clone()
        .unwrap_or_else(now_iso)
        .split('T')
        .next()
        .unwrap_or("")
        .to_string();
    let mut latest = created_at.clone();
    let mut event_ids: Vec<i64> = Vec::with_capacity(item.events.len());
    for ev in &item.events {
        let d = ev.occurred_at.split('T').next().unwrap_or("").to_string();
        if d.as_str() > latest.as_str() {
            latest = d;
        }
        event_ids.push(insert_event(conn, id, &ev.occurred_at, &ev.kind, &ev.note)?);
    }

    // Pasted emails: stored as correspondence and linked to the milestone
    // entry they were pasted onto.
    let mut emails = 0_usize;
    for mail in &item.correspondence {
        if mail.body.trim().is_empty() || mail.occurred_at.trim().is_empty() {
            continue;
        }
        let kind = if correspondence_kind_valid(&mail.kind) {
            mail.kind.as_str()
        } else {
            "email"
        };
        let correspondence_id =
            insert_correspondence(conn, id, kind, &mail.occurred_at, None, &mail.body)?;
        if let Some(event_id) = mail.event_index.and_then(|i| event_ids.get(i).copied()) {
            conn.execute(
                "UPDATE application_events SET correspondence_id = ?1 WHERE id = ?2",
                params![correspondence_id, event_id],
            )?;
        }
        emails += 1;
    }

    let stamp = |d: &str| format!("{d}T00:00:00.000Z");
    conn.execute(
        "UPDATE applications SET created_at = ?1, updated_at = ?2 WHERE id = ?3",
        params![stamp(&created_at), stamp(&latest), id],
    )?;
    Ok((event_ids.len(), emails))
}

/// Imports a batch of applications with prebuilt timeline events in one
/// transaction — used by the Flosa import. Nothing partial is written: any
/// invalid row aborts the whole batch.
///
/// `created_at`/`updated_at` reflect the application's real history (applied
/// date and latest event) instead of the import moment, so the table doesn't
/// claim everything was touched today.
#[tauri::command]
pub fn import_applications(
    batch: ImportBatch,
    state: State<DbState>,
) -> Result<ImportResult, String> {
    let conn = lock_db(&state)?;
    let tx = conn.unchecked_transaction().map_err(err_msg)?;
    let mut replaced = 0_usize;
    if batch.replace {
        tombstone_app_selection(&tx, "source = 'Flosa import'", &[]).map_err(err_msg)?;
        replaced = tx
            .execute("DELETE FROM applications WHERE source = 'Flosa import'", [])
            .map_err(err_msg)?;
    }
    let mut imported = 0_usize;
    let mut events_total = 0_usize;
    let mut emails_total = 0_usize;
    for (i, item) in batch.applications.iter().enumerate() {
        if item.app.company.trim().is_empty() || item.app.role.trim().is_empty() {
            return Err(format!(
                "Import row {} is missing a company or role.",
                i + 1
            ));
        }
        for ev in &item.events {
            if !event_kind_valid(&ev.kind) {
                return Err(format!(
                    "Import row {} has unknown event kind '{}'.",
                    i + 1,
                    ev.kind
                ));
            }
            if ev.occurred_at.trim().is_empty() {
                return Err(format!("Import row {} has an event with no date.", i + 1));
            }
        }
        let (events_added, emails_added) = insert_import_row(&tx, item).map_err(err_msg)?;
        imported += 1;
        events_total += events_added;
        emails_total += emails_added;
    }

    // Rows the user chose to merge into applications they already have.
    let mut merged = 0_usize;
    let mut merged_events = 0_usize;
    for merge in &batch.merges {
        for ev in &merge.item.events {
            if !event_kind_valid(&ev.kind) {
                return Err(format!(
                    "A merged row has unknown event kind '{}'.",
                    ev.kind
                ));
            }
            if ev.occurred_at.trim().is_empty() {
                return Err("A merged row has an event with no date.".into());
            }
        }
        let (events_added, emails_added) = merge_import_row(&tx, merge).map_err(|e| {
            format!(
                "Could not merge into application {} (it may have been deleted): {e}",
                merge.target_id
            )
        })?;
        merged_events += events_added;
        emails_total += emails_added;
        merged += 1;
    }
    tx.commit().map_err(err_msg)?;
    Ok(ImportResult {
        imported,
        events: events_total,
        replaced,
        merged,
        merged_events,
        emails: emails_total,
    })
}

/// Converts email-like notes on already-imported applications into proper
/// correspondence items: the body moves out of the timeline note, the entry
/// keeps its milestone label, and placeholder-only notes are cleaned up.
/// `dry_run` only counts. Only applications imported from Flosa are touched.
#[tauri::command]
pub fn convert_email_notes(
    dry_run: bool,
    state: State<DbState>,
) -> Result<EmailConversionReport, String> {
    let conn = lock_db(&state)?;
    let rows: Vec<(i64, i64, String, String, String)> = {
        let mut stmt = conn
            .prepare(
                "SELECT e.id, e.application_id, e.occurred_at, e.kind, e.note
                 FROM application_events e
                 JOIN applications a ON a.id = e.application_id
                 WHERE a.source = 'Flosa import'
                   AND e.correspondence_id IS NULL
                   AND e.kind IN ('email', 'call', 'meeting', 'note')",
            )
            .map_err(err_msg)?;
        let mapped = stmt
            .query_map([], |r| {
                Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?))
            })
            .map_err(err_msg)?;
        mapped.collect::<rusqlite::Result<_>>().map_err(err_msg)?
    };
    let fixes = plan_note_fixes(&rows);

    let mut emails = 0_usize;
    let mut placeholders = 0_usize;
    let mut applications = HashSet::new();
    for fix in &fixes {
        match fix {
            NoteFix::Placeholder { app_id, .. } => {
                placeholders += 1;
                applications.insert(*app_id);
            }
            NoteFix::Email { app_id, .. } => {
                emails += 1;
                applications.insert(*app_id);
            }
        }
    }

    if !dry_run && !fixes.is_empty() {
        in_transaction(&conn, |c| apply_note_fixes(c, &fixes)).map_err(err_msg)?;
    }

    Ok(EmailConversionReport {
        dry_run,
        emails,
        placeholders,
        applications: applications.len(),
    })
}

// ---------- Vault: profile, references, answers, resumes ----------

fn profile_from_row(row: &Row) -> rusqlite::Result<ProfileField> {
    Ok(ProfileField {
        key: row.get("field_key")?,
        value: row.get("value")?,
        updated_at: row.get("updated_at")?,
    })
}

#[tauri::command]
pub fn list_profile(state: State<DbState>) -> Result<Vec<ProfileField>, String> {
    let conn = lock_db(&state)?;
    let mut stmt = conn
        .prepare("SELECT * FROM profile ORDER BY sort_order ASC, field_key ASC")
        .map_err(err_msg)?;
    let rows = stmt.query_map([], profile_from_row).map_err(err_msg)?;
    rows.collect::<rusqlite::Result<Vec<_>>>().map_err(err_msg)
}

/// Upserts a profile field. An empty value deletes the row (the field
/// disappears from the list; setting it again re-creates it).
#[tauri::command]
pub fn set_profile(
    key: String,
    value: String,
    state: State<DbState>,
) -> Result<ProfileField, String> {
    let key = key.trim().to_string();
    if key.is_empty() {
        return Err("Field name is required.".into());
    }
    let conn = lock_db(&state)?;
    let now = now_iso();
    if value.trim().is_empty() {
        in_transaction(&conn, |c| {
            record_tombstones(c, "profile", std::slice::from_ref(&key))?;
            c.execute("DELETE FROM profile WHERE field_key = ?1", params![key])?;
            Ok(())
        })
        .map_err(err_msg)?;
        return Ok(ProfileField {
            key,
            value: String::new(),
            updated_at: now,
        });
    }
    conn.execute(
        "INSERT INTO profile (field_key, value, updated_at, sort_order)
         VALUES (?1, ?2, ?3, (SELECT COALESCE(MAX(sort_order), 0) + 1 FROM profile))
         ON CONFLICT(field_key) DO UPDATE SET value = ?2, updated_at = ?3",
        params![key, value, now],
    )
    .map_err(err_msg)?;
    Ok(ProfileField { key, value, updated_at: now })
}

/// Stores the display order of profile fields (the frontend sends the full
/// ordered key list after a reorder).
#[tauri::command]
pub fn reorder_profile(keys: Vec<String>, state: State<DbState>) -> Result<(), String> {
    let conn = lock_db(&state)?;
    for (i, key) in keys.iter().enumerate() {
        conn.execute(
            "UPDATE profile SET sort_order = ?1 WHERE field_key = ?2",
            params![i as i64, key],
        )
        .map_err(err_msg)?;
    }
    Ok(())
}

fn reference_from_row(row: &Row) -> rusqlite::Result<ReferenceContact> {
    Ok(ReferenceContact {
        id: row.get("id")?,
        name: row.get("name")?,
        relationship: row.get("relationship")?,
        title: row.get("title")?,
        company: row.get("company")?,
        email: row.get("email")?,
        phone: row.get("phone")?,
        linkedin: row.get("linkedin")?,
        notes: row.get("notes")?,
        created_at: row.get("created_at")?,
        updated_at: row.get("updated_at")?,
    })
}

fn fetch_reference(conn: &Connection, id: i64) -> rusqlite::Result<ReferenceContact> {
    conn.query_row(
        "SELECT * FROM reference_contacts WHERE id = ?1",
        params![id],
        reference_from_row,
    )
}

fn insert_reference(conn: &Connection, input: &ReferenceInput) -> rusqlite::Result<i64> {
    let now = now_iso();
    conn.execute(
        "INSERT INTO reference_contacts
            (name, relationship, title, company, email, phone, linkedin, notes,
             created_at, updated_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?9)",
        params![
            input.name,
            input.relationship,
            input.title,
            input.company,
            input.email,
            input.phone,
            input.linkedin,
            input.notes,
            now,
        ],
    )?;
    Ok(conn.last_insert_rowid())
}

fn validate_reference(input: &ReferenceInput) -> Result<(), String> {
    if input.name.trim().is_empty() {
        return Err("Name is required.".into());
    }
    Ok(())
}

#[tauri::command]
pub fn list_references(state: State<DbState>) -> Result<Vec<ReferenceContact>, String> {
    let conn = lock_db(&state)?;
    let mut stmt = conn
        .prepare("SELECT * FROM reference_contacts ORDER BY name ASC, id ASC")
        .map_err(err_msg)?;
    let rows = stmt.query_map([], reference_from_row).map_err(err_msg)?;
    rows.collect::<rusqlite::Result<Vec<_>>>().map_err(err_msg)
}

#[tauri::command]
pub fn add_reference(
    input: ReferenceInput,
    state: State<DbState>,
) -> Result<ReferenceContact, String> {
    validate_reference(&input)?;
    let conn = lock_db(&state)?;
    let id = insert_reference(&conn, &input).map_err(err_msg)?;
    fetch_reference(&conn, id).map_err(err_msg)
}

#[tauri::command]
pub fn update_reference(
    id: i64,
    input: ReferenceInput,
    state: State<DbState>,
) -> Result<ReferenceContact, String> {
    validate_reference(&input)?;
    let conn = lock_db(&state)?;
    let now = now_iso();
    conn.execute(
        "UPDATE reference_contacts SET
            name = ?1, relationship = ?2, title = ?3, company = ?4,
            email = ?5, phone = ?6, linkedin = ?7, notes = ?8, updated_at = ?9
         WHERE id = ?10",
        params![
            input.name,
            input.relationship,
            input.title,
            input.company,
            input.email,
            input.phone,
            input.linkedin,
            input.notes,
            now,
            id,
        ],
    )
    .map_err(err_msg)?;
    fetch_reference(&conn, id).map_err(err_msg)
}

#[tauri::command]
pub fn delete_reference(id: i64, state: State<DbState>) -> Result<bool, String> {
    let conn = lock_db(&state)?;
    in_transaction(&conn, |c| {
        tombstone_by_ids(c, "reference_contacts", &[id])?;
        c.execute("DELETE FROM reference_contacts WHERE id = ?1", params![id])?;
        Ok(())
    })
    .map_err(err_msg)?;
    Ok(true)
}

fn answer_from_row(row: &Row) -> rusqlite::Result<PreparedAnswer> {
    Ok(PreparedAnswer {
        id: row.get("id")?,
        title: row.get("title")?,
        body: row.get("body")?,
        category: row.get("category")?,
        created_at: row.get("created_at")?,
        updated_at: row.get("updated_at")?,
    })
}

fn fetch_answer(conn: &Connection, id: i64) -> rusqlite::Result<PreparedAnswer> {
    conn.query_row(
        "SELECT * FROM prepared_answers WHERE id = ?1",
        params![id],
        answer_from_row,
    )
}

fn validate_answer(input: &AnswerInput) -> Result<(), String> {
    if input.title.trim().is_empty() {
        return Err("Title is required.".into());
    }
    Ok(())
}

#[tauri::command]
pub fn list_prepared_answers(state: State<DbState>) -> Result<Vec<PreparedAnswer>, String> {
    let conn = lock_db(&state)?;
    let mut stmt = conn
        .prepare("SELECT * FROM prepared_answers ORDER BY updated_at DESC, id DESC")
        .map_err(err_msg)?;
    let rows = stmt.query_map([], answer_from_row).map_err(err_msg)?;
    rows.collect::<rusqlite::Result<Vec<_>>>().map_err(err_msg)
}

#[tauri::command]
pub fn add_prepared_answer(
    input: AnswerInput,
    state: State<DbState>,
) -> Result<PreparedAnswer, String> {
    validate_answer(&input)?;
    let conn = lock_db(&state)?;
    let now = now_iso();
    conn.execute(
        "INSERT INTO prepared_answers (title, body, category, created_at, updated_at)
         VALUES (?1, ?2, ?3, ?4, ?4)",
        params![input.title, input.body, input.category, now],
    )
    .map_err(err_msg)?;
    let id = conn.last_insert_rowid();
    fetch_answer(&conn, id).map_err(err_msg)
}

#[tauri::command]
pub fn update_prepared_answer(
    id: i64,
    input: AnswerInput,
    state: State<DbState>,
) -> Result<PreparedAnswer, String> {
    validate_answer(&input)?;
    let conn = lock_db(&state)?;
    conn.execute(
        "UPDATE prepared_answers SET title = ?1, body = ?2, category = ?3, updated_at = ?4
         WHERE id = ?5",
        params![input.title, input.body, input.category, now_iso(), id],
    )
    .map_err(err_msg)?;
    fetch_answer(&conn, id).map_err(err_msg)
}

#[tauri::command]
pub fn delete_prepared_answer(id: i64, state: State<DbState>) -> Result<bool, String> {
    let conn = lock_db(&state)?;
    in_transaction(&conn, |c| {
        tombstone_by_ids(c, "prepared_answers", &[id])?;
        c.execute("DELETE FROM prepared_answers WHERE id = ?1", params![id])?;
        Ok(())
    })
    .map_err(err_msg)?;
    Ok(true)
}

fn resume_from_row(row: &Row) -> rusqlite::Result<ResumeVersion> {
    Ok(ResumeVersion {
        id: row.get("id")?,
        name: row.get("name")?,
        file_name: row.get("file_name")?,
        notes: row.get("notes")?,
        content: row.get("content")?,
        created_at: row.get("created_at")?,
        updated_at: row.get("updated_at")?,
    })
}

fn fetch_resume(conn: &Connection, id: i64) -> rusqlite::Result<ResumeVersion> {
    conn.query_row(
        "SELECT * FROM resume_versions WHERE id = ?1",
        params![id],
        resume_from_row,
    )
}

fn validate_resume(input: &ResumeInput) -> Result<(), String> {
    if input.name.trim().is_empty() {
        return Err("Version name is required.".into());
    }
    Ok(())
}

#[tauri::command]
pub fn list_resumes(state: State<DbState>) -> Result<Vec<ResumeVersion>, String> {
    let conn = lock_db(&state)?;
    let mut stmt = conn
        .prepare("SELECT * FROM resume_versions ORDER BY updated_at DESC, id DESC")
        .map_err(err_msg)?;
    let rows = stmt.query_map([], resume_from_row).map_err(err_msg)?;
    rows.collect::<rusqlite::Result<Vec<_>>>().map_err(err_msg)
}

#[tauri::command]
pub fn add_resume(
    input: ResumeInput,
    state: State<DbState>,
) -> Result<ResumeVersion, String> {
    validate_resume(&input)?;
    let conn = lock_db(&state)?;
    let now = now_iso();
    conn.execute(
        "INSERT INTO resume_versions (name, file_name, notes, content, created_at, updated_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?5)",
        params![input.name, input.file_name, input.notes, input.content, now],
    )
    .map_err(err_msg)?;
    let id = conn.last_insert_rowid();
    fetch_resume(&conn, id).map_err(err_msg)
}

#[tauri::command]
pub fn update_resume(
    id: i64,
    input: ResumeInput,
    state: State<DbState>,
) -> Result<ResumeVersion, String> {
    validate_resume(&input)?;
    let conn = lock_db(&state)?;
    conn.execute(
        "UPDATE resume_versions
         SET name = ?1, file_name = ?2, notes = ?3, content = ?4, updated_at = ?5
         WHERE id = ?6",
        params![input.name, input.file_name, input.notes, input.content, now_iso(), id],
    )
    .map_err(err_msg)?;
    fetch_resume(&conn, id).map_err(err_msg)
}

#[tauri::command]
pub fn delete_resume(id: i64, state: State<DbState>) -> Result<bool, String> {
    let conn = lock_db(&state)?;
    in_transaction(&conn, |c| {
        tombstone_by_ids(c, "resume_versions", &[id])?;
        c.execute("DELETE FROM resume_versions WHERE id = ?1", params![id])?;
        Ok(())
    })
    .map_err(err_msg)?;
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::migrate;
    use crate::models::{ImportCorrespondenceInput, ImportEventInput};

    fn test_db() -> Connection {
        let conn = Connection::open_in_memory().unwrap();
        migrate(&conn).unwrap();
        conn
    }

    fn app_input(company: &str, role: &str) -> ApplicationInput {
        ApplicationInput {
            company: company.to_string(),
            role: role.to_string(),
            status: "applied".to_string(),
            source: String::new(),
            posting_url: String::new(),
            location: String::new(),
            work_mode: String::new(),
            salary_amount: None,
            salary_amount_max: None,
            salary_currency: "USD".to_string(),
            salary_period: String::new(),
            contact_name: String::new(),
            contact_email: String::new(),
            notes: String::new(),
            posting_text: String::new(),
            applied_at: None,
            next_followup_at: None,
        }
    }

    fn app_row(id: i64, company: &str, role: &str, source: &str) -> Application {
        Application {
            id,
            company: company.to_string(),
            role: role.to_string(),
            status: "applied".to_string(),
            source: source.to_string(),
            posting_url: String::new(),
            location: String::new(),
            work_mode: String::new(),
            salary_amount: None,
            salary_amount_max: None,
            salary_currency: "USD".to_string(),
            salary_period: String::new(),
            contact_name: String::new(),
            contact_email: String::new(),
            notes: String::new(),
            posting_text: String::new(),
            applied_at: None,
            next_followup_at: None,
            created_at: "2026-01-01T00:00:00.000Z".to_string(),
            updated_at: "2026-01-01T00:00:00.000Z".to_string(),
            last_activity_at: None,
        }
    }

    #[test]
    fn keys_ignore_case_punctuation_and_url_noise() {
        assert_eq!(
            company_role_key("Acme, Inc.", "Sr. Engineer"),
            company_role_key("acme inc", "sr engineer")
        );
        assert_ne!(
            company_role_key("Acme", "Engineer"),
            company_role_key("Acme", "Manager")
        );
        assert_eq!(
            url_key("https://www.acme.test/jobs/1/?utm=x#top"),
            url_key("http://acme.test/jobs/1")
        );
    }

    #[test]
    fn duplicates_are_found_by_company_role_or_posting_url() {
        let mut existing = app_row(7, "Acme, Inc.", "Senior Engineer", "LinkedIn");
        existing.posting_url = "https://acme.test/jobs/1".to_string();

        let by_name = app_input("acme inc", "senior engineer");
        let mut by_url = app_input("Acme", "Staff Engineer");
        by_url.posting_url = "https://www.acme.test/jobs/1/?utm=1".to_string();
        let different = app_input("Other Co", "Engineer");

        let matches = find_duplicates(
            &[existing],
            &[
                ImportApplicationInput {
                    app: by_name,
                    events: vec![],
                    correspondence: vec![],
                },
                ImportApplicationInput {
                    app: by_url,
                    events: vec![],
                    correspondence: vec![],
                },
                ImportApplicationInput {
                    app: different,
                    events: vec![],
                    correspondence: vec![],
                },
            ],
        );

        assert_eq!(matches.len(), 2, "the unrelated row must not match");
        assert_eq!((matches[0].index, matches[0].matched_by.as_str()), (0, "companyRole"));
        assert_eq!((matches[1].index, matches[1].matched_by.as_str()), (1, "postingUrl"));
        assert_eq!(matches[0].app_id, 7);
    }

    #[test]
    fn merge_fills_empty_fields_and_keeps_local_content() {
        let conn = test_db();
        let mut local = app_input("Acme", "Engineer");
        local.status = "interviewing".to_string();
        local.location = "Berlin".to_string();
        local.notes = "my own note".to_string();
        let id = insert_application(&conn, &local).unwrap();
        insert_event(&conn, id, "2026-01-01T09:00", "note", "already here").unwrap();

        let mut incoming = app_input("Acme", "Engineer");
        incoming.status = "rejected".to_string();
        incoming.location = "Remote".to_string();
        incoming.posting_url = "https://acme.test/jobs/1".to_string();
        incoming.notes = "Imported from Flosa (Offer).".to_string();
        incoming.salary_amount = Some(120_000.0);
        let merge = ImportMerge {
            target_id: id,
            item: ImportApplicationInput {
                app: incoming,
                events: vec![
                    ImportEventInput {
                        occurred_at: "2026-01-01T09:00".to_string(),
                        kind: "note".to_string(),
                        note: "already here".to_string(),
                    },
                    ImportEventInput {
                        occurred_at: "2026-01-02T09:00".to_string(),
                        kind: "email".to_string(),
                        note: "acknowledged".to_string(),
                    },
                ],
                correspondence: vec![],
            },
        };

        let (added, emails) = merge_import_row(&conn, &merge).unwrap();
        assert_eq!(added, 1, "only the event the target lacked is added");
        assert_eq!(emails, 0, "no correspondence in this batch");

        let row = fetch_application(&conn, id).unwrap();
        assert_eq!(row.status, "interviewing", "local status wins");
        assert_eq!(row.location, "Berlin", "non-empty local fields are kept");
        assert_eq!(row.posting_url, "https://acme.test/jobs/1", "empty fields are filled");
        assert_eq!(row.salary_amount, Some(120_000.0));
        assert!(row.notes.contains("my own note") && row.notes.contains("Imported from Flosa"));

        let events: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM application_events WHERE application_id = ?1",
                params![id],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(events, 2);
    }

    #[test]
    fn email_detection_separates_pasted_emails_from_notes() {
        let ack = "Dear Joseph,\n\nThank you for your interest in a career at BRG.\n\n\
                   We have received your application.\n\nSincerely,\nBRG Recruiting";
        let letter = "September 3, 2026\n\nJoseph Guarino\n19 Galaxy Drive\nRochester, NY 14617\n\n\
                      Dear Joseph:\n\nThis is to confirm that we have received your application \
                      for the Security Analyst position.";
        let note = "Got an email saying to schedule a video interview time. Finally scheduled it \
                    right before the 2-week expiry on the link.";
        assert!(looks_like_email(ack));
        assert!(looks_like_email(letter), "a formal letter still counts");
        assert!(!looks_like_email(note), "a personal note must stay a note");
        assert!(is_placeholder_note("$1a"));
        assert!(is_placeholder_note("$1b $1c"));
        assert!(!is_placeholder_note("$1a and some text"));
    }

    #[test]
    fn note_fixes_upgrade_old_imports_and_clean_placeholders() {
        let body = "Dear Joseph,\n\nThank you for applying. We have received your application.\n\n\
                    Sincerely,\nAcme Recruiting";
        let rows = vec![
            (
                1_i64,
                10_i64,
                "2026-01-01T09:00".to_string(),
                "email".to_string(),
                format!("Application Acknowledgement\n\n{body}"),
            ),
            (
                2,
                10,
                "2026-01-02T09:00".to_string(),
                "email".to_string(),
                "Application Acknowledgement\n\n$1a".to_string(),
            ),
            (
                3,
                11,
                "2026-01-03T09:00".to_string(),
                "note".to_string(),
                "Applied (imported from Flosa)".to_string(),
            ),
        ];
        let fixes = plan_note_fixes(&rows);
        assert_eq!(fixes.len(), 2, "the plain note is left alone");
        match &fixes[0] {
            NoteFix::Email {
                event_id,
                label,
                body: moved,
                ..
            } => {
                assert_eq!(*event_id, 1);
                assert_eq!(label, "Application Acknowledgement");
                assert_eq!(moved, body);
            }
            _ => panic!("the first fix should file the email"),
        }
        match &fixes[1] {
            NoteFix::Placeholder { event_id, label, .. } => {
                assert_eq!(*event_id, 2);
                assert_eq!(label, "Application Acknowledgement");
            }
            _ => panic!("the second fix should clean the placeholder"),
        }
    }

    #[test]
    fn note_fixes_are_applied_in_place() {
        let conn = test_db();
        let id = insert_application(&conn, &app_input("Acme", "Engineer")).unwrap();
        let body = "Dear Joseph,\n\nThank you for applying. We have received your application.\n\n\
                    Sincerely,\nAcme";
        insert_event(
            &conn,
            id,
            "2026-01-01T09:00",
            "email",
            &format!("Application Acknowledgement\n\n{body}"),
        )
        .unwrap();
        insert_event(
            &conn,
            id,
            "2026-01-02T09:00",
            "email",
            "Application Acknowledgement\n\n$1a",
        )
        .unwrap();
        insert_event(
            &conn,
            id,
            "2026-01-03T09:00",
            "note",
            "Applied (imported from Flosa)",
        )
        .unwrap();

        let rows: Vec<(i64, i64, String, String, String)> = {
            let mut stmt = conn
                .prepare(
                    "SELECT id, application_id, occurred_at, kind, note FROM application_events",
                )
                .unwrap();
            let mapped = stmt
                .query_map([], |r| {
                    Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?))
                })
                .unwrap();
            mapped.collect::<rusqlite::Result<_>>().unwrap()
        };
        let fixes = plan_note_fixes(&rows);
        assert_eq!(fixes.len(), 2, "one email and one placeholder");
        apply_note_fixes(&conn, &fixes).unwrap();

        let notes: Vec<String> = {
            let mut stmt = conn
                .prepare("SELECT note FROM application_events ORDER BY occurred_at")
                .unwrap();
            let mapped = stmt.query_map([], |r| r.get(0)).unwrap();
            mapped.collect::<rusqlite::Result<_>>().unwrap()
        };
        assert_eq!(
            notes,
            vec![
                "Application Acknowledgement",
                "Application Acknowledgement",
                "Applied (imported from Flosa)",
            ]
        );
        let emails: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM application_correspondence WHERE application_id = ?1",
                params![id],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(emails, 1);
        let linked: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM application_events WHERE correspondence_id IS NOT NULL",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(linked, 1);
    }

    #[test]
    fn import_row_files_pasted_email_and_links_it() {
        let conn = test_db();
        let body = "Hello Joseph,\n\nThank you for applying. We will review your application.\n\n\
                    Best regards,\nAcme";
        let item = ImportApplicationInput {
            app: app_input("Acme", "Engineer"),
            events: vec![ImportEventInput {
                occurred_at: "2026-01-01T09:00".to_string(),
                kind: "email".to_string(),
                note: "Application Acknowledgement".to_string(),
            }],
            correspondence: vec![ImportCorrespondenceInput {
                occurred_at: "2026-01-01T09:00".to_string(),
                kind: "email".to_string(),
                body: body.to_string(),
                event_index: Some(0),
            }],
        };
        let (events, emails) = insert_import_row(&conn, &item).unwrap();
        assert_eq!((events, emails), (1, 1));

        let app_id: i64 = conn
            .query_row("SELECT id FROM applications LIMIT 1", [], |r| r.get(0))
            .unwrap();
        let (note, correspondence_id): (String, Option<i64>) = conn
            .query_row(
                "SELECT note, correspondence_id FROM application_events WHERE application_id = ?1",
                params![app_id],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .unwrap();
        assert_eq!(note, "Application Acknowledgement");
        let stored: String = conn
            .query_row(
                "SELECT body FROM application_correspondence WHERE id = ?1",
                params![correspondence_id.unwrap()],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(stored, body);
    }

    #[test]
    fn merge_upgrades_an_old_style_email_entry_in_place() {
        let conn = test_db();
        let id = insert_application(&conn, &app_input("Acme", "Engineer")).unwrap();
        let body = "Dear Joseph,\n\nThank you for your application. We have received your \
                    application.\n\nSincerely,\nAcme";
        insert_event(
            &conn,
            id,
            "2026-01-01T09:00",
            "email",
            &format!("Application Acknowledgement\n\n{body}"),
        )
        .unwrap();

        let merge = ImportMerge {
            target_id: id,
            item: ImportApplicationInput {
                app: app_input("Acme", "Engineer"),
                events: vec![ImportEventInput {
                    occurred_at: "2026-01-01T09:00".to_string(),
                    kind: "email".to_string(),
                    note: "Application Acknowledgement".to_string(),
                }],
                correspondence: vec![ImportCorrespondenceInput {
                    occurred_at: "2026-01-01T09:00".to_string(),
                    kind: "email".to_string(),
                    body: body.to_string(),
                    event_index: Some(0),
                }],
            },
        };
        let (added, emails) = merge_import_row(&conn, &merge).unwrap();
        assert_eq!((added, emails), (0, 1), "no duplicate entry, one email filed");

        let count: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM application_events WHERE application_id = ?1",
                params![id],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(count, 1, "the old entry was upgraded, not duplicated");
        let (note, correspondence_id): (String, Option<i64>) = conn
            .query_row(
                "SELECT note, correspondence_id FROM application_events WHERE application_id = ?1",
                params![id],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .unwrap();
        assert_eq!(note, "Application Acknowledgement");
        assert!(correspondence_id.is_some());
    }
}
