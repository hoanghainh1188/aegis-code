//! The AMS report page (#526, ADR 0011 §5): MTTR, SLA on time, triage or
//! PR, by tenant and SLA level, and each contract's spend, this month. A
//! person sees the tenants of the repos they have a role in; the platform's
//! admins see every one.

use crate::auth::TenantStore;
use aegis_lang::EolStatus;
use aegis_store::{AmsReport, AmsRow, BudgetState, RepoId, RepoRole, Store, TenantBudget};
use askama::Template;
use axum::Extension;

use super::{Me, Nonce, RepoAdmin, WebError, WebResult, render};
use crate::auth::Access;

pub(crate) struct Row {
    pub tenant: String,
    pub priority: String,
    pub done: i64,
    pub mttr: String,
    pub on_time: String,
    pub overdue_open: i64,
    pub triage: String,
    pub prs: String,
    pub total: bool,
}

fn pct(ratio: Option<f64>) -> String {
    ratio.map_or("—".into(), |r| format!("{:.0}%", r * 100.0))
}

/// `2h 05m`, `14m`, `40s`.
pub(crate) fn duration(seconds: Option<f64>) -> String {
    let Some(s) = seconds.filter(|s| s.is_finite() && *s >= 0.0) else {
        return "—".into();
    };
    let s = s.round() as u64;
    match (s / 3600, (s % 3600) / 60) {
        (0, 0) => format!("{s}s"),
        (0, m) => format!("{m}m"),
        (h, m) => format!("{h}h {m:02}m"),
    }
}

impl Row {
    fn of(r: &AmsRow, total: bool) -> Self {
        Self {
            tenant: r.tenant.clone(),
            priority: r.priority.clone(),
            done: r.done,
            mttr: duration(r.mttr_s),
            on_time: match r.with_deadline {
                0 => "—".into(),
                n => format!("{} ({}/{n})", pct(r.on_time_ratio()), r.on_time),
            },
            overdue_open: r.overdue_open,
            triage: pct(r.triage_ratio()),
            prs: pct(r.pr_ratio()),
            total,
        }
    }
}

pub(crate) struct Contract {
    pub tenant: String,
    pub spent: String,
    pub cap: String,
    pub state: &'static str,
}

impl Contract {
    fn of(b: &TenantBudget, store: &Store) -> Self {
        let state = b.state(store.budget_rules());
        Self {
            tenant: b.slug.clone(),
            spent: format!("${:.2}", b.spent_usd),
            cap: b
                .monthly_usd
                .map_or(crate::t("no cap").into(), |c| format!("${c:.2}")),
            state: match state {
                BudgetState::Spent => "spent",
                BudgetState::Warn => "warn",
                BudgetState::Ok | BudgetState::Unlimited => "",
            },
        }
    }
}

/// Each tenant's levels, then its total.
pub(crate) fn rows(report: &AmsReport) -> Vec<Row> {
    let mut tenants: Vec<&str> = report.rows.iter().map(|r| r.tenant.as_str()).collect();
    tenants.dedup();
    let mut out = Vec::new();
    for t in tenants {
        let levels: Vec<&AmsRow> = report.rows.iter().filter(|r| r.tenant == t).collect();
        out.extend(levels.iter().map(|r| Row::of(r, false)));
        if levels.len() > 1 {
            out.push(Row::of(&report.tenant_total(t), true));
        }
    }
    out
}

pub(crate) struct EolRow {
    pub tenant: String,
    pub repo_id: i64,
    pub repo_slug: String,
    pub product: String,
    pub kind: &'static str,
    pub version: String,
    pub cycle: String,
    pub source: String,
    pub eol_date: String,
    pub status_label: String,
    pub expired: bool,
    pub package: String,
    pub recommended_version: String,
    pub is_major: bool,
    pub requires_approval: bool,
    pub can_upgrade: bool,
    /// The repo's approved upgrade recipes an approved major upgrade can
    /// run (#809).
    pub recipes: Vec<String>,
}

