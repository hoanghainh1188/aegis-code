//! `/jobs`: the jobs with their status, tiers, cost and time, filtered by
//! repo and status (htmx swaps the table); `/jobs/{id}`: one job's runs
//! and what its ledger holds, call by call.
//!
//! Hidden test results are never shown (ADR 0005): the reviewer must not
//! know them before giving a verdict.

use crate::auth::TenantStore;
use aegis_ledger::{AnswerSummary, InputFlag, IssueRecord, LedgerEvent, LedgerStore, Outcome};
use aegis_store::{Job, JobFilter, JobSource, JobStatus, Page, RepoId, RepoRole, Store};
use askama::Template;
use axum::Extension;
use axum::extract::{Path, Query};
use axum::http::{HeaderMap, HeaderValue, header};
use serde::Deserialize;

use super::actions::{Done, SOURCES};
use super::dashboard::all_repos;
use super::patch::PatchView;
use super::view::{dollars, seconds, tiers};
use super::{Me, Nonce, WebError, WebResult, job_for, render};
use crate::auth::Access;

const PAGE_SIZE: u32 = 50;

/// A PR link only when it is one: the URL is shown as an `href`.
fn pr_link(job: &Job) -> Option<String> {
    job.pr_url
        .as_deref()
        .filter(|u| u.starts_with("https://"))
        .map(str::to_owned)
}

/// The issue's URL as a link only when it is one (#316): it comes from the
/// tracker and is shown as an `href`.
fn issue_link(record: &IssueRecord) -> Option<String> {
    record
        .issue_url
        .as_deref()
        .filter(|u| u.starts_with("https://"))
        .map(str::to_owned)
}

fn outcome(job: &Job) -> String {
    job.outcome
        .map_or("—".into(), |o| super::labels::outcome(o).to_owned())
}

pub(super) async fn record(store: &Store, job: &Job) -> Result<IssueRecord, WebError> {
    let events = store.ledger().events(&job.ledger_key).await?;
    Ok(IssueRecord::from_events(job.ledger_key.clone(), &events))
}

struct JobRow {
    id: i64,
    repo: String,
    issue_ref: String,
    status: &'static str,
    outcome: String,
    tiers: String,
    cost: String,
    wall_time: String,
    created_at: String,
    pr_url: Option<String>,
    can_review: bool,
    /// The issue's title once a run read it (#316).
    title: String,
}

#[derive(Debug, Deserialize)]
pub struct ListQuery {
    #[serde(default)]
    repo_id: String,
    #[serde(default)]
    status: String,
    #[serde(default)]
    cursor: String,
}

struct Choice {
    value: String,
    label: String,
    selected: bool,
}

#[derive(Template)]
#[template(path = "jobs.html")]
struct JobsPage<'a> {
    nonce: &'a str,
    me: &'a Me,
    repos: Vec<Choice>,
    statuses: Vec<Choice>,
    rows: Vec<JobRow>,
    next: Option<String>,
    /// This list's own URL, which its poll asks for while a job in it is
    /// queued or running (#310).
    live: Option<String>,
    /// The repos they maintain, where they may create a job (#309).
    creatable: Vec<Choice>,
    sources: Vec<Choice>,
}

#[derive(Template)]
#[template(path = "jobs_table.html")]
struct JobsTable {
    rows: Vec<JobRow>,
    next: Option<String>,
    live: Option<String>,
}

/// An empty select means "any"; anything else must parse.
fn optional<T>(text: &str, parse: impl Fn(&str) -> Option<T>) -> Result<Option<T>, WebError> {
    if text.is_empty() {
        return Ok(None);
    }
    parse(text).map(Some).ok_or_else(|| {
        WebError::new(
            axum::http::StatusCode::BAD_REQUEST,
            format!("invalid filter value: `{text}`"),
        )
    })
}

