use serde::{Deserialize, Serialize};

/// One job application. Field names serialize to camelCase for the frontend.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Application {
    pub id: i64,
    pub company: String,
    pub role: String,
    pub status: String,
    pub source: String,
    pub posting_url: String,
    pub location: String,
    pub work_mode: String,
    /// Compensation amount as a number (sort/format/sync friendly).
    pub salary_amount: Option<f64>,
    /// Optional upper bound of a pay range.
    pub salary_amount_max: Option<f64>,
    /// ISO currency code, default USD.
    pub salary_currency: String,
    /// Empty (not listed), or: yearly | monthly | hourly | contract | other
    pub salary_period: String,
    pub contact_name: String,
    pub contact_email: String,
    pub notes: String,
    /// Full job posting text so you can re-read what you applied to.
    pub posting_text: String,
    pub applied_at: Option<String>,
    /// Date to follow up on this application (reminder logic comes later).
    pub next_followup_at: Option<String>,
    pub created_at: String,
    pub updated_at: String,
    /// Newest past timeline entry (`YYYY-MM-DD`), computed on read. This is
    /// what "Updated" means to a person; `updated_at` is the row's write
    /// timestamp and moves on imports/sync bookkeeping too.
    pub last_activity_at: Option<String>,
}

/// Payload sent when creating or updating an application.
/// Moving/editing in the UI always sends the full record, so both use one struct.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ApplicationInput {
    pub company: String,
    pub role: String,
    pub status: String,
    pub source: String,
    pub posting_url: String,
    pub location: String,
    pub work_mode: String,
    pub salary_amount: Option<f64>,
    /// Optional upper bound of a pay range.
    pub salary_amount_max: Option<f64>,
    pub salary_currency: String,
    pub salary_period: String,
    pub contact_name: String,
    pub contact_email: String,
    pub notes: String,
    pub posting_text: String,
    pub applied_at: Option<String>,
    pub next_followup_at: Option<String>,
}

/// One timeline entry in an application's history.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ApplicationEvent {
    pub id: i64,
    pub application_id: i64,
    /// Local date `YYYY-MM-DD`, or datetime `YYYY-MM-DDTHH:MM` with a time kept.
    pub occurred_at: String,
    /// note | call | interview | offer | decision | status_change | email | meeting
    pub kind: String,
    pub note: String,
    /// Set when this entry is the timeline record of a stored correspondence item.
    pub correspondence_id: Option<i64>,
    pub created_at: String,
    pub updated_at: String,
}

/// Payload for creating or updating a timeline event.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EventInput {
    pub occurred_at: Option<String>,
    pub kind: String,
    pub note: String,
}

/// Timeline event prebuilt by an importer (e.g. Flosa import).
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ImportEventInput {
    pub occurred_at: String,
    pub kind: String,
    pub note: String,
}

/// One pasted email from an import row, to be stored as correspondence and
/// linked to the timeline entry it came from.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ImportCorrespondenceInput {
    pub occurred_at: String,
    /// email | call | meeting
    pub kind: String,
    pub body: String,
    /// Index into the row's `events` array for the event this email backs.
    #[serde(default)]
    pub event_index: Option<usize>,
}

/// One application plus its prebuilt timeline, from an import batch.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ImportApplicationInput {
    #[serde(flatten)]
    pub app: ApplicationInput,
    pub events: Vec<ImportEventInput>,
    /// Pasted emails found in the milestone notes.
    #[serde(default)]
    pub correspondence: Vec<ImportCorrespondenceInput>,
}

/// One incoming row that should be merged into an application that is already
/// in the tracker instead of being inserted as a second copy.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ImportMerge {
    pub target_id: i64,
    #[serde(flatten)]
    pub item: ImportApplicationInput,
}

