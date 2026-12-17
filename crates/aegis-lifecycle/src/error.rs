use thiserror::Error;

/// The lifecycle could not run. An issue that runs and stops (budget,
/// Expert failed, cancelled) is an [`crate::IssueReport`], not an error.
#[derive(Debug, Error)]
pub enum LifecycleError {
    #[error("invalid configuration: {0}")]
    Config(String),

    #[error("cannot read the issue: {0}")]
    Issue(String),

    #[error("git {args}: {message}")]
    Git { args: String, message: String },

    #[error(transparent)]
    Store(#[from] aegis_store::StoreError),

    #[error(transparent)]
    Ledger(#[from] aegis_ledger::LedgerError),

    #[error(transparent)]
    Lang(#[from] aegis_lang::LangError),

    #[error(transparent)]
    Aci(#[from] aegis_aci::AciError),

    #[error(transparent)]
    Gate(#[from] aegis_gate::GateError),

    #[error(transparent)]
    Pr(#[from] aegis_pr::PrError),

    #[error(transparent)]
    Batch(#[from] aegis_sonar_batch::BatchError),

    #[error(transparent)]
    Tools(#[from] aegis_orchestrator::McpToolsError),

    /// A model call outside the agent's loop failed (the diagnosis lane,
    /// #451): the attempt is retried.
    #[error("model call: {0}")]
    Provider(#[from] aegis_provider::ProviderError),

    #[error("Codebase-Memory: {0}")]
    CodeGraph(String),

    #[error("I/O error on `{path}`: {message}")]
    Io { path: String, message: String },
}

impl LifecycleError {
    pub(crate) fn io(path: &std::path::Path, e: &std::io::Error) -> Self {
        Self::Io {
            path: path.display().to_string(),
            message: e.to_string(),
        }
    }
}

/// Runs `work` off the async runtime (#876): a push, a rebase, anything
/// that waits on git or the network, so the runtime's other jobs (their
/// heartbeats, cancel watchers, tool calls) keep going. A panic or an
/// abort is an error naming `what`.
pub(crate) async fn blocking<T, E>(
    what: &'static str,
    work: impl FnOnce() -> Result<T, E> + Send + 'static,
) -> Result<T, LifecycleError>
where
    T: Send + 'static,
    E: Into<LifecycleError> + Send + 'static,
{
    tokio::task::spawn_blocking(work)
        .await
        .map_err(|e| LifecycleError::Config(format!("{what}: {e}")))?
        .map_err(Into::into)
}