pub async fn list(
    TenantStore(store): TenantStore,
    Extension(nonce): Extension<Nonce>,
    Extension(access): Extension<Access>,
    Extension(me): Extension<Me>,
    headers: HeaderMap,
    Query(q): Query<ListQuery>,
) -> WebResult {
    let repo_id = optional(&q.repo_id, |t| t.parse().ok().map(RepoId))?;
    let status = optional(&q.status, JobStatus::parse)?;
    let cursor = optional(&q.cursor, |t| t.parse::<i64>().ok())?;
    let page = cursor.map_or(Page::first(PAGE_SIZE), |c| Page::after(c, PAGE_SIZE));
    let jobs = store
        .list_jobs_in(
            &JobFilter { repo_id, status },
            access.visible().as_deref(),
            page,
        )
        .await?;
    let mut repos = all_repos(&store).await?;
    repos.retain(|id, _| access.can(*id, RepoRole::Viewer));
    let next = jobs.next_page().and_then(Page::cursor).map(|c| {
        format!(
            "/jobs?repo_id={}&status={}&cursor={c}",
            repo_id.map_or(String::new(), |r| r.0.to_string()),
            status.map_or("", JobStatus::as_str),
        )
    });
    let live = jobs.items.iter().any(is_live).then(|| {
        format!(
            "/jobs?repo_id={}&status={}&cursor={}",
            repo_id.map_or(String::new(), |r| r.0.to_string()),
            status.map_or("", JobStatus::as_str),
            cursor.map_or(String::new(), |c| c.to_string()),
        )
    });
    let mut rows = Vec::with_capacity(jobs.items.len());
    for job in &jobs.items {
        let record = record(&store, job).await?;
        rows.push(JobRow {
            id: job.id.0,
            repo: repos
                .get(&job.repo_id)
                .map_or(format!("repo {}", job.repo_id.0), |r| r.slug.clone()),
            issue_ref: job.issue_ref.clone(),
            status: job.status.as_str(),
            outcome: outcome(job),
            tiers: tiers(&record),
            cost: dollars(record.cost_usd),
            wall_time: seconds(record.wall_time_s),
            created_at: crate::when::minute(job.created_at),
            title: record.issue_title.clone().unwrap_or_default(),
            pr_url: pr_link(job),
            can_review: can_review(job, &access),
        });
    }
    // A history restore wants the whole page, not the table.
    if headers.contains_key("hx-request") && !headers.contains_key("hx-history-restore-request") {
        let mut response = render(&JobsTable { rows, next, live })?;
        response
            .headers_mut()
            .insert(header::VARY, HeaderValue::from_static("HX-Request"));
        return Ok(response);
    }
    let creatable = repos
        .values()
        .filter(|r| access.can(r.id, RepoRole::Maintainer))
        .map(|r| Choice {
            value: r.id.0.to_string(),
            label: r.slug.clone(),
            selected: repo_id == Some(r.id),
        })
        .collect();
    let sources = SOURCES
        .into_iter()
        .map(|(value, label)| Choice {
            value: value.into(),
            label: label.into(),
            selected: value == crate::repo_issue::REPO_SOURCE,
        })
        .collect();
    let repos = repos
        .values()
        .map(|r| Choice {
            value: r.id.0.to_string(),
            label: r.slug.clone(),
            selected: repo_id == Some(r.id),
        })
        .collect();
    let statuses = ["queued", "running", "done", "failed", "cancelled"]
        .into_iter()
        .map(|s| Choice {
            value: s.into(),
            label: super::labels::status(s).into(),
            selected: status.map(JobStatus::as_str) == Some(s),
        })
        .collect();
    render(&JobsPage {
        nonce: nonce.as_str(),
        me: &me,
        repos,
        statuses,
        rows,
        next,
        live,
        creatable,
        sources,
    })
}

struct EventRow {
    kind: &'static str,
    detail: String,
    cost: String,
}

