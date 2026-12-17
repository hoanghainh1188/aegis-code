//! The Core/Expert loop: model turns, the final answer checked, gate runs
//! between attempts, escalation or stop.

use aegis_router::{BudgetLimits, EscalationRules};

use super::*;

/// The ledger's view of the tools of `turn` (#129).
pub(crate) fn tool_calls(turn: &TurnRecord) -> Vec<ToolCall> {
    turn.tool_calls
        .iter()
        .map(|c| ToolCall {
            name: c.name.clone(),
            is_error: c.is_error,
            target: c.target.clone(),
        })
        .collect()
}

pub(crate) fn model_spec(cfg: &RunConfig, tier: Tier) -> ModelSpec {
    let model = cfg.models.for_tier(tier);
    ModelSpec {
        id: model.id.clone(),
        effort: model.effort,
        max_tokens: cfg.run.max_tokens,
        context_window: cfg.run.context_window,
    }
}

/// Text of the model's last reply, only when the last message is the
/// model's: never the issue or a gate summary.
pub(crate) fn last_reply(session: &Session) -> String {
    session
        .messages()
        .last()
        .filter(|m| m.role == Role::Assistant)
        .map(|m| {
            m.content
                .iter()
                .filter_map(|b| match b {
                    ContentBlock::Text { text, .. } => Some(text.as_str()),
                    _ => None,
                })
                .collect()
        })
        .unwrap_or_default()
}

pub(super) fn count(n: usize) -> u32 {
    u32::try_from(n).unwrap_or(u32::MAX)
}

/// Values the ACI server hid in the tool results of `messages`.
pub(crate) fn hidden_in_tool_results(messages: &[Message]) -> u32 {
    let n = messages
        .iter()
        .flat_map(|m| &m.content)
        .filter_map(|b| match b {
            ContentBlock::ToolResult { content, .. } => {
                Some(content.matches(REDACTED_MARKER).count())
            }
            _ => None,
        })
        .sum();
    count(n)
}

/// Model calls the agent needs at least to act on the code graph's note
/// before the gate: read a file, edit it, answer again, with one to spare.
pub(super) const IMPACT_CALLS: u32 = 4;

/// The job [`drive`] works on: the repo's profiles, the issue, the tree
/// the gate runs on, what to do with a patch that passes, and what the
/// patch may change in the dependencies (#500).
pub(super) struct DriveContext<'a, E> {
    pub(super) profiles: &'a RepoProfiles,
    pub(super) issue: &'a IssueInput,
    /// The job's workspace, reached through it only (#663).
    pub(super) env: &'a E,
    /// The commit the patch is checked against.
    pub(super) base: &'a str,
    pub(super) finish: &'a Finish,
    pub(super) policy: &'a GatePolicy,
    /// Where the job's checkpoints go (#662); `None`: none are kept.
    pub(super) saving: Option<checkpoint::Saving<'a>>,
}

/// Each model call of a loop, as it ends: recorded in the ledger, then
/// the job's checkpoint written (#662), so a crash loses at most the call
/// in flight.
struct Progress<'p, 'l, 's, S, E> {
    ledger: &'l mut IssueLedger<'s, S>,
    store: &'p S,
    env: &'p E,
    saving: Option<checkpoint::Saving<'p>>,
    tier: Tier,
    /// The router as the loop started, and the calls before it.
    router: Router,
    prior_calls: u32,
    /// The loop's state but for the session and the router, as it started.
    base: checkpoint::DriveState,
    dearest_call_usd: f64,
    /// The first ledger write that failed: the job stops on it after the
    /// loop, as it did when the calls were written after it.
    error: Option<LifecycleError>,
}

impl<S, E> aegis_orchestrator::TurnObserver for Progress<'_, '_, '_, S, E>
where
    S: LedgerStore + Send + Sync,
    E: ExecutionEnv,
{
    async fn turn_done(&mut self, session: &Session, turns: &[TurnRecord]) {
        let Some(turn) = turns.last() else { return };
        if self.error.is_some() {
            return;
        }
        let recorded = async {
            let cost = self
                .ledger
                .model_call(self.tier, &turn.model, &turn.usage)
                .await?;
            self.dearest_call_usd = self.dearest_call_usd.max(cost);
            self.ledger.tool_calls(self.tier, tool_calls(turn)).await?;
            Ok::<_, LifecycleError>(())
        }
        .await;
        if let Err(e) = recorded {
            self.error = Some(e);
            return;
        }
        let Some(saving) = self.saving else { return };
        let (router, decision) = fold_tools(self.router, self.prior_calls, turns);
        let pending_escalation = match decision {
            Decision::Escalate(reason) if router.tier() != self.router.tier() => {
                Some(reason.to_string())
            }
            _ => None,
        };
        let state = checkpoint::DriveState {
            session: session.clone(),
            router: router.state(),
            dearest_call_usd: self.dearest_call_usd,
            first_expert_call: self.base.first_expert_call || pending_escalation.is_some(),
            pending_escalation,
            ..self.base.clone()
        };
        let turn_no = self.ledger.record().model_calls;
        checkpoint::save(self.store, self.env, saving, turn_no, &state).await;
    }
}