#[derive(Template)]
#[template(path = "ams.html")]
struct AmsPage<'a> {
    nonce: &'a str,
    me: &'a Me,
    rows: Vec<Row>,
    contracts: Vec<Contract>,
    eol_rows: Vec<EolRow>,
    eol_warn_days: u32,
}

pub async fn page(
    TenantStore(store): TenantStore,
    Extension(nonce): Extension<Nonce>,
    Extension(access): Extension<Access>,
    Extension(me): Extension<Me>,
    Extension(repos): Extension<Option<RepoAdmin>>,
) -> WebResult {
    let visible = access.visible();
    let report = store.ams_report(visible.as_deref()).await?;
    let (eol_rows, eol_warn_days) = if let Some(admin) = repos.as_ref() {
        let eol = admin
            .eol()
            .report(&store, admin.modes(), visible.as_deref())
            .await?;
        let mut flat = Vec::new();
        for contract in eol.contracts {
            for repo in contract.repos {
                let can_maintain = access.can(RepoId(repo.repo_id), RepoRole::Maintainer);
                let recipes = if can_maintain {
                    recipe_names(&store, admin.modes(), RepoId(repo.repo_id)).await?
                } else {
                    Vec::new()
                };
                for f in repo.findings {
                    let (status_label, expired) = match f.status {
                        EolStatus::Expired { days_overdue: 0 } => ("EOL".into(), true),
                        EolStatus::Expired { days_overdue } => {
                            (format!("EOL ({days_overdue}d ago)"), true)
                        }
                        EolStatus::ExpiringSoon { days_left } => {
                            (format!("in {days_left}d"), false)
                        }
                        EolStatus::Supported => ("OK".into(), false),
                    };
                    let requires_approval = f.requires_approval();
                    let recommended_version = f.recommended_version.unwrap_or_default();
                    let can_upgrade = can_maintain && !recommended_version.is_empty();
                    flat.push(EolRow {
                        tenant: contract.tenant.clone(),
                        repo_id: repo.repo_id,
                        repo_slug: repo.repo_slug.clone(),
                        product: f.component.product,
                        kind: f.component.kind.as_str(),
                        version: f.component.version,
                        cycle: f.component.cycle,
                        source: f.component.source,
                        eol_date: f.eol_date,
                        status_label,
                        expired,
                        package: f.component.package,
                        recommended_version,
                        is_major: f.is_major_upgrade,
                        requires_approval,
                        can_upgrade,
                        recipes: recipes.clone(),
                    });
                }
            }
        }
        (flat, eol.warn_days)
    } else {
        (Vec::new(), crate::eol::DEFAULT_WARN_DAYS)
    };
    render(&AmsPage {
        nonce: nonce.as_str(),
        me: &me,
        rows: rows(&report),
        contracts: report
            .contracts
            .iter()
            .map(|c| Contract::of(c, &store))
            .collect(),
        eol_rows,
        eol_warn_days,
    })
}

/// The names of the upgrade recipes approved for `repo` (#809), as its
/// jobs will read them; none when its configuration does not build.
async fn recipe_names(
    store: &Store,
    modes: &aegis_lifecycle::Modes,
    repo: RepoId,
) -> Result<Vec<String>, WebError> {
    let Some(repo) = store.repo(repo).await? else {
        return Ok(Vec::new());
    };
    Ok(modes
        .run_config(&repo)
        .map(|cfg| {
            cfg.repo
                .upgrade_recipes
                .into_iter()
                .map(|r| r.name)
                .collect()
        })
        .unwrap_or_default())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn durations_read_at_a_glance() {
        assert_eq!(duration(None), "—");
        assert_eq!(duration(Some(40.4)), "40s");
        assert_eq!(duration(Some(14.0 * 60.0)), "14m");
        assert_eq!(duration(Some(7500.0)), "2h 05m");
        assert_eq!(duration(Some(f64::NAN)), "—");
    }
}