/// One ledger event as a line of the history; `None` for what the
/// reviewer must not see.
fn event_row(event: &LedgerEvent) -> Option<EventRow> {
    let row = |kind: &'static str, detail: String| EventRow {
        kind: crate::t(kind),
        detail,
        cost: String::new(),
    };
    Some(match event {
        LedgerEvent::Classified { kind } => {
            row("classify", super::labels::issue_kind(*kind).to_owned())
        }
        LedgerEvent::ModelCall {
            tier,
            model,
            tokens,
            cost_usd,
        } => EventRow {
            kind: crate::t("model call"),
            detail: format!(
                "{tier:?} · {model} · input {} · output {} · cache read {}",
                tokens.input, tokens.output, tokens.cache_read
            ),
            cost: dollars(*cost_usd),
        },
        LedgerEvent::ToolCalls { tier, calls } => {
            let calls: Vec<String> = calls
                .iter()
                .map(|c| {
                    let target = c
                        .target
                        .as_deref()
                        .map_or(String::new(), |t| format!("({t})"));
                    let error = if c.is_error { " ✘" } else { "" };
                    format!("{}{target}{error}", c.name)
                })
                .collect();
            row("tools", format!("{tier:?}: {}", calls.join(", ")))
        }
        LedgerEvent::TestReminded { tier, calls } => {
            row("test reminder", format!("{tier:?}, after {calls} turns"))
        }
        LedgerEvent::ImpactChecked { files, error } => {
            let text = match (error, files.is_empty()) {
                (Some(why), _) => format!("failed to query: {why}"),
                (None, true) => "no callers outside patch".to_owned(),
                (None, false) => files.join(", "),
            };
            row("call graph", text)
        }
        LedgerEvent::Escalated { reason, calls } => row(
            "escalate to Expert",
            format!("after {calls} turns: {reason}"),
        ),
        LedgerEvent::GateRun(run) => {
            let result = match (&run.failed_step, run.passed) {
                (_, true) => "passed".to_owned(),
                (Some(step), false) => format!("failed at step {step}"),
                (None, false) => "failed".to_owned(),
            };
            row(
                "gate",
                format!("{result} · {}", seconds(Some(run.duration_s))),
            )
        }
        LedgerEvent::SecretsRedacted { count } => row("redact secrets", format!("{count} values")),
        LedgerEvent::DeprecationsTaken { keys } => {
            row("take deprecations", format!("{} warnings", keys.len()))
        }
        LedgerEvent::Diagnosed {
            category,
            kept,
            dropped,
        } => row(
            "diagnose",
            format!(
                "{}: {kept} finding(s) with checked sources written back, {dropped} dropped",
                category.as_str()
            ),
        ),
        LedgerEvent::SourcesChecked { cited, wrong, held } => row(
            "check sources",
            match (wrong, held) {
                (0, _) => format!("{cited} cited, all found"),
                (w, false) => format!("{cited} cited, {w} not found; asked again"),
                (w, true) => format!("{cited} cited, {w} not found; held, no PR"),
            },
        ),
        LedgerEvent::SecretsBlocked { place, count } => {
            row("block secrets", format!("{count} in the {place}"))
        }
        LedgerEvent::HiddenTests { .. } => return None,
        // Shadow triage (#497) is measured against the review: a reviewer
        // who saw it might judge the PR by it. Only the KPI report shows it.
        LedgerEvent::Triaged { .. } | LedgerEvent::TicketMeta(_) => return None,
        // The answer is on the page already; the patch's base is plumbing.
        LedgerEvent::ShadowKept(_) => return None,
        LedgerEvent::ConflictResolved { sub_job, files } => row(
            "resolve conflict",
            format!("{sub_job}: {}", files.join(", ")),
        ),
        LedgerEvent::PrePassRan {
            recipe,
            version,
            files,
        } => row(
            "pre-pass",
            format!("{recipe} {version}: {}", files.join(", ")),
        ),
        LedgerEvent::Finished {
            outcome,
            wall_time_s,
        } => row(
            "finished",
            format!(
                "{} · {}",
                super::labels::outcome(*outcome),
                seconds(Some(*wall_time_s))
            ),
        ),
        LedgerEvent::Reviewed(r) => row(
            "review",
            format!(
                "{} · {} lines edited · {:.1} min",
                super::labels::verdict(r.verdict),
                r.lines_edited,
                r.review_minutes
            ),
        ),
        LedgerEvent::IssueRead { title, .. } => row("issue", title.clone()),
        LedgerEvent::InputFlagged(f) => row(
            "embedded instruction",
            format!("{}, {}: {}", f.source, f.location, f.excerpt),
        ),
        LedgerEvent::Answered(a) => match (a.fixed, &a.stop_reason) {
            (true, _) => row("answer", format!("fixed · {} changes", a.changes.len())),
            (false, Some(why)) => row("answer", format!("stopped · {why}")),
            (false, None) => row("answer", "stopped".into()),
        },
    })
}