/// How [`drive`] starts: the session, an answer to check before any agent
/// turn (a CVE job's upgrade, #501), and the checkpoint a resumed job goes
/// on from (#662).
pub(super) struct DriveStart {
    pub(super) session: Session,
    pub(super) prepared: Option<FinalAnswer>,
    pub(super) resume: Option<checkpoint::DriveState>,
}

/// Where a step of the loop leads.
enum Next<T> {
    /// On to the next step with what this one made.
    Go(T),
    /// Ask the model again: the session holds what it must read first.
    Again,
    /// The job ends here.
    End(Box<Ending>),
}

/// What the loop carries from one model turn to the next: what a
/// checkpoint keeps (#662), the session included.
#[derive(Debug, Clone)]
struct LoopState {
    session: Session,
    router: Router,
    answer_retries: u32,
    dearest_call_usd: f64,
    /// The next call is Expert's first: its cache is cold, it costs more.
    first_expert_call: bool,
    impact_checks: usize,
    known_functions: BTreeSet<String>,
}

impl LoopState {
    fn new(rules: EscalationRules, session: Session) -> Self {
        Self {
            session,
            router: Router::new(rules),
            answer_retries: 0,
            dearest_call_usd: 0.0,
            first_expert_call: false,
            impact_checks: 0,
            known_functions: BTreeSet::new(),
        }
    }

    /// Where a checkpoint left the loop, and whether the model had given
    /// its answer then: it is read again instead of asked for.
    fn resumed(rules: EscalationRules, state: checkpoint::DriveState) -> (Self, bool) {
        let reread = state
            .session
            .messages()
            .last()
            .is_some_and(|m| m.role == Role::Assistant);
        let loop_state = Self {
            session: state.session,
            router: Router::resumed(rules, state.router),
            answer_retries: state.answer_retries,
            dearest_call_usd: state.dearest_call_usd,
            first_expert_call: state.first_expert_call,
            impact_checks: state.impact_checks,
            known_functions: state.known_functions,
        };
        (loop_state, reread)
    }

    /// The checkpoint of this state with `session`.
    fn saved(&self, session: Session) -> checkpoint::DriveState {
        checkpoint::DriveState {
            session,
            router: self.router.state(),
            answer_retries: self.answer_retries,
            dearest_call_usd: self.dearest_call_usd,
            first_expert_call: self.first_expert_call,
            impact_checks: self.impact_checks,
            known_functions: self.known_functions.clone(),
            pending_escalation: None,
        }
    }

    fn update_session(&mut self, add: impl FnOnce(Session) -> Session) {
        let session = std::mem::take(&mut self.session);
        self.session = add(session);
    }

    /// The loop stopped to escalate after `calls` calls. On Core this is
    /// not an edit rule, which `fold_tools` already applied: Core used its
    /// calls without a patch, and the router's decision is returned.
    /// Either way Expert's next call is its first.
    fn escalate(&mut self, calls: u32) -> Option<Decision> {
        let decision = (self.router.tier() == Tier::Core).then(|| {
            let (next, decision) = self.router.observe(Signal::ModelCalls { calls });
            self.router = next;
            decision
        });
        self.first_expert_call = true;
        decision
    }

    /// The router's verdict on a failed gate run: the repro step first,
    /// when it ran, then the failure itself.
    fn gate_failed(&mut self, report: &GateReport) -> Decision {
        // Only a repro step that ran tells whether the patch fixed the
        // issue; one skipped after an earlier failure says nothing.
        let repro_ran = report
            .step(StepName::ReproTest)
            .map(|s| &s.status)
            .filter(|s| matches!(s, StepStatus::Passed | StepStatus::Failed));
        let (next, decision) = match repro_ran {
            Some(status) => self.router.observe(Signal::PatchTested {
                repro_passes: *status == StepStatus::Passed,
            }),
            None => (self.router, Decision::Continue),
        };
        let (next, decision) = match decision {
            Decision::Continue => next.observe(Signal::GateFailed),
            other => (next, other),
        };
        self.router = next;
        if matches!(decision, Decision::Escalate(_)) {
            self.first_expert_call = true;
        }
        decision
    }
}

/// How a loop the job's checks stopped ends: cancelled, over budget, or
/// for the loop's own `reason` when no check stopped it. `Ok` with the
/// halt the loop acts on and goes on from.
fn stopped(halt: Option<Halt>, reason: String) -> Result<Halt, Box<Ending>> {
    let ending = match halt {
        Some(Halt::Cancelled) => Ending::stop(Outcome::StoppedSteps, "cancelled"),
        Some(Halt::Budget(stop)) => Ending::stop(stop.outcome(), stop.to_string()),
        Some(halt) => return Ok(halt),
        None => Ending::stop(Outcome::StoppedSteps, reason),
    };
    Err(Box::new(ending))
}