/// A whole-file import batch: everything lands in one transaction.
/// When `replace` is set, applications imported earlier (source tag
/// "Flosa import") are removed in the same transaction first.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ImportBatch {
    pub applications: Vec<ImportApplicationInput>,
    #[serde(default)]
    pub replace: bool,
    /// Rows the user chose to merge into an existing application.
    #[serde(default)]
    pub merges: Vec<ImportMerge>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ImportResult {
    pub imported: usize,
    pub events: usize,
    pub replaced: usize,
    pub merged: usize,
    /// Timeline events that were new to the merge targets.
    pub merged_events: usize,
    /// Pasted emails filed as correspondence.
    pub emails: usize,
}

/// Outcome of converting email-like notes on already-imported applications.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct EmailConversionReport {
    pub dry_run: bool,
    pub emails: usize,
    pub placeholders: usize,
    pub applications: usize,
}

/// One incoming row that already exists in the tracker, as reported to the
/// import preview so the user can choose merge / skip / import as new.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DuplicateMatch {
    /// Index into the batch's `applications` array.
    pub index: usize,
    pub app_id: i64,
    pub company: String,
    pub role: String,
    pub status: String,
    pub applied_at: Option<String>,
    pub source: String,
    /// "companyRole" or "postingUrl" — how the pair was matched.
    pub matched_by: String,
    /// True when the existing row came from an earlier Flosa import.
    pub same_source: bool,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DuplicateReport {
    pub matches: Vec<DuplicateMatch>,
    pub checked: usize,
}

/// One touch with the company: an email, a call, or a meeting.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ApplicationCorrespondence {
    pub id: i64,
    pub application_id: i64,
    /// email | call | meeting
    pub kind: String,
    /// Local date `YYYY-MM-DD`, or datetime `YYYY-MM-DDTHH:MM` with a time kept.
    pub occurred_at: String,
    /// Meetings only: virtual | in_person
    pub meeting_mode: Option<String>,
    /// Email body, call summary, or meeting notes.
    pub body: String,
    pub created_at: String,
    pub updated_at: String,
}

/// Payload for creating or updating a correspondence item.
/// `follow_up_status` optionally bumps the application's status in the same action.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CorrespondenceInput {
    /// Optional for compatibility; defaults to "email".
    pub kind: Option<String>,
    pub occurred_at: Option<String>,
    pub meeting_mode: Option<String>,
    pub body: String,
    pub follow_up_status: Option<String>,
}

// ---------- Vault ----------

/// One quick-paste profile field (arbitrary key/value row).
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProfileField {
    /// The field label itself is the key (e.g. "Full name").
    pub key: String,
    pub value: String,
    pub updated_at: String,
}

/// One reference contact for application forms.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ReferenceContact {
    pub id: i64,
    pub name: String,
    pub relationship: String,
    pub title: String,
    pub company: String,
    pub email: String,
    pub phone: String,
    pub linkedin: String,
    pub notes: String,
    pub created_at: String,
    pub updated_at: String,
}

/// Payload for creating or updating a reference contact.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ReferenceInput {
    pub name: String,
    pub relationship: String,
    pub title: String,
    pub company: String,
    pub email: String,
    pub phone: String,
    pub linkedin: String,
    pub notes: String,
}

/// One prepared interview/application answer.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PreparedAnswer {
    pub id: i64,
    pub title: String,
    /// application text often asks for a pasted version
    pub body: String,
    pub category: String,
    pub created_at: String,
    pub updated_at: String,
}

/// Payload for creating or updating a prepared answer.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AnswerInput {
    pub title: String,
    pub body: String,
    pub category: String,
}

/// One named resume version with its (paste-friendly) text.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ResumeVersion {
    pub id: i64,
    pub name: String,
    pub file_name: String,
    pub notes: String,
    pub content: String,
    pub created_at: String,
    pub updated_at: String,
}

/// Payload for creating or updating a resume version.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ResumeInput {
    pub name: String,
    pub file_name: String,
    pub notes: String,
    pub content: String,
}