/// One job of a PR's review rounds (#245): the job that opened it is
/// round 0.
struct RoundRow {
    id: i64,
    round: u32,
    status: &'static str,
    outcome: String,
    model_calls: u32,
    cost: String,
    created_at: String,
    current: bool,
}

/// The PR's jobs, from the one that opened it, when `job` is one of them
/// and the PR had rounds; their cost together.
async fn rounds_of(store: &Store, job: &Job) -> Result<(Vec<RoundRow>, String), WebError> {
    let root = match job.review_of {
        Some(root) => store.job(root).await?,
        None => Some(job.clone()),
    };
    let Some(root) = root else {
        return Ok((vec![], String::new()));
    };
    let rounds = store.review_rounds_of(root.id).await?;
    if rounds.is_empty() {
        return Ok((vec![], String::new()));
    }
    let mut rows = Vec::with_capacity(rounds.len() + 1);
    let mut total = 0.0;
    for j in std::iter::once(root).chain(rounds) {
        let r = record(store, &j).await?;
        total += r.cost_usd;
        rows.push(RoundRow {
            id: j.id.0,
            round: j.review_round,
            status: j.status.as_str(),
            outcome: outcome(&j),
            model_calls: r.model_calls,
            cost: dollars(r.cost_usd),
            created_at: crate::when::minute(j.created_at),
            current: j.id == job.id,
        });
    }
    Ok((rows, dollars(total)))
}

struct RunRow {
    attempt: u32,
    status: &'static str,
    error: String,
    started_at: String,
    ended_at: String,
}

/// The top of a job's page (#310): what changes while it runs. The page
/// includes it, and while the job is queued or running it reloads itself
/// from `/jobs/{id}/head`.
struct JobHead {
    id: i64,
    repo: String,
    issue_ref: String,
    /// Where the job came from: `github`, `cve`, `upgrade` (#809).
    source: &'static str,
    /// The issue's title and link once a run read it (#316).
    title: Option<String>,
    issue_url: Option<String>,
    ledger_key: String,
    status: &'static str,
    outcome: String,
    reason: String,
    pr_url: Option<String>,
    can_review: bool,
    /// A shadow job (#699): its review grades the PR it would have opened.
    shadow: bool,
    tiers: String,
    model_calls: u32,
    cost: String,
    wall_time: String,
    /// A review round: the job whose PR it works on, where it is reviewed.
    review_of: Option<i64>,
    /// The job this one runs again.
    retry_of: Option<i64>,
    /// A maintainer may cancel a queued or running job not yet asked to
    /// stop, and run a failed or cancelled one again.
    can_cancel: bool,
    can_retry: bool,
    /// A maintainer may approve a plan that waits for it and is not
    /// approved yet (#675, #677).
    can_approve: bool,
    /// A maintainer may ask for a shadow job's PR (#699), once, when it
    /// kept a whole patch and its answer.
    can_open_pr: bool,
    /// A maintainer may ask for an error spike's fix (#706) once its
    /// diagnosis is done.
    can_fix: bool,
    /// The shadow job whose PR this one opens (#699).
    publish_of: Option<i64>,
    /// Queued or running: the head asks for itself again.
    live: bool,
}