/// Whether the budget left can pay for acting on the code graph's note:
/// [`IMPACT_CALLS`] calls, each at the dearest call's price.
fn impact_room(calls_left: u32, usd_left: f64, dearest_call_usd: f64) -> bool {
    calls_left >= IMPACT_CALLS && usd_left >= dearest_call_usd * f64::from(IMPACT_CALLS)
}

/// The final answer, for the job's page (#316): what the agent said it did.
async fn record_answer<S>(
    ledger: &mut IssueLedger<'_, S>,
    answer: &FinalAnswer,
) -> Result<(), LifecycleError>
where
    S: LedgerStore + Send + Sync,
{
    let (summary, hidden) = summary_of(answer);
    ledger.secrets_redacted(hidden).await?;
    ledger.answered(summary).await?;
    Ok(())
}

/// The Core/Expert loop with gate runs between attempts.
pub(super) async fn drive<P, S, T, E>(
    platform: &Platform<P, S>,
    ledger: &mut IssueLedger<'_, S>,
    tools: &CodeGraph<'_, T>,
    start: DriveStart,
    context: DriveContext<'_, E>,
    cancel: &CancellationToken,
) -> Result<Ending, LifecycleError>
where
    P: ModelProvider + Send + Sync + 'static,
    S: LedgerStore + Send + Sync + 'static,
    T: ServerCalls + Sync,
    E: ExecutionEnv,
{
    let DriveStart {
        session,
        mut prepared,
        resume,
    } = start;
    let job = DriveJob {
        platform,
        tools,
        context,
        cancel,
    };
    let mut run = DriveLoop::start(job, ledger, session, resume).await?;
    loop {
        let answer = match prepared.take() {
            Some(answer) => {
                record_answer(ledger, &answer).await?;
                answer
            }
            None => match run.next_answer(ledger).await? {
                Next::Go(answer) => answer,
                Next::Again => continue,
                Next::End(ending) => return Ok(*ending),
            },
        };
        if let Some(ending) = run.try_patch(ledger, answer).await? {
            return Ok(ending);
        }
    }
}

/// What the loop works with and never changes.
struct DriveJob<'a, 'g, P, S, T, E> {
    platform: &'a Platform<P, S>,
    tools: &'a CodeGraph<'g, T>,
    context: DriveContext<'a, E>,
    cancel: &'a CancellationToken,
}

/// The Core/Expert loop of one job: each method one step of it, the
/// ledger passed to each.
struct DriveLoop<'a, 'g, P, S, T, E> {
    job: DriveJob<'a, 'g, P, S, T, E>,
    limits: BudgetLimits,
    regional: bool,
    state: LoopState,
    /// A resumed job whose model had answered: read that answer again.
    reread: bool,
}

