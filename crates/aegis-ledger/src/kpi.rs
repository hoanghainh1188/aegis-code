//! The PoC's KPIs (Proposal §8) from issue records. Only finished runs
//! count; the denominator of the acceptance rate is every finished run,
//! failures included, as the Proposal asks.

use std::fmt;

use crate::{IssueRecord, Outcome, ReviewVerdict, Tier};

/// PoC thresholds of Proposal §8.
pub const ACCEPT_RATE_MIN: f64 = 0.40;
/// Each language's own acceptance rate (ADR 0005).
pub const LANGUAGE_ACCEPT_RATE_MIN: f64 = 0.35;
pub const COST_PER_ISSUE_MAX: f64 = 4.0;
pub const REVIEW_MINUTES_MAX: f64 = 15.0;
pub const CACHE_READ_MIN: f64 = 0.70;
/// "Accepted" allows the reviewer this many edited lines.
pub const ACCEPT_MAX_EDITED_LINES: u32 = 10;

#[derive(Debug, Clone, PartialEq)]
pub struct Kpi {
    pub runs: usize,
    pub prs_opened: usize,
    pub reviewed: usize,
    pub accepted: usize,
    pub broke_tests: usize,
    pub mean_cost_usd: Option<f64>,
    pub mean_review_minutes: Option<f64>,
    pub cache_read_ratio: Option<f64>,
    pub expert_runs: usize,
    pub hidden_ran: usize,
    pub hidden_passed: usize,
    /// Runs without a review yet among those that opened a PR.
    pub awaiting_review: usize,
    /// Runs stopped because the answer had no verifiable sources (#508).
    pub held_for_sources: usize,
    /// Runs the diagnosis lane took (#451): a report on the ticket, no PR.
    /// They are not attempts at a fix, so acceptance leaves them out.
    pub diagnosed: usize,
    /// Fix attempts that stopped because the dollar budget was reached.
    pub stopped_budget: usize,
    /// Fix attempts that stopped at the step/call cap or because no PR could open.
    pub stopped_steps: usize,
    /// Fix attempts where Expert failed repeatedly.
    pub stopped_expert_fail: usize,
    /// Shadow jobs (#699) whose gate passed: no PR was opened, so they are
    /// counted apart from the runs above.
    pub shadowed: usize,
    /// Those a person graded: "if it were a PR, would you merge it?".
    pub shadow_reviewed: usize,
    /// Those graded as accepted, as [`accepted`] counts a PR.
    pub shadow_accepted: usize,
}

fn mean(values: impl Iterator<Item = f64>) -> Option<f64> {
    let (sum, n) = values.fold((0.0, 0u32), |(s, n), v| (s + v, n + 1));
    (n > 0).then(|| sum / f64::from(n))
}

/// Whether the PR of `record` was accepted, as the KPI counts it.
pub fn accepted(record: &IssueRecord) -> bool {
    record.review.is_some_and(|r| match r.verdict {
        ReviewVerdict::Accepted => true,
        ReviewVerdict::AcceptedWithEdits => r.lines_edited <= ACCEPT_MAX_EDITED_LINES,
        ReviewVerdict::Rejected => false,
    })
}