/// Whether a job's PR may be reviewed from its row or its page: it opened
/// one or is a shadow job that would have, it is not a review round (a round's PR is reviewed on the job that
/// opened it, #563), and the viewer reviews in its repo.
fn can_review(job: &Job, access: &Access) -> bool {
    // A shadow job (#699) is graded as the PR it would have opened.
    matches!(job.outcome, Some(Outcome::PrOpened | Outcome::Shadowed))
        && job.review_of.is_none()
        && access.can(job.repo_id, RepoRole::Reviewer)
}

/// A job that may still change.
fn is_live(job: &Job) -> bool {
    matches!(job.status, JobStatus::Queued | JobStatus::Running)
}

async fn head_of(
    store: &Store,
    access: &Access,
    job: &Job,
    record: &IssueRecord,
) -> Result<JobHead, WebError> {
    let repo = store.repo(job.repo_id).await?;
    let maintains = access.can(job.repo_id, RepoRole::Maintainer);
    // A plan waits for approval until it is approved (#677).
    let waits =
        job.outcome == Some(Outcome::AwaitingApproval) && store.approval(job.id).await?.is_none();
    Ok(JobHead {
        id: job.id.0,
        repo: repo.map_or(format!("repo {}", job.repo_id.0), |r| r.slug),
        issue_ref: job.issue_ref.clone(),
        source: job.source.as_str(),
        title: record.issue_title.clone(),
        issue_url: issue_link(record),
        ledger_key: job.ledger_key.as_str().to_owned(),
        status: job.status.as_str(),
        outcome: outcome(job),
        reason: job.reason.clone().unwrap_or_default(),
        pr_url: pr_link(job),
        can_review: can_review(job, access),
        shadow: job.shadow,
        tiers: tiers(record),
        model_calls: record.model_calls,
        cost: dollars(record.cost_usd),
        wall_time: seconds(record.wall_time_s),
        review_of: job.review_of.map(|r| r.0),
        retry_of: job.retry_of.map(|r| r.0),
        can_cancel: maintains && is_live(job) && !job.cancel_requested,
        can_retry: maintains && matches!(job.status, JobStatus::Failed | JobStatus::Cancelled),
        can_approve: maintains && waits,
        can_open_pr: maintains
            && job.outcome == Some(Outcome::Shadowed)
            && store.shadow_publish_refusal(job).await?.is_none(),
        can_fix: maintains
            && job.source == JobSource::Apm
            && job.outcome == Some(Outcome::Diagnosed)
            && !job.issue_ref.ends_with(aegis_store::ANOMALY_FIX_SUFFIX),
        publish_of: job.publish_of.map(|j| j.0),
        live: is_live(job),
    })
}

#[derive(Template)]
#[template(path = "job.html")]
struct JobPage<'a> {
    nonce: &'a str,
    me: &'a Me,
    head: JobHead,
    runs: Vec<RunRow>,
    events: Vec<EventRow>,
    rounds: Vec<RoundRow>,
    rounds_cost: String,
    /// What the form that led here did (#309).
    notice: Option<&'static str>,
    /// The agent's last final answer (#316).
    answer: Option<AnswerSummary>,
    /// Embedded instructions the platform found in what the job read
    /// (#444).
    input_flags: Vec<InputFlag>,
    /// The patch its PR holds (#312).
    patch: Option<PatchView>,
    /// The report the diagnosis lane wrote back to the ticket (#451).
    diagnosis: Option<String>,
    /// Its diagnosis is kept as a memory (#657).
    diagnosis_confirmed: bool,
    /// Who looks may confirm it: a reviewer of the repo.
    can_confirm: bool,
    /// The repo memories it was given (#658).
    memories: Vec<RecalledView>,
}

