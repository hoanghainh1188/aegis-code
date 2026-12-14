//! The language of what the platform posts (#588): the PR description,
//! the reply to a review round and the diagnosis report. The platform's own
//! words come from a fixed catalog per [`Locale`]; the model is asked to
//! write its parts in the same language, and its text is made inert the
//! same way whatever the language.

use std::fmt;
use std::str::FromStr;

use std::sync::LazyLock;

use serde::{Deserialize, Serialize};

use crate::catalog::{CatalogError, Reader, Template};

/// A language the platform writes in. `en` unless a repo says otherwise.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Locale {
    #[default]
    En,
    Ja,
    Vi,
}

impl Locale {
    pub const ALL: [Locale; 3] = [Locale::En, Locale::Ja, Locale::Vi];

    /// The code stored and configured: `en`, `ja` or `vi`.
    pub fn as_str(self) -> &'static str {
        match self {
            Locale::En => "en",
            Locale::Ja => "ja",
            Locale::Vi => "vi",
        }
    }

    /// The language's name, as the model is told to write in it.
    pub fn language(self) -> &'static str {
        match self {
            Locale::En => "English",
            Locale::Ja => "Japanese",
            Locale::Vi => "Vietnamese",
        }
    }

    /// The platform's own words in this language.
    pub fn strings(self) -> &'static PrStrings {
        PrStrings::for_locale(self)
    }
}

impl fmt::Display for Locale {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// A locale code that is not `en`, `ja` or `vi`.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("unknown locale `{0}`: expected en, ja or vi")]
pub struct UnknownLocale(pub String);

impl FromStr for Locale {
    type Err = UnknownLocale;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s.trim().to_ascii_lowercase().as_str() {
            "en" => Ok(Locale::En),
            "ja" => Ok(Locale::Ja),
            "vi" => Ok(Locale::Vi),
            _ => Err(UnknownLocale(s.to_owned())),
        }
    }
}

/// Every fixed piece of text the platform posts, in one language. The
/// headings and labels are Markdown the platform writes itself; nothing in
/// here comes from the model.
#[derive(Debug)]
#[non_exhaustive]
pub struct PrStrings {
    // PR description.
    pub issue_heading: &'static str,
    pub cause_heading: &'static str,
    pub evidence_label: &'static str,
    pub changes_heading: &'static str,
    pub test_heading: &'static str,
    pub repro_test: &'static str,
    pub repro_passes: &'static str,
    pub none: &'static str,
    pub allowed_tests: &'static str,
    pub allowed_references: &'static str,
    pub updated_references: &'static str,
    pub files: &'static str,
    pub tests: &'static str,
    pub scope_warning: &'static str,
    pub scope_review: &'static str,
    /// An upgrade's changed files no test reaches (#756).
    pub untested_heading: &'static str,
    pub untested_not_loaded: &'static str,
    pub untested_review: &'static str,
    pub untested_none: &'static str,
    pub untested_unknown: &'static str,
    pub flags_warning: &'static str,
    pub flags_review: &'static str,
    pub gate_heading: &'static str,
    pub cost_heading: &'static str,
    pub calls: &'static str,
    pub cut: &'static str,
    pub line: &'static str,
    pub review: &'static str,
    pub comment: &'static str,
    pub not_done: &'static str,
    pub no_answer: &'static str,
    pub changes: &'static str,
    pub findings: &'static str,
    pub steps: &'static str,
    pub questions: &'static str,
    /// An error spike's diagnosis (#706): the commits it may come from.
    pub suspects: &'static str,
    /// The end of an error spike's issue (#706): how to ask for a fix.
    pub spike_fix: &'static str,
    /// The heading of the failing rows `dbt show` gave (#762).
    pub failing_rows: &'static str,
    pub rfc_criteria: &'static str,
    pub rfc_contracts: &'static str,
    pub rfc_dependencies: &'static str,
    pub rfc_sub_jobs: &'static str,
    /// How a person approves the plan, or asks for changes.
    pub rfc_how: &'static str,
    // A feature's sub-job PR (#678).
    pub feature_heading: &'static str,
    // The comment on the issue when its job ends (#589); each follows
    // `**aegis-code** ` or `aegis-code `.
    pub pull_request: &'static str,
    pub merge_request: &'static str,
    pub platform_failed: &'static str,
    pub budget_refused: &'static str,
    pub cancelled: &'static str,
    pub reason: &'static str,
    pub job: &'static str,
    pub stop_pr_opened: &'static str,
    pub stop_budget: &'static str,
    pub stop_steps: &'static str,
    pub stop_expert: &'static str,
    pub stop_diagnosed: &'static str,
    /// A plan waits for a person's approval (#675).
    pub stop_awaiting_approval: &'static str,
    pub stop_integrated: &'static str,
    /// A shadow job (#699) whose gate passed; its ticket is not told, the
    /// text is for completeness.
    pub stop_shadowed: &'static str,
    /// The texts with arguments, filled by the methods of the same name.
    templates: Templates,
}

