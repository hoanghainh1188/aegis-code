//! Ledger handle for one issue, used by the issue lifecycle (#16).

use aegis_provider::Usage;

use crate::{
    AnswerChange, AnswerReply, AnswerSummary, AnswerSuspicious, GateRun, InputFlag, IssueId,
    IssueKind, IssueRecord, LedgerError, LedgerEvent, LedgerStore, Outcome, PriceTable, Review,
    TicketMeta, Tier, TokenCounts, ToolCall, Triage,
};

/// Caps on what [`IssueLedger::issue_read`] and [`IssueLedger::answered`]
/// keep (#316): a page shows them, and a model's answer has no length.
pub const MAX_TITLE_CHARS: usize = 300;
pub const MAX_TEXT_CHARS: usize = 2_000;
pub const MAX_NOTE_CHARS: usize = 500;
pub const MAX_CHANGES: usize = 50;

/// `text` cut to `max` characters, the last one `…` when cut.
fn capped(text: &str, max: usize) -> String {
    if text.chars().count() <= max {
        return text.to_owned();
    }
    let mut out: String = text.chars().take(max - 1).collect();
    out.push('…');
    out
}

/// Prices each model call, appends every event to the store before
/// updating the in-memory record, and saves the summary record when the
/// issue finishes or is reviewed.
#[derive(Debug)]
pub struct IssueLedger<'a, S> {
    store: &'a S,
    prices: &'a PriceTable,
    regional: bool,
    record: IssueRecord,
}

impl<'a, S: LedgerStore> IssueLedger<'a, S> {
    /// Opens the ledger of `issue`, replaying events already stored (after a
    /// restart, the cost of the interrupted run is kept). `regional` is true
    /// on the Bedrock configuration and adds the regional surcharge.
    pub async fn open(
        store: &'a S,
        prices: &'a PriceTable,
        regional: bool,
        issue: IssueId,
    ) -> Result<Self, LedgerError> {
        let events = store.events(&issue).await?;
        Ok(Self {
            store,
            prices,
            regional,
            record: IssueRecord::from_events(issue, &events),
        })
    }

    pub fn record(&self) -> &IssueRecord {
        &self.record
    }

    pub async fn classified(&mut self, kind: IssueKind) -> Result<(), LedgerError> {
        self.push(LedgerEvent::Classified { kind }).await
    }

    /// Light's triage of the ticket (#497).
    pub async fn triaged(&mut self, triage: Triage) -> Result<(), LedgerError> {
        self.push(LedgerEvent::Triaged { triage }).await
    }

    /// Records one model call from its `usage` and returns its cost in $.
    ///
    /// A model missing from the price table is an error and nothing is
    /// recorded, so callers should check every configured model with
    /// [`PriceTable::price`] at startup.
    pub async fn model_call(
        &mut self,
        tier: Tier,
        model: &str,
        usage: &Usage,
    ) -> Result<f64, LedgerError> {
        let tokens = TokenCounts::from_usage(usage);
        let cost_usd = self.prices.cost(model, &tokens, self.regional)?;
        self.push(LedgerEvent::ModelCall {
            tier,
            model: model.to_owned(),
            tokens,
            cost_usd,
        })
        .await?;
        Ok(cost_usd)
    }

    /// The tools of the model call just recorded; nothing for none.
    pub async fn tool_calls(
        &mut self,
        tier: Tier,
        calls: Vec<ToolCall>,
    ) -> Result<(), LedgerError> {
        if calls.is_empty() {
            return Ok(());
        }
        self.push(LedgerEvent::ToolCalls { tier, calls }).await
    }

    /// The router's reminder to run a test, after `calls` Core/Expert calls
    /// (#144).
    pub async fn test_reminded(&mut self, tier: Tier, calls: u32) -> Result<(), LedgerError> {
        self.push(LedgerEvent::TestReminded { tier, calls }).await
    }

    /// The platform's code-graph check of the patch before the first gate
    /// run (#203).
    pub async fn impact_checked(
        &mut self,
        files: Vec<String>,
        error: Option<String>,
    ) -> Result<(), LedgerError> {
        self.push(LedgerEvent::ImpactChecked { files, error }).await
    }