/// One memory a job was given, as its page shows it.
struct RecalledView {
    id: i64,
    rank: i32,
    kind: &'static str,
    title: String,
    source_ref: String,
    shared: bool,
    /// Who marked it obsolete, and when.
    obsolete: Option<String>,
    can_mark: bool,
}

fn recalled_view(access: &Access, r: aegis_store::RecalledMemory) -> RecalledView {
    let can_mark = r.obsolete.is_none() && super::actions::may_curate(access, &r.memory);
    RecalledView {
        id: r.memory.id.0,
        rank: r.rank,
        kind: r.memory.kind.as_str(),
        title: r.memory.title,
        source_ref: r.memory.source_ref,
        shared: r.memory.scope == aegis_store::MemoryScope::Tenant,
        obsolete: r
            .obsolete
            .map(|(at, by)| format!("{by}, {}", crate::when::second(at))),
        can_mark,
    }
}

#[derive(Template)]
#[template(path = "job_head_fragment.html")]
struct JobHeadFragment<'a> {
    me: &'a Me,
    head: JobHead,
}

#[derive(Debug, Default, Deserialize)]
pub struct DetailQuery {
    #[serde(default)]
    done: String,
}

pub async fn detail(
    TenantStore(store): TenantStore,
    Extension(nonce): Extension<Nonce>,
    Extension(access): Extension<Access>,
    Extension(me): Extension<Me>,
    Path(id): Path<i64>,
    Query(q): Query<DetailQuery>,
) -> WebResult {
    let job = job_for(&store, &access, id, RepoRole::Viewer).await?;
    let events = store.ledger().events(&job.ledger_key).await?;
    let record = IssueRecord::from_events(job.ledger_key.clone(), &events);
    let time = |t: time::OffsetDateTime| crate::when::second(t);
    let runs = store
        .list_runs(job.id, Page::first(Page::MAX_LIMIT))
        .await?
        .items
        .into_iter()
        .map(|r| RunRow {
            attempt: r.attempt,
            status: r.status.as_str(),
            error: r.error.unwrap_or_default(),
            started_at: time(r.started_at),
            ended_at: r.ended_at.map_or("—".into(), time),
        })
        .collect();
    let (rounds, rounds_cost) = rounds_of(&store, &job).await?;
    render(&JobPage {
        nonce: nonce.as_str(),
        me: &me,
        head: head_of(&store, &access, &job, &record).await?,
        runs,
        events: events.iter().filter_map(event_row).collect(),
        rounds,
        rounds_cost,
        notice: Done::parse(&q.done).map(Done::message),
        answer: record.answer.clone(),
        input_flags: record.input_flags.clone(),
        patch: super::patch::of(&store, job.id).await?,
        diagnosis: store.diagnosis(job.id).await?,
        diagnosis_confirmed: crate::memory_learn::diagnosis_confirmed(&store, &job).await?,
        can_confirm: access.can(job.repo_id, RepoRole::Reviewer),
        memories: store
            .recalled_memories(job.id)
            .await?
            .into_iter()
            .map(|r| recalled_view(&access, r))
            .collect(),
    })
}

#[derive(Debug, Default, Deserialize)]
pub struct HeadQuery {
    /// Asked by a page that showed the job live.
    #[serde(default)]
    live: String,
}