impl<'a, 'g, P, S, T, E> DriveLoop<'a, 'g, P, S, T, E>
where
    P: ModelProvider + Send + Sync + 'static,
    S: LedgerStore + Send + Sync + 'static,
    T: ServerCalls + Sync,
    E: ExecutionEnv,
{
    /// A fresh loop, or a resumed job's (#662) from its checkpoint.
    async fn start(
        job: DriveJob<'a, 'g, P, S, T, E>,
        ledger: &mut IssueLedger<'_, S>,
        session: Session,
        resume: Option<checkpoint::DriveState>,
    ) -> Result<Self, LifecycleError> {
        let cfg = &job.platform.config;
        let limits = cfg.budget_limits(&job.platform.profiles)?;
        let regional = matches!(cfg.provider, ProviderConfig::Bedrock { .. });
        let (state, reread) = match resume {
            None => (LoopState::new(cfg.budget.rules(), session), false),
            Some(state) => {
                if let Some(reason) = &state.pending_escalation {
                    let calls = ledger.record().model_calls;
                    ledger.escalated(reason.clone(), calls).await?;
                }
                LoopState::resumed(cfg.budget.rules(), state)
            }
        };
        Ok(Self {
            job,
            limits,
            regional,
            state,
            reread,
        })
    }

    /// The model's answer: read again, or asked for with a model turn.
    async fn next_answer(
        &mut self,
        ledger: &mut IssueLedger<'_, S>,
    ) -> Result<Next<FinalAnswer>, LifecycleError> {
        let reply = if std::mem::take(&mut self.reread) {
            last_reply(&self.state.session)
        } else {
            match self.run_model_turn(ledger).await? {
                Next::Go(reply) => reply,
                Next::Again => return Ok(Next::Again),
                Next::End(ending) => return Ok(Next::End(ending)),
            }
        };
        self.evaluate_answer(ledger, &reply).await
    }

    /// The budget check for a loop at `tier`: Expert's first call is
    /// estimated dearer, its cache cold.
    fn budget(&mut self, ledger: &IssueLedger<'_, S>, tier: Tier) -> BudgetCheck {
        let budget = BudgetCheck::new(
            Arc::new(self.job.platform.prices.clone()),
            self.regional,
            self.limits,
            tier,
            Spent::from_record(ledger.record()),
        );
        let dearest = self.state.dearest_call_usd;
        if std::mem::take(&mut self.state.first_expert_call) && dearest > 0.0 {
            budget.with_first_call_estimate(dearest * 3.0)
        } else {
            budget
        }
    }

    /// One agent loop at the router's tier, until the model answers or a
    /// check stops it. `Go` with the model's reply.
    async fn run_model_turn(
        &mut self,
        ledger: &mut IssueLedger<'_, S>,
    ) -> Result<Next<String>, LifecycleError> {
        let platform = self.job.platform;
        let tier = self.state.router.tier();
        let budget = self.budget(ledger, tier);
        let router = self.state.router;
        let check = JobCheck::new(budget, router, self.job.cancel.clone())
            .with_impact_checks(self.state.impact_checks);
        let seen = self.state.session.messages().len();
        let model = model_spec(&platform.config, tier);
        let prior_calls = check.budget.model_calls(&[]);
        let session = std::mem::take(&mut self.state.session);
        let mut progress = Progress {
            ledger: &mut *ledger,
            store: &platform.store,
            env: self.job.context.env,
            saving: self.job.context.saving,
            tier,
            router,
            prior_calls,
            base: self.state.saved(Session::default()),
            dearest_call_usd: self.state.dearest_call_usd,
            error: None,
        };
        let outcome = run_loop_observed(
            &platform.provider,
            self.job.tools,
            &check,
            &model,
            session,
            &LoopConfig::default(),
            &mut progress,
        )
        .await;
        self.state.dearest_call_usd = progress.dearest_call_usd;
        if let Some(e) = progress.error {
            return Err(e);
        }
        let (after_edits, decision) = fold_tools(router, prior_calls, &outcome.turns);
        if after_edits.tier() != router.tier() {
            // Escalated on the loop's last turn: Expert takes over from here.
            self.state.first_expert_call = true;
            if let Decision::Escalate(reason) = decision {
                let calls = ledger.record().model_calls;
                ledger.escalated(reason.to_string(), calls).await?;
            }
        }
        self.state.router = after_edits;
        self.state.session = outcome.session;
        let hidden = hidden_in_tool_results(&self.state.session.messages()[seen..]);
        ledger.secrets_redacted(hidden).await?;
        match outcome.end {
            LoopEnd::ProviderFailed(e) => Ok(Next::End(Box::new(Ending::stop(
                Outcome::StoppedSteps,
                format!("model provider failed: {e}"),
            )))),
            LoopEnd::Stopped { reason } => self.on_halt(ledger, check.halt(), reason, tier).await,
            LoopEnd::Finished { .. } => Ok(Next::Go(last_reply(&self.state.session))),
        }
    }

    /// A loop the job's checks stopped: it ends, or the loop goes on after
    /// a test reminder, an escalation or the code graph's note.
    async fn on_halt(
        &mut self,
        ledger: &mut IssueLedger<'_, S>,
        halt: Option<Halt>,
        reason: String,
        tier: Tier,
    ) -> Result<Next<String>, LifecycleError> {
        let halt = match stopped(halt, reason) {
            Ok(halt) => halt,
            Err(ending) => return Ok(Next::End(ending)),
        };
        match halt {
            Halt::RemindTest { calls, last_test } => {
                // The router counts the reminder, so the next one comes
                // only after more calls without a test run (#144, #156).
                let (next, decision) = self.state.router.observe(Signal::ModelCalls { calls });
                debug_assert_eq!(decision, Decision::RemindTest { calls, last_test });
                self.state.router = next;
                ledger.test_reminded(tier, calls).await?;
                self.state
                    .update_session(|s| s.with_user_text(test_reminder(calls, last_test)));
            }
            Halt::Escalate(reason) => {
                let calls = ledger.record().model_calls;
                if let Some(decision) = self.state.escalate(calls) {
                    debug_assert_eq!(decision, Decision::Escalate(reason));
                    ledger.escalated(reason.to_string(), calls).await?;
                }
            }
            Halt::CheckImpact => self.check_impact(ledger).await?,
            Halt::Cancelled | Halt::Budget(_) => unreachable!("`stopped` ends the job on these"),
        }
        Ok(Next::Again)
    }

    /// The code graph's note on what the patch's functions touch (#267),
    /// when the budget can pay for acting on it and the patch changed
    /// other functions since the last note.
    async fn check_impact(
        &mut self,
        ledger: &mut IssueLedger<'_, S>,
    ) -> Result<(), LifecycleError> {
        let record = ledger.record();
        let calls_left = self
            .limits
            .max_model_calls
            .saturating_sub(record.model_calls);
        let usd_left = self.job.platform.config.budget.max_cost_usd - record.cost_usd;
        if !impact_room(calls_left, usd_left, self.state.dearest_call_usd) {
            // Not enough budget room to act on impact notes; stop checking.
            self.state.impact_checks = 2;
            return Ok(());
        }
        let base = self.job.context.base;
        // A diff and a parse of every changed file, off the async runtime
        // (#876).
        let (root, at) = (self.job.context.env.root().to_path_buf(), base.to_owned());
        let current = tokio::task::spawn_blocking(move || changed_functions(&root, &at))
            .await
            .map_err(|e| format!("reading the changed functions: {e}"))
            .and_then(|r| r);
        let current = match current {
            Ok(current) => current,
            Err(why) => {
                // Counted, so a diff that keeps failing is noted twice at most.
                self.state.impact_checks += 1;
                tracing::warn!(error = %why, "the impact check could not read the patch's functions");
                return Ok(ledger.impact_checked(Vec::new(), Some(why)).await?);
            }
        };
        if self.state.impact_checks != 0 && current.is_subset(&self.state.known_functions) {
            return Ok(());
        }
        self.state.known_functions = current;
        self.state.impact_checks += 1;
        match self.job.tools.impact(base).await {
            None => {}
            Some(Ok(impact)) => {
                ledger.impact_checked(impact.files(), None).await?;
                if let Some(note) = impact.note() {
                    self.state.update_session(|s| s.with_user_text(note));
                }
            }
            Some(Err(why)) => ledger.impact_checked(Vec::new(), Some(why)).await?,
        }
        Ok(())
    }

    /// The model's reply read as the final answer, its sources checked
    /// when it says it fixed the issue. A reply that cannot be read or
    /// cites what is not there is sent back, a few times at most.
    async fn evaluate_answer(
        &mut self,
        ledger: &mut IssueLedger<'_, S>,
        reply: &str,
    ) -> Result<Next<FinalAnswer>, LifecycleError> {
        let answer = match parse_answer(reply) {
            Ok(answer) => answer,
            Err(why) if self.state.answer_retries < MAX_ANSWER_RETRIES => {
                self.state.answer_retries += 1;
                self.state.update_session(|s| {
                    s.with_message(Message::user_text(format!(
                        "Your final answer could not be read ({why}). Reply with only the JSON \
                         object described in the instructions."
                    )))
                });
                return Ok(Next::Again);
            }
            Err(why) => {
                return Ok(Next::End(Box::new(Ending::stop(
                    Outcome::StoppedSteps,
                    format!("no usable final answer: {why}"),
                ))));
            }
        };
        record_answer(ledger, &answer).await?;
        if answer.status == Status::Fixed {
            match self.check_answer_sources(ledger, &answer).await? {
                Next::Go(()) => {}
                Next::Again => return Ok(Next::Again),
                Next::End(ending) => return Ok(Next::End(ending)),
            }
        }
        Ok(Next::Go(answer))
    }

    /// A fixed answer's text is checked as its code will be (#508).
    async fn check_answer_sources(
        &mut self,
        ledger: &mut IssueLedger<'_, S>,
        answer: &FinalAnswer,
    ) -> Result<Next<()>, LifecycleError> {
        let context = &self.job.context;
        let check = check_sources(context.env.root(), context.base, answer);
        let retry = !check.holds() && self.state.answer_retries < MAX_ANSWER_RETRIES;
        let held = !check.holds() && !retry;
        ledger
            .sources_checked(count(check.cited), count(check.wrong.len()), held)
            .await?;
        let wrong = check
            .wrong
            .iter()
            .take(MAX_SOURCE_COMPLAINTS)
            .map(|w| format!("- {w}"))
            .collect::<Vec<_>>()
            .join("\n");
        if retry {
            self.state.answer_retries += 1;
            self.state.update_session(|s| {
                s.with_message(Message::user_text(format!(
                    "Your final answer cites places that could not be checked in the \
                     repository:\n{wrong}\nEvery `changes[].location` and \
                     `evidence[].location` must be a file of the repository (as patched, or \
                     as it was), with lines inside it, and an `excerpt` must be text found at \
                     those lines. Open the files again if needed, then reply with only the \
                     corrected JSON object."
                )))
            });
            return Ok(Next::Again);
        }
        if held {
            return Ok(Next::End(Box::new(Ending::stop(
                Outcome::StoppedSteps,
                format!("the answer has no verifiable sources:\n{wrong}"),
            ))));
        }
        Ok(Next::Go(()))
    }

    /// The answer's patch through the gate: `Some` when the job ends, as
    /// the agent stopped, the gate passed or the router gave up; `None`
    /// when the agent is told the gate's failures and goes on.
    async fn try_patch(
        &mut self,
        ledger: &mut IssueLedger<'_, S>,
        answer: FinalAnswer,
    ) -> Result<Option<Ending>, LifecycleError> {
        if answer.status == Status::Stopped {
            let why = answer
                .stop_reason
                .unwrap_or_else(|| "the agent stopped".into());
            return Ok(Some(Ending::stop(
                Outcome::StoppedSteps,
                format!("agent stopped: {why}"),
            )));
        }
        let (cfg, context) = (&self.job.platform.config, &self.job.context);
        let gate_started = Instant::now();
        let report = context
            .env
            .run_gate(
                cfg,
                context.profiles,
                context.base,
                &answer,
                context.policy,
                self.job.cancel,
            )
            .await?;
        ledger
            .gate_run(gate_run(&report, gate_started.elapsed()))
            .await?;
        // The patch does not reach a PR; the agent is told where (#509).
        ledger
            .secrets_blocked("patch", count(report.secrets_found))
            .await?;
        if report.cancelled() || self.job.cancel.is_cancelled() {
            return Ok(Some(Ending::stop(Outcome::StoppedSteps, "cancelled")));
        }
        if report.passed() {
            return self.on_gate_passed(ledger, answer, report).await.map(Some);
        }
        self.handle_gate_failure(ledger, &report).await
    }

    /// A failed gate run: the router decides, and the agent reads a short
    /// summary of the failures. `Some` when the router gives up.
    async fn handle_gate_failure(
        &mut self,
        ledger: &mut IssueLedger<'_, S>,
        report: &GateReport,
    ) -> Result<Option<Ending>, LifecycleError> {
        match self.state.gate_failed(report) {
            Decision::Stop(reason) => {
                return Ok(Some(Ending::stop(reason.outcome(), reason.to_string())));
            }
            Decision::Escalate(reason) => {
                let calls = ledger.record().model_calls;
                ledger.escalated(reason.to_string(), calls).await?;
            }
            Decision::Continue | Decision::OpenPr | Decision::RemindTest { .. } => {}
        }
        if self.job.cancel.is_cancelled() {
            return Ok(Some(Ending::stop(Outcome::StoppedSteps, "cancelled")));
        }
        let platform = self.job.platform;
        let light = &platform.config.models.light;
        let gate_text = redact(&report.to_string());
        ledger.secrets_redacted(count(gate_text.count())).await?;
        let (summary, response) =
            light::summarize_gate(&platform.provider, light, &gate_text.text).await;
        if let Some(r) = &response {
            ledger.model_call(Tier::Light, &light.id, &r.usage).await?;
        }
        self.state.update_session(|s| {
            s.with_message(Message::user_text(format!(
                "The checks failed on your patch:\n\n{summary}\n\nFix the problem with the \
                 tools, then reply with the final JSON answer again."
            )))
        });
        // The gate's verdict is kept: a crash before the next call does
        // not run it again (#662).
        if let Some(saving) = self.job.context.saving {
            let state = self.state.saved(self.state.session.clone());
            let turn = ledger.record().model_calls;
            checkpoint::save(&platform.store, self.job.context.env, saving, turn, &state).await;
        }
        Ok(None)
    }

    /// The gate passed: the patch is kept, published as a review round, a
    /// feature's part or a PR, or kept on disk when no PR is opened.
    async fn on_gate_passed(
        &self,
        ledger: &mut IssueLedger<'_, S>,
        answer: FinalAnswer,
        report: GateReport,
    ) -> Result<Ending, LifecycleError> {
        let (_, decision) = self.state.router.observe(Signal::GatePassed);
        debug_assert_eq!(decision, Decision::OpenPr);
        let (platform, context) = (self.job.platform, &self.job.context);
        let cfg = &platform.config;
        let tree = context.env.root();
        if let Finish::Keep(author) = context.finish {
            let commit = commit_tree(
                &cfg.repo.path,
                &report.tree,
                &report.base,
                &format!("Sonar group {}", context.issue.id),
                author,
            )?;
            return Ok(Ending {
                outcome: Outcome::PrOpened,
                reason: None,
                pr_url: None,
                kept: Some(Kept { commit, answer }),
                patch: None,
                diagnosis: None,
                plan: None,
            });
        }
        // What the job read that speaks to an agent, for the reviewer
        // (#444): in the ledger, and in the PR it opens.
        let round = match context.finish {
            Finish::Update(round) => Some(round.as_ref()),
            _ => None,
        };
        let flags = flag_inputs(platform, ledger, context.issue, round, &report.base).await?;
        // The PR as the gate passed it, for the job's page (#312).
        let patch = Some(job::patch(&cfg.repo.path, &report.base, &report.tree)?);
        // Without `open_prs` (an eval's local round, #439) a round ends
        // like any run that opens no PR: its patch kept, hidden tests run.
        if let Finish::Update(round) = context.finish
            && cfg.run.open_prs
        {
            let published = publish_round(
                platform,
                ledger,
                tree,
                context.issue,
                round,
                &answer,
                &report,
            )
            .await?;
            return Ok(Ending {
                outcome: Outcome::PrOpened,
                reason: published.note,
                pr_url: Some(published.url),
                kept: None,
                patch,
                diagnosis: None,
                plan: None,
            });
        }
        // A part of an integration PR (#678): merged into the feature's
        // branch, no PR of its own.
        if let Finish::Feature(task) = context.finish
            && task.integration_branch.is_some()
        {
            let part = crate::feature_integrate::Part {
                profiles: context.profiles,
                issue: context.issue,
                task,
                answer: &answer,
                report: &report,
                policy: context.policy,
                job_dir: context.env.job_dir(),
            };
            return crate::feature_integrate::integrate(platform, ledger, part, self.job.cancel)
                .await;
        }
        self.publish_fix(ledger, answer, report, flags, patch).await
    }

    /// A fix's PR, or with `open_prs` off its patch kept on disk; then the
    /// issue's hidden tests, when it has some.
    async fn publish_fix(
        &self,
        ledger: &mut IssueLedger<'_, S>,
        answer: FinalAnswer,
        report: GateReport,
        flags: Vec<InputFlag>,
        patch: Option<aegis_store::Patch>,
    ) -> Result<Ending, LifecycleError> {
        let (platform, context) = (self.job.platform, &self.job.context);
        let cfg = &platform.config;
        let pr_url = if cfg.run.open_prs {
            let fix = PublishContext {
                profiles: context.profiles,
                tree: context.env.root(),
                issue: context.issue,
                answer: &answer,
                gate: &report,
                flags: &flags,
                feature: match context.finish {
                    Finish::Feature(task) => Some(task.as_ref()),
                    _ => None,
                },
                whole: None,
            };
            Some(publish(platform, ledger, fix).await?.url)
        } else {
            keep_patch(cfg, context.env.job_dir(), &report.base, &report.tree)?;
            None
        };
        self.run_hidden_tests(ledger).await?;
        // With `open_prs` off the run ends where it would open the PR.
        let Some(pr_url) = pr_url else {
            self.keep_for_shadow(ledger, &answer, &report).await?;
            return Ok(Ending::no_pr(cfg, patch));
        };
        Ok(Ending {
            outcome: Outcome::PrOpened,
            reason: None,
            pr_url: Some(pr_url),
            kept: None,
            patch,
            diagnosis: None,
            plan: None,
        })
    }

    /// The issue's hidden tests on the passed tree, when it has some.
    async fn run_hidden_tests(
        &self,
        ledger: &mut IssueLedger<'_, S>,
    ) -> Result<(), LifecycleError> {
        let context = &self.job.context;
        let Some(hidden) = &context.issue.hidden else {
            return Ok(());
        };
        let part = context
            .profiles
            .parts()
            .iter()
            .find(|p| p.dir == hidden.dir)
            .ok_or_else(|| {
                LifecycleError::Config(format!(
                    "the hidden tests are in `{}/`, which has no profile",
                    hidden.dir
                ))
            })?;
        let (env, cfg) = (context.env, &self.job.platform.config);
        let (passed, took) = run_hidden(
            cfg,
            part,
            env.root(),
            env.job_dir(),
            hidden,
            self.job.cancel,
        )
        .await?;
        ledger.hidden_tests(passed, took.as_secs_f64()).await?;
        Ok(())
    }

    /// A shadow job keeps what its PR is opened from later, without the
    /// agent (#699): the answer and the patch's base. A bug fix's only: a
    /// CVE upgrade or a feature's part is gated under a policy the kept
    /// answer does not hold.
    async fn keep_for_shadow(
        &self,
        ledger: &mut IssueLedger<'_, S>,
        answer: &FinalAnswer,
        report: &GateReport,
    ) -> Result<(), LifecycleError> {
        let (cfg, context) = (&self.job.platform.config, &self.job.context);
        if cfg.run.shadow
            && matches!(context.finish, Finish::Publish)
            && context.issue.cve.is_none()
            && context.issue.upgrade.is_none()
        {
            let kept = aegis_ledger::ShadowKept {
                answer: redact(&answer.to_reply()).text,
                base: report.base.clone(),
            };
            ledger.shadow_kept(kept).await?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use aegis_gate::{StepReport, UpdatedReferences};
    use aegis_router::{BudgetStop, EscalationReason, StopReason};

    fn session() -> Session {
        Session::new(
            Vec::new(),
            Message::user_text("fix the issue"),
            CacheTtl::FiveMinutes,
        )
    }

    fn state() -> LoopState {
        LoopState::new(EscalationRules::default(), session())
    }

    fn report(repro: Option<StepStatus>) -> GateReport {
        let step = |name, status| StepReport {
            name,
            status,
            duration: Duration::ZERO,
            detail: String::new(),
            logs: Vec::new(),
            fails_on_base: false,
        };
        let mut steps: Vec<_> = repro
            .into_iter()
            .map(|s| step(StepName::ReproTest, s))
            .collect();
        steps.push(step(StepName::Test, StepStatus::Failed));
        GateReport {
            steps,
            tree: String::new(),
            base: String::new(),
            references: UpdatedReferences::default(),
            parts: Vec::new(),
            scope_warnings: Vec::new(),
            secrets_found: 0,
            sidecars: None,
        }
    }

    #[test]
    fn a_resumed_loop_keeps_its_state_and_rereads_a_given_answer() {
        let mut before = state();
        before.answer_retries = 1;
        before.dearest_call_usd = 0.4;
        before.impact_checks = 1;
        before.known_functions = BTreeSet::from(["parse".to_owned()]);
        before.escalate(15);
        let answered = before
            .session
            .clone()
            .with_message(Message::assistant(vec![ContentBlock::text("{}")]));

        let (after, reread) =
            LoopState::resumed(EscalationRules::default(), before.saved(answered));
        assert!(reread, "the model had answered: its answer is read again");
        assert_eq!(after.router.tier(), Tier::Expert);
        assert_eq!(after.answer_retries, 1);
        assert_eq!(after.dearest_call_usd, 0.4);
        assert!(after.first_expert_call);
        assert_eq!(after.impact_checks, 1);
        assert_eq!(after.known_functions, before.known_functions);

        let (_, reread) = LoopState::resumed(EscalationRules::default(), before.saved(session()));
        assert!(
            !reread,
            "the last message is the user's: the model is asked"
        );
    }

    #[test]
    fn a_repro_failing_twice_escalates_to_expert() {
        let mut state = state();
        let failing = report(Some(StepStatus::Failed));
        assert_eq!(state.gate_failed(&failing), Decision::Continue);
        assert_eq!(state.router.tier(), Tier::Core);
        assert!(!state.first_expert_call);

        assert_eq!(
            state.gate_failed(&failing),
            Decision::Escalate(EscalationReason::ReproStillFails)
        );
        assert_eq!(state.router.tier(), Tier::Expert);
        assert!(
            state.first_expert_call,
            "Expert's first call is estimated dearer"
        );
    }

    #[test]
    fn a_gate_failure_without_a_repro_run_does_not_count_against_it() {
        let mut state = state();
        for _ in 0..3 {
            assert_eq!(state.gate_failed(&report(None)), Decision::Continue);
            let skipped = report(Some(StepStatus::Skipped(aegis_gate::Skip::NotRun)));
            assert_eq!(state.gate_failed(&skipped), Decision::Continue);
        }
        assert_eq!(state.router.tier(), Tier::Core);
    }

    #[test]
    fn expert_failing_its_attempts_stops_the_job() {
        let mut state = state();
        state.escalate(15);
        state.first_expert_call = false;
        let failing = report(Some(StepStatus::Failed));
        assert_eq!(state.gate_failed(&failing), Decision::Continue);
        let decision = state.gate_failed(&failing);
        assert_eq!(
            decision,
            Decision::Stop(StopReason::ExpertFailed { attempts: 2 })
        );
        assert!(!state.first_expert_call);
    }

    #[test]
    fn core_out_of_calls_escalates_once() {
        let mut state = state();
        assert_eq!(
            state.escalate(15),
            Some(Decision::Escalate(EscalationReason::NoPatch { calls: 15 }))
        );
        assert_eq!(state.router.tier(), Tier::Expert);
        assert!(state.first_expert_call);
        state.first_expert_call = false;
        assert_eq!(state.escalate(20), None, "Expert already: nothing to tell");
        assert!(state.first_expert_call);
    }

    fn ended(stop: Result<Halt, Box<Ending>>) -> Ending {
        match stop {
            Err(ending) => *ending,
            Ok(halt) => panic!("the loop goes on after {halt:?}"),
        }
    }

    #[test]
    fn a_budget_or_cancel_stop_ends_the_job_and_other_halts_go_on() {
        let stop = BudgetStop::Calls {
            calls: 40,
            limit: 40,
        };
        let ending = ended(stopped(Some(Halt::Budget(stop.clone())), "steps".into()));
        assert_eq!(ending.outcome, stop.outcome());
        assert_eq!(ending.reason.as_deref(), Some(stop.to_string().as_str()));

        let ending = ended(stopped(Some(Halt::Cancelled), "steps".into()));
        assert_eq!(ending.outcome, Outcome::StoppedSteps);
        assert_eq!(ending.reason.as_deref(), Some("cancelled"));

        let ending = ended(stopped(None, "max steps".into()));
        assert_eq!(ending.reason.as_deref(), Some("max steps"));

        assert!(matches!(
            stopped(Some(Halt::CheckImpact), String::new()),
            Ok(Halt::CheckImpact)
        ));
    }

    #[test]
    fn the_impact_note_is_read_only_with_budget_to_act_on_it() {
        assert!(impact_room(IMPACT_CALLS, 1.0, 0.25));
        assert!(
            !impact_room(IMPACT_CALLS - 1, 100.0, 0.25),
            "too few calls left"
        );
        assert!(!impact_room(100, 0.99, 0.25), "too little money left");
    }
}