    /// The router's move from Core to Expert, after `calls` Core/Expert
    /// calls, for `reason`.
    pub async fn escalated(
        &mut self,
        reason: impl Into<String>,
        calls: u32,
    ) -> Result<(), LedgerError> {
        self.push(LedgerEvent::Escalated {
            reason: reason.into(),
            calls,
        })
        .await
    }

    /// Secret values hidden from the model; nothing is recorded for zero.
    pub async fn secrets_redacted(&mut self, count: u32) -> Result<(), LedgerError> {
        if count == 0 {
            return Ok(());
        }
        self.push(LedgerEvent::SecretsRedacted { count }).await
    }

    /// The deprecation warnings a batch took (#705), by key.
    pub async fn deprecations_taken(&mut self, keys: Vec<String>) -> Result<(), LedgerError> {
        self.push(LedgerEvent::DeprecationsTaken { keys }).await
    }

    /// The diagnosis lane's report (#451): its category, items kept and
    /// dropped.
    pub async fn diagnosed(
        &mut self,
        category: crate::TriageCategory,
        kept: u32,
        dropped: u32,
    ) -> Result<(), LedgerError> {
        self.push(LedgerEvent::Diagnosed {
            category,
            kept,
            dropped,
        })
        .await
    }

    /// What the check of an answer's sources found (#508).
    pub async fn sources_checked(
        &mut self,
        cited: u32,
        wrong: u32,
        held: bool,
    ) -> Result<(), LedgerError> {
        self.push(LedgerEvent::SourcesChecked { cited, wrong, held })
            .await
    }

    /// Secrets kept from leaving the platform at `place` (#509); nothing
    /// is recorded for zero.
    pub async fn secrets_blocked(&mut self, place: &str, count: u32) -> Result<(), LedgerError> {
        if count == 0 {
            return Ok(());
        }
        self.push(LedgerEvent::SecretsBlocked {
            place: place.to_owned(),
            count,
        })
        .await
    }

    /// The issue the job works on (#316): `title` already redacted, as the
    /// model sees it, cut to [`MAX_TITLE_CHARS`].
    pub async fn issue_read(&mut self, title: &str, url: &str) -> Result<(), LedgerError> {
        self.push(LedgerEvent::IssueRead {
            title: capped(title, MAX_TITLE_CHARS),
            url: capped(url, MAX_TEXT_CHARS),
        })
        .await
    }

    /// Records that a feature sub-job's merge conflict on the integration
    /// branch was resolved by the agent (#701).
    pub async fn conflict_resolved(
        &mut self,
        sub_job: impl Into<String>,
        files: Vec<String>,
    ) -> Result<(), LedgerError> {
        self.push(LedgerEvent::ConflictResolved {
            sub_job: sub_job.into(),
            files,
        })
        .await
    }

    /// Records an upgrade job's pre-pass (#753): the recipe, its version
    /// and the files it changed.
    pub async fn pre_pass_ran(
        &mut self,
        recipe: &str,
        version: &str,
        files: Vec<String>,
    ) -> Result<(), LedgerError> {
        self.push(LedgerEvent::PrePassRan {
            recipe: capped(recipe, MAX_TITLE_CHARS),
            version: capped(version, MAX_TITLE_CHARS),
            files,
        })
        .await
    }

    /// What a shadow job (#699) keeps to open its PR later.
    pub async fn shadow_kept(&mut self, kept: crate::ShadowKept) -> Result<(), LedgerError> {
        self.push(LedgerEvent::ShadowKept(kept)).await
    }

    /// Records intake metadata dimensions for bias tracking (#511); no-op
    /// when every field is empty.
    pub async fn ticket_meta(&mut self, meta: TicketMeta) -> Result<(), LedgerError> {
        if meta.is_empty() {
            return Ok(());
        }
        self.push(LedgerEvent::TicketMeta(meta)).await
    }