/// `/jobs/{id}/head`: the page's head, for its poll (#310). A job that
/// ended since the page showed it live makes the page load once more,
/// with its final runs and history and no poll.
pub async fn head(
    TenantStore(store): TenantStore,
    Extension(access): Extension<Access>,
    Extension(me): Extension<Me>,
    Path(id): Path<i64>,
    Query(q): Query<HeadQuery>,
) -> WebResult {
    let job = job_for(&store, &access, id, RepoRole::Viewer).await?;
    let record = record(&store, &job).await?;
    let head = head_of(&store, &access, &job, &record).await?;
    let ended = !head.live && q.live == "1";
    let mut response = render(&JobHeadFragment { me: &me, head })?;
    if ended {
        response
            .headers_mut()
            .insert("hx-refresh", HeaderValue::from_static("true"));
    }
    Ok(response)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hidden_tests_never_reach_the_history() {
        let hidden = LedgerEvent::HiddenTests {
            passed: true,
            duration_s: 1.0,
        };
        assert!(event_row(&hidden).is_none());
        let triaged = LedgerEvent::Triaged {
            triage: aegis_ledger::Triage {
                category: aegis_ledger::TriageCategory::OpsOrConfig,
                confidence: 0.9,
                reason: "x".into(),
            },
        };
        assert!(event_row(&triaged).is_none());
        let finished = LedgerEvent::Finished {
            outcome: Outcome::PrOpened,
            wall_time_s: 90.0,
        };
        assert_eq!(event_row(&finished).unwrap().detail, "PR opened · 1.5 min");
    }

    /// The history's line names (#797), each of [`event_row`]'s kinds.
    const EVENT_KINDS: [&str; 19] = [
        "classify",
        "model call",
        "tools",
        "test reminder",
        "call graph",
        "escalate to Expert",
        "gate",
        "redact secrets",
        "take deprecations",
        "diagnose",
        "check sources",
        "block secrets",
        "resolve conflict",
        "finished",
        "review",
        "issue",
        "embedded instruction",
        "answer",
        "pre-pass",
    ];

    #[test]
    fn every_history_line_name_has_a_japanese_and_a_vietnamese_entry() {
        use aegis_pr::Locale;
        let missing: Vec<String> = EVENT_KINDS
            .into_iter()
            .flat_map(|en| {
                [Locale::Ja, Locale::Vi]
                    .into_iter()
                    .filter(move |l| super::super::i18n::translate(*l, en).is_none())
                    .map(move |l| format!("{}: {en:?}", l.as_str()))
            })
            .collect();
        assert!(
            missing.is_empty(),
            "no translation:\n{}",
            missing.join("\n")
        );
    }

    #[test]
    fn every_history_line_name_is_listed() {
        let src = include_str!("jobs.rs");
        let start = src.find("fn event_row").unwrap();
        let body = &src[start..start + src[start..].find("\n}\n").unwrap()];
        let mut named = Vec::new();
        for opener in ["row(\"", "row(\n", "crate::t(\""] {
            let mut rest = body;
            while let Some(at) = rest.find(opener) {
                rest = &rest[at + opener.len()..];
                let text = rest.trim_start().trim_start_matches('"');
                if let Some(end) = text.find('"') {
                    named.push(text[..end].to_owned());
                }
            }
        }
        for name in named.iter().filter(|n| !n.is_empty() && !n.contains('{')) {
            assert!(
                EVENT_KINDS.contains(&name.as_str()),
                "{name:?} is not in EVENT_KINDS"
            );
        }
    }

    /// The "·" sits only between a PR link and a review link (#805).
    #[test]
    fn the_pr_cell_separates_only_two_links() {
        let row = |pr: Option<&str>, review: bool| JobRow {
            id: 7,
            repo: "demo".into(),
            issue_ref: "demo-org/demo#1".into(),
            status: "done",
            outcome: "—".into(),
            tiers: "—".into(),
            cost: "$0.00".into(),
            wall_time: "—".into(),
            created_at: "2026-12-10 03:34".into(),
            pr_url: pr.map(Into::into),
            can_review: review,
            title: String::new(),
        };
        let cell = |r: JobRow| {
            let html = JobsTable {
                rows: vec![r],
                next: None,
                live: None,
            }
            .render()
            .unwrap();
            let td = html.rfind("<td>").unwrap();
            html[td + 4..td + html[td..].find("</td>").unwrap()].to_owned()
        };
        let pr = Some("https://example.com/pr/1");
        assert!(cell(row(pr, true)).contains("</a> · <a"));
        assert!(!cell(row(None, true)).contains('·'));
        assert!(!cell(row(pr, false)).contains('·'));
        assert!(cell(row(None, false)).trim().is_empty());
    }
}
