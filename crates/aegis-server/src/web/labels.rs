//! Words for the codes the pages show (#797): a job's or a run's status,
//! a job's outcome, an issue's kind, a review's verdict. Each is English
//! text the catalog translates, never the code itself or its `Debug` name
//! (`pr_opened`, `PrOpened`).

use aegis_ledger::{IssueKind, Outcome, ReviewVerdict};

/// A job's status (`aegis_store::JobStatus`) or a run's
/// (`aegis_store::RunStatus`), as its badge says it.
pub fn status(code: &str) -> &'static str {
    crate::t(status_en(code))
}

fn status_en(code: &str) -> &'static str {
    match code {
        "queued" => "Queued",
        "running" => "Running",
        "done" => "Done",
        "failed" => "Failed",
        "cancelled" => "Cancelled",
        "finished" => "Finished",
        "interrupted" => "Interrupted",
        _ => "Unknown",
    }
}

pub fn outcome(outcome: Outcome) -> &'static str {
    crate::t(outcome_en(outcome))
}

fn outcome_en(outcome: Outcome) -> &'static str {
    match outcome {
        Outcome::PrOpened => "PR opened",
        Outcome::StoppedBudget => "Stopped: budget",
        Outcome::StoppedSteps => "Stopped: steps",
        Outcome::StoppedExpertFail => "Stopped: Expert failed",
        Outcome::Diagnosed => "Diagnosed, no PR",
        Outcome::AwaitingApproval => "Awaiting approval",
        Outcome::Integrated => "Integrated",
        Outcome::Shadowed => "Shadowed",
    }
}

pub fn issue_kind(kind: IssueKind) -> &'static str {
    crate::t(issue_kind_en(kind))
}

fn issue_kind_en(kind: IssueKind) -> &'static str {
    match kind {
        IssueKind::Bug => "Bug",
        IssueKind::CiFailure => "CI failure",
        IssueKind::Sonar => "Sonar finding",
        IssueKind::Feature => "Feature",
        IssueKind::Anomaly => "APM anomaly",
        IssueKind::Deprecation => "Deprecation",
    }
}

pub fn verdict(verdict: ReviewVerdict) -> &'static str {
    crate::t(verdict_en(verdict))
}

fn verdict_en(verdict: ReviewVerdict) -> &'static str {
    match verdict {
        ReviewVerdict::Accepted => "Accepted",
        ReviewVerdict::AcceptedWithEdits => "Accepted with edits",
        ReviewVerdict::Rejected => "Rejected",
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use aegis_pr::Locale;

    use crate::web::i18n::translate;

    const STATUSES: [&str; 7] = [
        "queued",
        "running",
        "done",
        "failed",
        "cancelled",
        "finished",
        "interrupted",
    ];
    const OUTCOMES: [Outcome; 8] = [
        Outcome::PrOpened,
        Outcome::StoppedBudget,
        Outcome::StoppedSteps,
        Outcome::StoppedExpertFail,
        Outcome::Diagnosed,
        Outcome::AwaitingApproval,
        Outcome::Integrated,
        Outcome::Shadowed,
    ];
    const KINDS: [IssueKind; 6] = [
        IssueKind::Bug,
        IssueKind::CiFailure,
        IssueKind::Sonar,
        IssueKind::Feature,
        IssueKind::Anomaly,
        IssueKind::Deprecation,
    ];
    const VERDICTS: [ReviewVerdict; 3] = [
        ReviewVerdict::Accepted,
        ReviewVerdict::AcceptedWithEdits,
        ReviewVerdict::Rejected,
    ];

    fn every_label() -> Vec<&'static str> {
        let mut all: Vec<&'static str> = STATUSES.iter().map(|s| status_en(s)).collect();
        all.extend(OUTCOMES.map(outcome_en));
        all.extend(KINDS.map(issue_kind_en));
        all.extend(VERDICTS.map(verdict_en));
        all.push(status_en("no such status"));
        all
    }

    #[test]
    fn every_label_has_a_japanese_and_a_vietnamese_entry() {
        let missing: Vec<String> = every_label()
            .into_iter()
            .flat_map(|en| {
                [Locale::Ja, Locale::Vi]
                    .into_iter()
                    .filter(move |l| translate(*l, en).is_none())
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
    fn a_label_is_words_not_the_code_or_its_debug_name() {
        assert_eq!(outcome(Outcome::PrOpened), "PR opened");
        assert_eq!(status("done"), "Done");
        assert_eq!(issue_kind(IssueKind::CiFailure), "CI failure");
        for en in every_label() {
            assert!(
                en.starts_with(char::is_uppercase) && !en.contains('_'),
                "{en:?} reads as a code"
            );
        }
    }
}