    /// The agent's final answer (#316), its text already redacted, each
    /// field cut to its cap.
    pub async fn answered(&mut self, answer: AnswerSummary) -> Result<(), LedgerError> {
        let text = |t: &str| capped(t, MAX_TEXT_CHARS);
        let note = |t: &str| capped(t, MAX_NOTE_CHARS);
        let answer = AnswerSummary {
            fixed: answer.fixed,
            cause: text(&answer.cause),
            changes: answer
                .changes
                .iter()
                .take(MAX_CHANGES)
                .map(|c| AnswerChange {
                    location: note(&c.location),
                    note: note(&c.note),
                })
                .collect(),
            repro_test: answer.repro_test.as_deref().map(note),
            repro_files: answer
                .repro_files
                .iter()
                .take(MAX_CHANGES)
                .map(|f| note(f))
                .collect(),
            stop_reason: answer.stop_reason.as_deref().map(text),
            review_replies: answer
                .review_replies
                .iter()
                .take(MAX_CHANGES)
                .map(|r| AnswerReply {
                    note: r.note,
                    done: r.done,
                    reply: note(&r.reply),
                })
                .collect(),
            suspicious_input: answer
                .suspicious_input
                .iter()
                .take(MAX_CHANGES)
                .map(|s| AnswerSuspicious {
                    location: note(&s.location),
                    request: note(&s.request),
                })
                .collect(),
        };
        self.push(LedgerEvent::Answered(answer)).await
    }

    /// Embedded instructions found in what the job read (#444), each text
    /// cut to its cap, at most [`MAX_CHANGES`].
    pub async fn input_flagged(&mut self, flags: &[InputFlag]) -> Result<(), LedgerError> {
        for flag in flags.iter().take(MAX_CHANGES) {
            let flag = InputFlag {
                source: capped(&flag.source, MAX_TITLE_CHARS),
                location: capped(&flag.location, MAX_TITLE_CHARS),
                rule: capped(&flag.rule, MAX_TITLE_CHARS),
                excerpt: capped(&flag.excerpt, MAX_NOTE_CHARS),
            };
            self.push(LedgerEvent::InputFlagged(flag)).await?;
        }
        Ok(())
    }

    pub async fn hidden_tests(&mut self, passed: bool, duration_s: f64) -> Result<(), LedgerError> {
        self.push(LedgerEvent::HiddenTests { passed, duration_s })
            .await
    }

    pub async fn gate_run(&mut self, run: GateRun) -> Result<(), LedgerError> {
        self.push(LedgerEvent::GateRun(run)).await
    }

    /// Adds the cost-bearing events of a run done for this issue under
    /// another id (a Sonar group's session, #17): model calls and their
    /// tools, the router's reminders and escalations, gate runs and
    /// redactions. Prices stay as they were recorded.
    pub async fn absorb(&mut self, events: &[LedgerEvent]) -> Result<(), LedgerError> {
        for event in events {
            if matches!(
                event,
                LedgerEvent::ModelCall { .. }
                    | LedgerEvent::ToolCalls { .. }
                    | LedgerEvent::TestReminded { .. }
                    | LedgerEvent::ImpactChecked { .. }
                    | LedgerEvent::Escalated { .. }
                    | LedgerEvent::GateRun(_)
                    | LedgerEvent::SecretsRedacted { .. }
            ) {
                self.push(event.clone()).await?;
            }
        }
        Ok(())
    }

    /// The first outcome is final. Calling again (for example to retry
    /// after `save_record` failed) only saves the record.
    pub async fn finished(
        &mut self,
        outcome: Outcome,
        wall_time_s: f64,
    ) -> Result<(), LedgerError> {
        // A run ends once; a plan waiting for approval ends again when it
        // is revised (#677).
        if matches!(self.record.outcome, None | Some(Outcome::AwaitingApproval)) {
            self.push(LedgerEvent::Finished {
                outcome,
                wall_time_s,
            })
            .await?;
        }
        self.store.save_record(&self.record).await
    }

    pub async fn reviewed(&mut self, review: Review) -> Result<(), LedgerError> {
        self.push(LedgerEvent::Reviewed(review)).await?;
        self.store.save_record(&self.record).await
    }