/// The texts of [`PrStrings`] with arguments, as their catalog names them.
#[derive(Debug)]
struct Templates {
    untested_lines: Template,
    more: Template,
    pushed: Template,
    pushed_nothing: Template,
    review_refused: Template,
    approve_refused: Template,
    revise_refused: Template,
    diagnosis: Template,
    data_contract: Template,
    rfc: Template,
    rfc_after: Template,
    rfc_revision: Template,
    feature_part: Template,
    stacked_on: Template,
    restack_stopped: Template,
    feature_whole: Template,
    feature_conflicts: Template,
    opened: Template,
    opened_with_url: Template,
    looked_into: Template,
    stopped: Template,
    data_contract_kinds: NodeKinds,
}

/// `data_contract`'s node kinds in one language.
#[derive(Debug)]
struct NodeKinds {
    seed: &'static str,
    source: &'static str,
    other: &'static str,
}

impl NodeKinds {
    fn of(&self, kind: &str) -> &'static str {
        match kind {
            "seed" => self.seed,
            "source" => self.source,
            _ => self.other,
        }
    }
}

/// The catalog of `locale`, as the build embeds it.
fn catalog(locale: Locale) -> &'static str {
    match locale {
        Locale::En => include_str!("../i18n/en.toml"),
        Locale::Ja => include_str!("../i18n/ja.toml"),
        Locale::Vi => include_str!("../i18n/vi.toml"),
    }
}