impl Kpi {
    pub fn from_records<'a>(records: impl IntoIterator<Item = &'a IssueRecord>) -> Self {
        let records: Vec<&IssueRecord> = records.into_iter().collect();
        let shadowed: Vec<&&IssueRecord> = records
            .iter()
            .filter(|r| r.outcome == Some(Outcome::Shadowed))
            .collect();
        // A plan waiting for approval (#675) has not finished; a feature's
        // part merged into its integration branch (#678) is not one of its
        // own: the feature's PR at the end is. A shadow job (#699) opened
        // no PR to measure: its reviews count apart.
        let finished: Vec<&IssueRecord> = records
            .iter()
            .copied()
            .filter(|r| {
                r.outcome.is_some_and(|o| {
                    !matches!(
                        o,
                        Outcome::AwaitingApproval | Outcome::Integrated | Outcome::Shadowed
                    )
                })
            })
            .collect();
        let prs: Vec<&&IssueRecord> = finished
            .iter()
            .filter(|r| r.outcome == Some(Outcome::PrOpened))
            .collect();
        let (read, total) = finished.iter().flat_map(|r| r.tokens.values()).fold(
            (0u64, 0u64),
            |(read, total), t| {
                let input = t.input + t.cache_read + t.cache_write_5m + t.cache_write_1h;
                (read + t.cache_read, total + input)
            },
        );
        Self {
            runs: finished.len(),
            prs_opened: prs.len(),
            reviewed: finished.iter().filter(|r| r.review.is_some()).count(),
            accepted: finished.iter().filter(|r| accepted(r)).count(),
            broke_tests: finished
                .iter()
                .filter(|r| r.review.is_some_and(|v| v.broke_tests))
                .count(),
            mean_cost_usd: mean(finished.iter().map(|r| r.cost_usd)),
            mean_review_minutes: mean(
                finished
                    .iter()
                    .filter_map(|r| r.review.map(|v| v.review_minutes)),
            ),
            cache_read_ratio: (total > 0).then_some(read as f64 / total as f64),
            expert_runs: finished
                .iter()
                .filter(|r| r.tiers_used.contains(&Tier::Expert))
                .count(),
            hidden_ran: finished
                .iter()
                .filter(|r| r.hidden_tests_passed.is_some())
                .count(),
            hidden_passed: finished
                .iter()
                .filter(|r| r.hidden_tests_passed == Some(true))
                .count(),
            awaiting_review: prs.iter().filter(|r| r.review.is_none()).count(),
            held_for_sources: finished.iter().filter(|r| r.held_for_sources).count(),
            diagnosed: finished
                .iter()
                .filter(|r| r.outcome == Some(Outcome::Diagnosed))
                .count(),
            stopped_budget: finished
                .iter()
                .filter(|r| r.outcome == Some(Outcome::StoppedBudget))
                .count(),
            stopped_steps: finished
                .iter()
                .filter(|r| r.outcome == Some(Outcome::StoppedSteps))
                .count(),
            stopped_expert_fail: finished
                .iter()
                .filter(|r| r.outcome == Some(Outcome::StoppedExpertFail))
                .count(),
            shadowed: shadowed.len(),
            shadow_reviewed: shadowed.iter().filter(|r| r.review.is_some()).count(),
            shadow_accepted: shadowed.iter().filter(|r| accepted(r)).count(),
        }
    }

    /// Accepted PRs over the runs that tried a fix: diagnosed ones (#451)
    /// are left out.
    pub fn accept_rate(&self) -> Option<f64> {
        let fixes = self.runs - self.diagnosed;
        (fixes > 0).then_some(self.accepted as f64 / fixes as f64)
    }

    /// Shadow jobs graded as accepted over those graded (#699): what a
    /// pilot's reviewers would have merged. `None` before any grade.
    pub fn shadow_accept_rate(&self) -> Option<f64> {
        (self.shadow_reviewed > 0)
            .then_some(self.shadow_accepted as f64 / self.shadow_reviewed as f64)
    }

    /// Fix attempts that stopped without opening a PR (#511).
    pub fn stopped(&self) -> usize {
        self.stopped_budget + self.stopped_steps + self.stopped_expert_fail
    }

    /// Stop rate over fix attempts (`runs - diagnosed`).
    pub fn stop_rate(&self) -> Option<f64> {
        let fixes = self.runs - self.diagnosed;
        (fixes > 0).then(|| self.stopped() as f64 / fixes as f64)
    }

    fn stopped_summary(&self) -> String {
        let fixes = self.runs - self.diagnosed;
        if fixes == 0 {
            return "—".into();
        }
        format!(
            "{} ({} budget, {} steps, {} expert)",
            pct(self.stopped(), fixes),
            self.stopped_budget,
            self.stopped_steps,
            self.stopped_expert_fail
        )
    }
}

fn pct(part: usize, whole: usize) -> String {
    if whole == 0 {
        "—".into()
    } else {
        format!(
            "{:.0}% ({part}/{whole})",
            part as f64 * 100.0 / whole as f64
        )
    }
}

fn verdict(ok: Option<bool>) -> &'static str {
    match ok {
        Some(true) => "✔",
        Some(false) => "✘",
        None => "—",
    }
}