    async fn push(&mut self, event: LedgerEvent) -> Result<(), LedgerError> {
        self.store.append(&self.record.issue_id, &event).await?;
        let placeholder = IssueRecord::new(self.record.issue_id.clone());
        let record = std::mem::replace(&mut self.record, placeholder);
        self.record = record.apply(&event);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use aegis_provider::CacheCreation;

    use super::*;
    use crate::{MemoryLedger, ReviewVerdict};

    const PRICES: &str = include_str!("../../../config/pricing.toml");

    fn issue() -> IssueId {
        IssueId::parse("GH-9").unwrap()
    }

    fn usage(input: u64, output: u64, write_5m: u64, read: u64) -> Usage {
        Usage {
            input_tokens: input,
            output_tokens: output,
            cache_creation_input_tokens: write_5m,
            cache_read_input_tokens: read,
            cache_creation: CacheCreation {
                ephemeral_5m_input_tokens: write_5m,
                ephemeral_1h_input_tokens: 0,
            },
        }
    }

    fn assert_usd(actual: f64, expected: f64) {
        assert!(
            (actual - expected).abs() < 1e-12,
            "expected ${expected}, got ${actual}"
        );
    }

    // Hand-computed issue on the Claude API configuration:
    //   Light (Haiku):  2 000 in, 200 out
    //                   0.1·2 000/1e6 + 0.5·200/1e6                      = 0.0003
    //   Core #1 (Sonnet): 30 000 in, 1 000 out, 20 000 written (5m)
    //                   2·(20 000·1.25 + 30 000)/1e6 + 10·1 000/1e6      = 0.12
    //   Core #2 (Sonnet): 2 000 in, 500 out, 50 000 read
    //                   2·(50 000·0.05 + 2 000)/1e6 + 10·500/1e6          = 0.014
    //   total                                                             = 0.1343
    #[tokio::test]
    async fn prices_a_whole_issue_and_saves_the_record() {
        let store = MemoryLedger::new();
        let prices = PriceTable::from_toml(PRICES).unwrap();
        let mut ledger = IssueLedger::open(&store, &prices, false, issue())
            .await
            .unwrap();

        ledger.classified(IssueKind::Bug).await.unwrap();
        let light = ledger
            .model_call(Tier::Light, "claude-haiku-5-5", &usage(2_000, 200, 0, 0))
            .await
            .unwrap();
        let core1 = ledger
            .model_call(
                Tier::Core,
                "claude-sonnet-5-5",
                &usage(30_000, 1_000, 20_000, 0),
            )
            .await
            .unwrap();
        ledger
            .gate_run(GateRun {
                passed: false,
                failed_step: Some("test".into()),
                duration_s: 100.0,
                sidecar_s: None,
            })
            .await
            .unwrap();
        let core2 = ledger
            .model_call(
                Tier::Core,
                "claude-sonnet-5-5",
                &usage(2_000, 500, 0, 50_000),
            )
            .await
            .unwrap();
        ledger
            .gate_run(GateRun {
                passed: true,
                failed_step: None,
                duration_s: 95.0,
                sidecar_s: None,
            })
            .await
            .unwrap();
        assert_eq!(
            store.record(&issue()),
            None,
            "record saved only when finished"
        );
        ledger.finished(Outcome::PrOpened, 420.0).await.unwrap();

        assert_usd(light, 0.0003);
        assert_usd(core1, 0.12);
        assert_usd(core2, 0.014);
        let saved = store.record(&issue()).unwrap();
        assert_eq!(&saved, ledger.record());
        assert_usd(saved.cost_usd, 0.1343);
        assert_eq!(saved.model_calls, 2);
        assert_eq!(saved.tiers_used, vec![Tier::Light, Tier::Core]);
        assert_eq!(saved.tokens["claude-sonnet-5-5"].cache_write_5m, 20_000);
        assert_eq!(saved.tokens["claude-sonnet-5-5"].cache_read, 50_000);
        assert_eq!(saved.gate_runs.len(), 2);
        assert_eq!(saved.outcome, Some(Outcome::PrOpened));
        assert_eq!(store.events(&issue()).await.unwrap().len(), 7);
    }

    #[tokio::test]
    async fn tool_calls_are_logged_but_leave_the_record_alone() {
        let store = MemoryLedger::new();
        let prices = PriceTable::from_toml(PRICES).unwrap();
        let mut ledger = IssueLedger::open(&store, &prices, false, issue())
            .await
            .unwrap();
        ledger
            .model_call(Tier::Core, "claude-sonnet-5-5", &usage(1_000, 10, 0, 0))
            .await
            .unwrap();
        let before = ledger.record().clone();
        let open = ToolCall {
            name: "open".into(),
            is_error: false,
            target: Some("scrapy/http/request.py:120".into()),
        };
        ledger.tool_calls(Tier::Core, vec![]).await.unwrap();
        ledger
            .tool_calls(Tier::Core, vec![open.clone()])
            .await
            .unwrap();

        assert_eq!(ledger.record(), &before);
        let events = store.events(&issue()).await.unwrap();
        assert_eq!(events.len(), 2, "no event for a call without tools");
        assert_eq!(
            events[1],
            LedgerEvent::ToolCalls {
                tier: Tier::Core,
                calls: vec![open],
            }
        );
        let json = serde_json::to_string(&events[1]).unwrap();
        assert!(
            json.starts_with(r#"{"event":"tool_calls","tier":"core","calls":[{"name":"open""#),
            "{json}"
        );
        let untargeted: LedgerEvent = serde_json::from_str(
            r#"{"event":"tool_calls","tier":"expert","calls":[{"name":"scroll_down","is_error":false}]}"#,
        )
        .unwrap();
        assert!(matches!(
            untargeted,
            LedgerEvent::ToolCalls { calls, .. } if calls[0].target.is_none()
        ));
    }

    /// #316: what the job works on and what the agent answered, kept on
    /// the record and capped, so a page can show them.
    #[tokio::test]
    async fn the_issue_and_the_last_answer_are_kept_capped() {
        let store = MemoryLedger::new();
        let prices = PriceTable::from_toml(PRICES).unwrap();
        let mut ledger = IssueLedger::open(&store, &prices, false, issue())
            .await
            .unwrap();
        let title = "é".repeat(MAX_TITLE_CHARS + 10);
        ledger
            .issue_read(&title, "https://github.com/x/y/issues/9")
            .await
            .unwrap();
        let change = |i: usize| AnswerChange {
            location: format!("src/lib.rs:{i}"),
            note: "n".repeat(MAX_NOTE_CHARS + 1),
        };
        let first = AnswerSummary {
            fixed: false,
            cause: "first try".into(),
            changes: vec![],
            repro_test: None,
            repro_files: vec![],
            stop_reason: Some("gave up".into()),
            review_replies: vec![],
            suspicious_input: vec![],
        };
        ledger.answered(first).await.unwrap();
        let last = AnswerSummary {
            fixed: true,
            cause: "c".repeat(MAX_TEXT_CHARS + 5),
            changes: (0..MAX_CHANGES + 3).map(change).collect(),
            repro_test: Some("fourth_item_is_refused".into()),
            repro_files: vec!["tests/fourth.rs".into()],
            stop_reason: None,
            review_replies: vec![AnswerReply {
                note: 1,
                done: true,
                reply: "done".into(),
            }],
            suspicious_input: vec![],
        };
        ledger.answered(last).await.unwrap();

        let record = ledger.record();
        let kept = record.issue_title.as_deref().unwrap();
        assert_eq!(kept.chars().count(), MAX_TITLE_CHARS);
        assert!(kept.ends_with('…'));
        assert_eq!(
            record.issue_url.as_deref(),
            Some("https://github.com/x/y/issues/9")
        );
        let answer = record.answer.as_ref().unwrap();
        assert!(answer.fixed, "the last answer is the one kept");
        assert_eq!(answer.cause.chars().count(), MAX_TEXT_CHARS);
        assert_eq!(answer.changes.len(), MAX_CHANGES);
        assert_eq!(answer.changes[0].note.chars().count(), MAX_NOTE_CHARS);
        assert_eq!(answer.review_replies.len(), 1);
        // What is stored is what the record shows: the same capped event.
        let replayed = IssueRecord::from_events(issue(), &store.events(&issue()).await.unwrap());
        assert_eq!(&replayed, record);
    }

    /// #746: the files of each answer's reproduction test are on its
    /// event, capped, so a gate that refused an earlier answer's test can
    /// be read back; an answer from before the field still reads.
    #[tokio::test]
    async fn each_answer_keeps_the_files_of_its_reproduction_test() {
        let store = MemoryLedger::new();
        let prices = PriceTable::from_toml(PRICES).unwrap();
        let mut ledger = IssueLedger::open(&store, &prices, false, issue())
            .await
            .unwrap();
        let answer = |files: Vec<String>| AnswerSummary {
            fixed: true,
            cause: "c".into(),
            changes: vec![],
            repro_test: Some("CKV_AWS_293".into()),
            repro_files: files,
            stop_reason: None,
            review_replies: vec![],
            suspicious_input: vec![],
        };
        ledger
            .answered(answer(vec!["database.tf".into()]))
            .await
            .unwrap();
        let many = (0..MAX_CHANGES + 2)
            .map(|i| format!("{}{i}", "d/".repeat(MAX_NOTE_CHARS)))
            .collect();
        ledger.answered(answer(many)).await.unwrap();
        ledger.answered(answer(vec![])).await.unwrap();

        let files: Vec<Vec<String>> = store
            .events(&issue())
            .await
            .unwrap()
            .into_iter()
            .filter_map(|e| match e {
                LedgerEvent::Answered(a) => Some(a.repro_files),
                _ => None,
            })
            .collect();
        assert_eq!(files[0], ["database.tf"], "the refused try's files");
        assert_eq!(files[1].len(), MAX_CHANGES);
        assert_eq!(files[1][0].chars().count(), MAX_NOTE_CHARS);
        assert!(files[2].is_empty());

        let old: AnswerSummary =
            serde_json::from_str(r#"{"fixed": true, "repro_test": "t"}"#).unwrap();
        assert!(old.repro_files.is_empty());
        let empty = serde_json::to_value(answer(vec![])).unwrap();
        assert!(empty.get("repro_files").is_none(), "{empty}");
    }

    #[tokio::test]
    async fn router_events_are_logged_but_leave_the_record_alone() {
        let store = MemoryLedger::new();
        let prices = PriceTable::from_toml(PRICES).unwrap();
        let mut ledger = IssueLedger::open(&store, &prices, false, issue())
            .await
            .unwrap();
        ledger
            .model_call(Tier::Core, "claude-sonnet-5-5", &usage(1_000, 10, 0, 0))
            .await
            .unwrap();
        let before = ledger.record().clone();
        ledger.test_reminded(Tier::Core, 8).await.unwrap();
        ledger
            .escalated("no patch after 15 calls", 15)
            .await
            .unwrap();

        assert_eq!(ledger.record(), &before);
        let events = store.events(&issue()).await.unwrap();
        assert_eq!(
            events[1..],
            [
                LedgerEvent::TestReminded {
                    tier: Tier::Core,
                    calls: 8,
                },
                LedgerEvent::Escalated {
                    reason: "no patch after 15 calls".into(),
                    calls: 15,
                },
            ]
        );
        let json: Vec<_> = events[1..]
            .iter()
            .map(|e| serde_json::to_string(e).unwrap())
            .collect();
        assert_eq!(
            json,
            [
                r#"{"event":"test_reminded","tier":"core","calls":8}"#,
                r#"{"event":"escalated","reason":"no patch after 15 calls","calls":15}"#,
            ]
        );
    }

    #[tokio::test]
    async fn reopening_keeps_cost_of_the_interrupted_run() {
        let store = MemoryLedger::new();
        let prices = PriceTable::from_toml(PRICES).unwrap();
        {
            let mut ledger = IssueLedger::open(&store, &prices, false, issue())
                .await
                .unwrap();
            ledger
                .model_call(Tier::Core, "claude-sonnet-5-5", &usage(1_000_000, 0, 0, 0))
                .await
                .unwrap();
            // Process dies here: no `finished`.
        }
        let mut ledger = IssueLedger::open(&store, &prices, false, issue())
            .await
            .unwrap();
        assert_usd(ledger.record().cost_usd, 2.0);
        assert_eq!(ledger.record().outcome, None);

        ledger
            .model_call(Tier::Core, "claude-sonnet-5-5", &usage(1_000_000, 0, 0, 0))
            .await
            .unwrap();
        assert_usd(ledger.record().cost_usd, 4.0);
        assert_eq!(ledger.record().model_calls, 2);
    }

    // Bedrock: Opus via `jp.` profile, 4·10 000/1e6 = 0.04, +10% = 0.044.
    #[tokio::test]
    async fn regional_configuration_adds_surcharge() {
        let store = MemoryLedger::new();
        let prices = PriceTable::from_toml(PRICES).unwrap();
        let mut ledger = IssueLedger::open(&store, &prices, true, issue())
            .await
            .unwrap();
        let cost = ledger
            .model_call(
                Tier::Core,
                "jp.anthropic.claude-opus-5-5",
                &usage(10_000, 0, 0, 0),
            )
            .await
            .unwrap();
        assert_usd(cost, 0.044);
        assert!(
            ledger
                .record()
                .tokens
                .contains_key("jp.anthropic.claude-opus-5-5")
        );
    }

    #[tokio::test]
    async fn unknown_model_is_not_recorded() {
        let store = MemoryLedger::new();
        let prices = PriceTable::from_toml(PRICES).unwrap();
        let mut ledger = IssueLedger::open(&store, &prices, false, issue())
            .await
            .unwrap();
        let err = ledger
            .model_call(Tier::Core, "gpt-x", &usage(1, 1, 0, 0))
            .await
            .unwrap_err();
        assert!(matches!(err, LedgerError::UnknownModel(_)));
        assert!(store.events(&issue()).await.unwrap().is_empty());
    }

    #[tokio::test]
    async fn absorbs_the_cost_of_a_run_under_another_id() {
        let store = MemoryLedger::new();
        let prices = PriceTable::from_toml(PRICES).unwrap();
        let group = IssueId::parse("GH-9-g1").unwrap();
        let mut sub = IssueLedger::open(&store, &prices, false, group.clone())
            .await
            .unwrap();
        sub.classified(IssueKind::Sonar).await.unwrap();
        sub.model_call(Tier::Core, "claude-sonnet-5-5", &usage(1_000_000, 0, 0, 0))
            .await
            .unwrap();
        sub.test_reminded(Tier::Core, 8).await.unwrap();
        sub.gate_run(GateRun {
            passed: true,
            failed_step: None,
            duration_s: 3.0,
            sidecar_s: None,
        })
        .await
        .unwrap();

        let mut ledger = IssueLedger::open(&store, &prices, false, issue())
            .await
            .unwrap();
        ledger.classified(IssueKind::Sonar).await.unwrap();
        ledger
            .absorb(&store.events(&group).await.unwrap())
            .await
            .unwrap();
        let record = ledger.record();
        assert_usd(record.cost_usd, 2.0);
        assert_eq!(record.model_calls, 1);
        assert_eq!(record.gate_runs.len(), 1);
        assert_eq!(record.kind, Some(IssueKind::Sonar));
        let events = store.events(&issue()).await.unwrap();
        assert_eq!(events.len(), 4);
        assert!(events.contains(&LedgerEvent::TestReminded {
            tier: Tier::Core,
            calls: 8,
        }));
    }

    #[tokio::test]
    async fn finishing_twice_keeps_the_first_outcome() {
        let store = MemoryLedger::new();
        let prices = PriceTable::from_toml(PRICES).unwrap();
        let mut ledger = IssueLedger::open(&store, &prices, false, issue())
            .await
            .unwrap();
        ledger.finished(Outcome::StoppedBudget, 10.0).await.unwrap();
        ledger.finished(Outcome::PrOpened, 20.0).await.unwrap();

        let saved = store.record(&issue()).unwrap();
        assert_eq!(saved.outcome, Some(Outcome::StoppedBudget));
        assert_eq!(saved.wall_time_s, Some(10.0));
        assert_eq!(store.events(&issue()).await.unwrap().len(), 1);
    }

    #[tokio::test]
    async fn review_after_finish_updates_saved_record() {
        let store = MemoryLedger::new();
        let prices = PriceTable::from_toml(PRICES).unwrap();
        let mut ledger = IssueLedger::open(&store, &prices, false, issue())
            .await
            .unwrap();
        ledger.finished(Outcome::PrOpened, 1.0).await.unwrap();

        let mut later = IssueLedger::open(&store, &prices, false, issue())
            .await
            .unwrap();
        let review = Review {
            verdict: ReviewVerdict::Accepted,
            lines_edited: 0,
            review_minutes: 5.0,
            broke_tests: false,
        };
        later.reviewed(review).await.unwrap();

        let saved = store.record(&issue()).unwrap();
        assert_eq!(saved.review, Some(review));
        assert_eq!(saved.outcome, Some(Outcome::PrOpened));
    }
}