impl PrStrings {
    pub fn for_locale(locale: Locale) -> &'static PrStrings {
        // Read once; the catalogs are embedded, and `locale::tests` reads
        // every one, so a broken one fails the build's tests, not a post.
        static ALL: LazyLock<[PrStrings; 3]> = LazyLock::new(|| {
            Locale::ALL.map(|l| PrStrings::read(l).unwrap_or_else(|e| panic!("{e}")))
        });
        let at = Locale::ALL.iter().position(|l| *l == locale).unwrap_or(0);
        &ALL[at]
    }

    /// The strings of `locale` from its catalog: every key, each once.
    fn read(locale: Locale) -> Result<PrStrings, CatalogError> {
        let r = Reader::new(&format!("aegis-pr/i18n/{locale}.toml"), catalog(locale))?;
        let strings = PrStrings {
            issue_heading: r.text("issue_heading")?,
            cause_heading: r.text("cause_heading")?,
            evidence_label: r.text("evidence_label")?,
            changes_heading: r.text("changes_heading")?,
            test_heading: r.text("test_heading")?,
            repro_test: r.text("repro_test")?,
            repro_passes: r.text("repro_passes")?,
            none: r.text("none")?,
            allowed_tests: r.text("allowed_tests")?,
            allowed_references: r.text("allowed_references")?,
            updated_references: r.text("updated_references")?,
            files: r.text("files")?,
            tests: r.text("tests")?,
            scope_warning: r.text("scope_warning")?,
            scope_review: r.text("scope_review")?,
            untested_heading: r.text("untested_heading")?,
            untested_not_loaded: r.text("untested_not_loaded")?,
            untested_review: r.text("untested_review")?,
            untested_none: r.text("untested_none")?,
            untested_unknown: r.text("untested_unknown")?,
            flags_warning: r.text("flags_warning")?,
            flags_review: r.text("flags_review")?,
            gate_heading: r.text("gate_heading")?,
            cost_heading: r.text("cost_heading")?,
            calls: r.text("calls")?,
            cut: r.text("cut")?,
            line: r.text("line")?,
            review: r.text("review")?,
            comment: r.text("comment")?,
            not_done: r.text("not_done")?,
            no_answer: r.text("no_answer")?,
            changes: r.text("changes")?,
            findings: r.text("findings")?,
            steps: r.text("steps")?,
            questions: r.text("questions")?,
            suspects: r.text("suspects")?,
            spike_fix: r.text("spike_fix")?,
            failing_rows: r.text("failing_rows")?,
            rfc_criteria: r.text("rfc_criteria")?,
            rfc_contracts: r.text("rfc_contracts")?,
            rfc_dependencies: r.text("rfc_dependencies")?,
            rfc_sub_jobs: r.text("rfc_sub_jobs")?,
            rfc_how: r.text("rfc_how")?,
            feature_heading: r.text("feature_heading")?,
            pull_request: r.text("pull_request")?,
            merge_request: r.text("merge_request")?,
            platform_failed: r.text("platform_failed")?,
            budget_refused: r.text("budget_refused")?,
            cancelled: r.text("cancelled")?,
            reason: r.text("reason")?,
            job: r.text("job")?,
            stop_pr_opened: r.text("stop_pr_opened")?,
            stop_budget: r.text("stop_budget")?,
            stop_steps: r.text("stop_steps")?,
            stop_expert: r.text("stop_expert")?,
            stop_diagnosed: r.text("stop_diagnosed")?,
            stop_awaiting_approval: r.text("stop_awaiting_approval")?,
            stop_integrated: r.text("stop_integrated")?,
            stop_shadowed: r.text("stop_shadowed")?,
            templates: Templates {
                untested_lines: r.template("untested_lines", &["lines"])?,
                more: r.template("more", &["n"])?,
                pushed: r.template("pushed", &["commit"])?,
                pushed_nothing: r.template("pushed_nothing", &["reason"])?,
                review_refused: r.template("review_refused", &["why"])?,
                approve_refused: r.template("approve_refused", &["why"])?,
                revise_refused: r.template("revise_refused", &["why"])?,
                diagnosis: r.template("diagnosis", &["category", "confidence"])?,
                data_contract: r.template("data_contract", &["key", "kind", "node"])?,
                rfc: r.template("rfc", &["sub_jobs", "delivery"])?,
                rfc_after: r.template("rfc_after", &["ids"])?,
                rfc_revision: r.template("rfc_revision", &["revision"])?,
                feature_part: r.template("feature_part", &["at", "of", "issue", "title"])?,
                stacked_on: r.template("stacked_on", &["pr"])?,
                restack_stopped: r.template("restack_stopped", &["below", "why"])?,
                feature_whole: r.template("feature_whole", &["parts", "issue"])?,
                feature_conflicts: r.template("feature_conflicts", &["summary"])?,
                opened: r.template("opened", &["request"])?,
                opened_with_url: r.template("opened_with_url", &["request", "url"])?,
                looked_into: r.template("looked_into", &["request"])?,
                stopped: r.template("stopped", &["request", "why"])?,
                data_contract_kinds: NodeKinds {
                    seed: r.text_of("data_contract_kinds", "seed")?,
                    source: r.text_of("data_contract_kinds", "source")?,
                    other: r.text_of("data_contract_kinds", "other")?,
                },
            },
        };
        r.finish()?;
        Ok(strings)
    }

    /// The changed lines, as ranges, none of which ran.
    pub fn untested_lines(&self, lines: &str) -> String {
        self.templates.untested_lines.fill(&[("lines", lines)])
    }

    pub fn more(&self, n: usize) -> String {
        let n = n.to_string();
        self.templates.more.fill(&[("n", &n)])
    }

    // Reply to a review round.
    pub fn pushed(&self, commit: &str) -> String {
        self.templates.pushed.fill(&[("commit", commit)])
    }

    /// The round ended without a commit; the argument is already inert.
    pub fn pushed_nothing(&self, reason: &str) -> String {
        self.templates.pushed_nothing.fill(&[("reason", reason)])
    }

    /// The review is not taken (#589); the argument is already inert.
    pub fn review_refused(&self, why: &str) -> String {
        self.templates.review_refused.fill(&[("why", why)])
    }

    /// A plan's approval is not taken (#675); the argument is already
    /// inert.
    pub fn approve_refused(&self, why: &str) -> String {
        self.templates.approve_refused.fill(&[("why", why)])
    }

    /// A plan's revision is not taken (#677); the argument is already
    /// inert.
    pub fn revise_refused(&self, why: &str) -> String {
        self.templates.revise_refused.fill(&[("why", why)])
    }

    // Diagnosis report.
    pub fn diagnosis(&self, category: &str, confidence: f64) -> String {
        let confidence = format!("{confidence:.2}");
        self.templates
            .diagnosis
            .fill(&[("category", category), ("confidence", &confidence)])
    }

    /// A dbt build that fails on its data (#762): the test's key, what it
    /// tests (`seed`, `source`, `staging model`) and that node's name, all
    /// already inert.
    pub fn data_contract(&self, key: &str, kind: &str, node: &str) -> String {
        let kind = self.templates.data_contract_kinds.of(kind);
        self.templates
            .data_contract
            .fill(&[("key", key), ("kind", kind), ("node", node)])
    }

    // A feature's plan for review (#677).
    /// The heading: the number of sub-jobs and the delivery mode.
    pub fn rfc(&self, sub_jobs: usize, delivery: &str) -> String {
        let sub_jobs = sub_jobs.to_string();
        self.templates
            .rfc
            .fill(&[("sub_jobs", &sub_jobs), ("delivery", delivery)])
    }

    /// Its argument: the ids of the sub-jobs one waits for.
    pub fn rfc_after(&self, ids: &str) -> String {
        self.templates.rfc_after.fill(&[("ids", ids)])
    }

    /// A revised plan: its revision, from 2.
    pub fn rfc_revision(&self, revision: u32) -> String {
        let revision = revision.to_string();
        self.templates.rfc_revision.fill(&[("revision", &revision)])
    }

    /// Its place in the plan, of how many, the ticket's URL, its title.
    pub fn feature_part(&self, at: usize, of: usize, issue: &str, title: &str) -> String {
        let at = at.to_string();
        let of = of.to_string();
        self.templates.feature_part.fill(&[
            ("at", &at),
            ("of", &of),
            ("issue", issue),
            ("title", title),
        ])
    }

    /// The URL of the PR it goes on top of.
    pub fn stacked_on(&self, pr: &str) -> String {
        self.templates.stacked_on.fill(&[("pr", pr)])
    }

    /// A stacked part left as it was (#702): the branch below that
    /// changed, and why it could not be moved onto it.
    pub fn restack_stopped(&self, below: &str, why: &str) -> String {
        self.templates
            .restack_stopped
            .fill(&[("below", below), ("why", why)])
    }

    /// A feature's one PR: how many parts, the ticket's URL.
    pub fn feature_whole(&self, parts: usize, issue: &str) -> String {
        let parts = parts.to_string();
        self.templates
            .feature_whole
            .fill(&[("parts", &parts), ("issue", issue)])
    }

    /// Parts whose merge conflicts on the integration branch were resolved
    /// by the agent (#701), formatted as a comma-separated summary.
    pub fn feature_conflicts(&self, summary: &str) -> String {
        self.templates
            .feature_conflicts
            .fill(&[("summary", summary)])
    }

    /// The request's kind, and its URL when it is a plain one.
    pub fn opened(&self, request: &str, url: Option<&str>) -> String {
        match url {
            Some(url) => self
                .templates
                .opened_with_url
                .fill(&[("request", request), ("url", url)]),
            None => self.templates.opened.fill(&[("request", request)]),
        }
    }

    pub fn looked_into(&self, request: &str) -> String {
        self.templates.looked_into.fill(&[("request", request)])
    }

    /// The request's kind and why it stopped.
    pub fn stopped(&self, request: &str, why: &str) -> String {
        self.templates
            .stopped
            .fill(&[("request", request), ("why", why)])
    }
}