impl fmt::Display for Kpi {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let accept = self.accept_rate();
        let rows = [
            (
                "Accepted PRs (≤ 10 lines edited)",
                pct(self.accepted, self.runs - self.diagnosed),
                "≥ 40%",
                accept.map(|a| a >= ACCEPT_RATE_MIN),
            ),
            (
                "PRs breaking old tests (reached a person)",
                self.broke_tests.to_string(),
                "0",
                (self.reviewed > 0).then_some(self.broke_tests == 0),
            ),
            (
                "Cost per issue, failures included",
                self.mean_cost_usd
                    .map_or("—".into(), |c| format!("${c:.2}")),
                "≤ $4",
                self.mean_cost_usd.map(|c| c <= COST_PER_ISSUE_MAX),
            ),
            (
                "Review time per PR",
                self.mean_review_minutes
                    .map_or("—".into(), |m| format!("{m:.1} min")),
                "≤ 15 min",
                self.mean_review_minutes.map(|m| m <= REVIEW_MINUTES_MAX),
            ),
            (
                "Cache read ratio",
                self.cache_read_ratio
                    .map_or("—".into(), |r| format!("{:.0}%", r * 100.0)),
                "≥ 70%",
                self.cache_read_ratio.map(|r| r >= CACHE_READ_MIN),
            ),
            (
                "Runs that went to Expert",
                pct(self.expert_runs, self.runs),
                "tracked",
                None,
            ),
            (
                "Stopped without PR",
                self.stopped_summary(),
                "tracked",
                None,
            ),
            (
                "Hidden tests pass (eval runs)",
                pct(self.hidden_passed, self.hidden_ran),
                "tracked",
                None,
            ),
            (
                "Tickets diagnosed, no PR (triage lane)",
                pct(self.diagnosed, self.runs),
                "tracked",
                None,
            ),
            (
                "Runs held for unverified sources",
                pct(self.held_for_sources, self.runs),
                "tracked",
                None,
            ),
        ];
        writeln!(
            f,
            "{} runs, {} PRs opened, {} reviewed, {} awaiting review",
            self.runs, self.prs_opened, self.reviewed, self.awaiting_review
        )?;
        writeln!(f, "| KPI | Value | PoC threshold | |")?;
        writeln!(f, "| --- | --- | --- | --- |")?;
        for (name, value, threshold, ok) in rows {
            writeln!(f, "| {name} | {value} | {threshold} | {} |", verdict(ok))?;
        }
        // Only a pilot in shadow mode (#699) has any.
        if self.shadowed > 0 {
            writeln!(
                f,
                "| Shadow jobs a reviewer would merge ({} shadow jobs) | {} | tracked | — |",
                self.shadowed,
                pct(self.shadow_accepted, self.shadow_reviewed)
            )?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use super::*;
    use crate::{IssueId, Review, TokenCounts};

    fn record(
        id: &str,
        outcome: Outcome,
        cost: f64,
        review: Option<Review>,
        expert: bool,
    ) -> IssueRecord {
        let mut r = IssueRecord::new(IssueId::parse(id).unwrap());
        r.outcome = Some(outcome);
        r.cost_usd = cost;
        r.review = review;
        r.tiers_used = if expert {
            vec![Tier::Light, Tier::Core, Tier::Expert]
        } else {
            vec![Tier::Light, Tier::Core]
        };
        r.tokens = BTreeMap::from([(
            "core".into(),
            TokenCounts {
                input: 100,
                cache_read: 300,
                ..TokenCounts::default()
            },
        )]);
        r
    }

    fn review(verdict: ReviewVerdict, lines: u32, minutes: f64) -> Option<Review> {
        Some(Review {
            verdict,
            lines_edited: lines,
            review_minutes: minutes,
            broke_tests: false,
        })
    }

    #[test]
    fn kpis_follow_the_proposal() {
        let mut running = IssueRecord::new(IssueId::parse("running").unwrap());
        running.cost_usd = 9.0;
        let records = [
            record(
                "a",
                Outcome::PrOpened,
                1.0,
                review(ReviewVerdict::Accepted, 0, 5.0),
                false,
            ),
            record(
                "b",
                Outcome::PrOpened,
                2.0,
                review(ReviewVerdict::AcceptedWithEdits, 8, 10.0),
                false,
            ),
            record(
                "c",
                Outcome::PrOpened,
                3.0,
                review(ReviewVerdict::AcceptedWithEdits, 11, 15.0),
                true,
            ),
            record("d", Outcome::PrOpened, 2.0, None, false),
            record("e", Outcome::StoppedBudget, 4.0, None, true),
            running,
        ];
        let kpi = Kpi::from_records(&records);
        assert_eq!(
            (kpi.runs, kpi.prs_opened, kpi.reviewed, kpi.accepted),
            (5, 4, 3, 2)
        );
        assert_eq!(kpi.accept_rate(), Some(0.4));
        assert_eq!(
            (
                kpi.stopped_budget,
                kpi.stopped_steps,
                kpi.stopped_expert_fail
            ),
            (1, 0, 0)
        );
        assert_eq!(kpi.stopped(), 1);
        assert_eq!(kpi.stop_rate(), Some(0.2));
        assert_eq!(kpi.mean_cost_usd, Some(2.4));
        assert_eq!(kpi.mean_review_minutes, Some(10.0));
        assert_eq!(kpi.cache_read_ratio, Some(0.75));
        assert_eq!((kpi.expert_runs, kpi.awaiting_review), (2, 1));
        let text = kpi.to_string();
        assert!(text.starts_with("5 runs, 4 PRs opened, 3 reviewed, 1 awaiting review"));
        assert!(
            text.contains("| Accepted PRs (≤ 10 lines edited) | 40% (2/5) | ≥ 40% | ✔ |"),
            "{text}"
        );
        assert!(
            text.contains(
                "| Stopped without PR | 20% (1/5) (1 budget, 0 steps, 0 expert) | tracked | — |"
            ),
            "{text}"
        );
        assert!(text.contains("| Cost per issue, failures included | $2.40 | ≤ $4 | ✔ |"));
        assert!(text.contains("| Hidden tests pass (eval runs) | — | tracked | — |"));
    }

    #[test]
    fn a_plan_waiting_for_approval_is_not_a_finished_run() {
        let records = [
            record("pr", Outcome::PrOpened, 1.0, None, false),
            record("plan", Outcome::AwaitingApproval, 0.5, None, false),
        ];
        let kpi = Kpi::from_records(&records);
        assert_eq!((kpi.runs, kpi.prs_opened, kpi.stopped()), (1, 1, 0));
        assert_eq!(kpi.mean_cost_usd, Some(1.0));
    }

    #[test]
    fn an_empty_ledger_has_no_values() {
        let kpi = Kpi::from_records(&[]);
        assert_eq!(kpi.accept_rate(), None);
        assert!(
            kpi.to_string()
                .contains("| Cost per issue, failures included | — | ≤ $4 | — |")
        );
    }

    #[test]
    fn shadow_jobs_are_graded_apart_from_the_runs() {
        let review = |verdict, lines_edited| Review {
            verdict,
            lines_edited,
            review_minutes: 5.0,
            broke_tests: false,
        };
        let records = [
            record(
                "a-1",
                Outcome::PrOpened,
                1.0,
                Some(review(ReviewVerdict::Accepted, 0)),
                false,
            ),
            record(
                "s-1",
                Outcome::Shadowed,
                1.0,
                Some(review(ReviewVerdict::Accepted, 0)),
                false,
            ),
            record(
                "s-2",
                Outcome::Shadowed,
                1.0,
                Some(review(ReviewVerdict::AcceptedWithEdits, 30)),
                false,
            ),
            record("s-3", Outcome::Shadowed, 1.0, None, false),
        ];
        let kpi = Kpi::from_records(&records);
        assert_eq!((kpi.runs, kpi.accepted, kpi.reviewed), (1, 1, 1));
        assert_eq!(
            (kpi.shadowed, kpi.shadow_reviewed, kpi.shadow_accepted),
            (3, 2, 1)
        );
        assert_eq!(kpi.shadow_accept_rate(), Some(0.5));
        assert!(
            kpi.to_string()
                .contains("| Shadow jobs a reviewer would merge (3 shadow jobs) | 50% (1/2) |"),
            "{kpi}"
        );
        let none = Kpi::from_records(&records[..1]);
        assert_eq!(none.shadow_accept_rate(), None);
        assert!(!none.to_string().contains("Shadow"), "{none}");
    }
}