/// Non-ASCII letters only Vietnamese uses; tests check English and
/// Japanese output has none.
#[cfg(test)]
pub(crate) fn has_vietnamese(text: &str) -> bool {
    text.chars().any(|c| {
        "ăâđêôơưàáạảãầấậẩẫằắặẳẵèéẹẻẽềếệểễìíịỉĩòóọỏõồốộổỗờớợởỡùúụủũừứựửữỳýỵỷỹ"
            .contains(c.to_lowercase().next().unwrap_or(c))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn codes_round_trip_and_default_to_english() {
        assert_eq!(Locale::default(), Locale::En);
        for l in Locale::ALL {
            assert_eq!(l.as_str().parse::<Locale>(), Ok(l));
            let json = serde_json::to_string(&l).unwrap();
            assert_eq!(json, format!("\"{}\"", l.as_str()));
            assert_eq!(serde_json::from_str::<Locale>(&json).unwrap(), l);
        }
        assert_eq!(" JA ".parse::<Locale>(), Ok(Locale::Ja));
        assert!("fr".parse::<Locale>().is_err());
    }

    #[test]
    fn every_catalog_has_every_key_once_with_its_placeholders() {
        for l in Locale::ALL {
            if let Err(e) = PrStrings::read(l) {
                panic!("{e}");
            }
        }
    }

    #[test]
    fn only_the_vietnamese_catalog_is_vietnamese() {
        for l in [Locale::En, Locale::Ja] {
            let s = l.strings();
            let all = format!(
                "{s:?}{}{}{}{}{}{}{}{}{}{}{}{}{}{}{}{}{}{}",
                s.feature_part(1, 2, "https://x", "t"),
                s.stacked_on("https://x"),
                s.restack_stopped("agent/a", "x"),
                s.feature_whole(2, "https://x"),
                s.feature_conflicts("api (src/lib.rs)"),
                s.rfc(2, "stacked_prs"),
                s.rfc_after("a"),
                s.rfc_revision(2),
                s.more(2),
                s.pushed("abc"),
                s.pushed_nothing("x"),
                s.review_refused("x"),
                s.approve_refused("x"),
                s.revise_refused("x"),
                s.opened("pull request", Some("https://x")),
                s.looked_into("pull request"),
                s.stopped("pull request", "x"),
                s.diagnosis("x", 0.5)
            );
            assert!(!has_vietnamese(&all), "{l}: {all}");
        }
        assert!(has_vietnamese(Locale::Vi.strings().cause_heading));
    }
}
