//! The ACI tools as an MCP server (ADR 0001, #8). One server serves one
//! agent session on one repo: `open` and the scroll tools share the file
//! being viewed. A failed tool returns its error text with `isError` set,
//! so the agent sees what to change.

use std::fmt::Display;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use rmcp::handler::server::router::tool::ToolRouter;
use rmcp::handler::server::wrapper::Parameters;
use rmcp::model::{ServerCapabilities, ServerConfig};
use rmcp::{ServerHandler, schemars, tool, tool_handler, tool_router};
use serde::Deserialize;

use aegis_gate::CancelToken;

use crate::{Aci, AciError, EditOutcome, EditRequest, LookupAt, redact};

/// The tools that need the profile's language server (#89).
const LANGUAGE_SERVER_TOOLS: [&str; 2] = ["find_definition", "find_references"];

#[derive(Debug, Deserialize, schemars::JsonSchema)]
pub struct SearchSymbolParams {
    /// Name of a function, type, trait, class…; `Type::method` or
    /// `Class.method` for a method.
    pub name: String,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
pub struct SearchTextParams {
    /// Literal, case-sensitive text to find.
    pub text: String,
    /// Directory to search, relative to the repo root (default: root).
    pub dir: Option<String>,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
pub struct FindFileParams {
    /// File name, `*` matches any run of characters (e.g. `test_*.py`).
    pub pattern: String,
    /// Directory to search, relative to the repo root (default: root).
    pub dir: Option<String>,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
pub struct OpenParams {
    /// File path relative to the repo root.
    pub file: String,
    /// 1-based line to show near the middle of the window (default: 1).
    pub line: Option<usize>,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
pub struct GotoParams {
    /// 1-based line of the open file.
    pub line: usize,
}

/// Where a name is: `file` and `line` with `column` or the `symbol` on that
/// line, or a `symbol` that one definition has.
#[derive(Debug, Deserialize, schemars::JsonSchema)]
pub struct LookupParams {
    /// File path relative to the repo root.
    pub file: Option<String>,
    /// 1-based line in `file`.
    pub line: Option<usize>,
    /// 1-based column of the name on that line, in characters.
    pub column: Option<usize>,
    /// The name, on `line` of `file`, or alone (`Type::method` for a method).
    pub symbol: Option<String>,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
pub struct DeleteFileParams {
    /// Path of a file made with `create_file` in this job, relative to the
    /// repo root.
    pub file: String,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
pub struct CreateFileParams {
    /// Path of the new file, relative to the repo root; missing
    /// directories are created.
    pub file: String,
    /// The whole content of the file.
    pub content: String,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
pub struct EditParams {
    /// File path relative to the repo root.
    pub file: String,
    /// First line to replace, 1-based.
    pub from: usize,
    /// Last line to replace, inclusive; `from - 1` inserts before `from`.
    pub to: usize,
    /// New lines, without line numbers; empty deletes the range.
    pub content: String,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
pub struct RunTestsParams {
    /// One test as the repo's test runner names it, e.g. your reproduction
    /// test: `tests/test_x.py::test_y` (pytest), `module::tests::name`
    /// (cargo test).
    pub test: String,
}

/// A call that waited this long for the previous one is dropped. Kept below
/// the orchestrator's call timeout, so a call it reported as unfinished is
/// never run afterwards.
pub const MAX_QUEUE_WAIT: Duration = Duration::from_secs(120);

#[derive(Debug, Clone)]
pub struct AciServer {
    aci: Arc<Mutex<Aci>>,
    tests: CancelToken,
    tool_router: ToolRouter<Self>,
}

impl AciServer {
    /// The tool list is fixed for the session: the language server's
    /// tools are left out when the profile names none, `run_tests` when it
    /// has no command for one test.
    pub fn new(aci: Aci) -> Self {
        let mut tool_router = Self::tool_router();
        if !aci.has_language_server() {
            for name in LANGUAGE_SERVER_TOOLS {
                tool_router.remove_route(name);
            }
        }
        if !aci.can_run_tests() {
            tool_router.remove_route("run_tests");
        }
        Self {
            tests: aci.tests_cancel_token(),
            aci: Arc::new(Mutex::new(aci)),
            tool_router,
        }
    }

    /// Stops a `run_tests` call in progress and waits up to `grace` for it
    /// to kill its container and remove the sidecars, so none outlives the
    /// session.
    pub fn stop_tests(&self, grace: Duration) {
        self.tests.cancel();
        let (done, finished) = std::sync::mpsc::channel();
        let aci = Arc::clone(&self.aci);
        std::thread::spawn(move || {
            // The sidecars of `run_tests` (#491) go with the session.
            aci.lock()
                .unwrap_or_else(PoisonError::into_inner)
                .stop_sidecars();
            let _ = done.send(());
        });
        let _ = finished.recv_timeout(grace);
    }

    /// Runs a tool off the async runtime: edits may wait on the formatter.
    async fn run<T: Send + 'static>(
        &self,
        run: impl FnOnce(&mut Aci) -> Result<T, AciError> + Send + 'static,
    ) -> Result<T, String> {
        let aci = Arc::clone(&self.aci);
        let queued = Instant::now();
        tokio::task::spawn_blocking(move || {
            // A tool that panicked leaves nothing half-written: edits write
            // whole files, the viewer only holds text.
            let mut aci = aci.lock().unwrap_or_else(PoisonError::into_inner);
            // The client has given up by now; do not apply a late edit the
            // agent was told did not finish.
            if queued.elapsed() > MAX_QUEUE_WAIT {
                return Err(format!(
                    "the server was busy for over {}s; the call was not run",
                    MAX_QUEUE_WAIT.as_secs()
                ));
            }
            run(&mut aci).map_err(|e| e.to_string())
        })
        .await
        .map_err(|e| format!("the tool did not finish: {e}"))?
    }

    async fn with_aci<T: Display + Send + 'static>(
        &self,
        run: impl FnOnce(&mut Aci) -> Result<T, AciError> + Send + 'static,
    ) -> Result<String, String> {
        hide(self.run(run).await.map(|out| out.to_string()))
    }
}

fn lookup_at(p: &LookupParams) -> LookupAt<'_> {
    LookupAt {
        file: p.file.as_deref(),
        line: p.line,
        column: p.column,
        symbol: p.symbol.as_deref(),
    }
}

/// Every tool result passes here before it reaches the model (design §7).
fn hide(result: Result<String, String>) -> Result<String, String> {
    let clean = |text: String| redact(&text).with_notice();
    result.map(clean).map_err(clean)
}

#[tool_router]
impl AciServer {
    #[tool(
        description = "Find definitions by name. Returns kind, signature, file and line range; \
                          at most 50 results, otherwise asks to narrow."
    )]
    async fn search_symbol(
        &self,
        Parameters(p): Parameters<SearchSymbolParams>,
    ) -> Result<String, String> {
        self.with_aci(move |aci| aci.search_symbol(&p.name)).await
    }

    #[tool(
        description = "Find lines containing a literal text. Returns file and line; \
                          at most 50 results, otherwise asks to narrow."
    )]
    async fn search_text(
        &self,
        Parameters(p): Parameters<SearchTextParams>,
    ) -> Result<String, String> {
        self.with_aci(move |aci| aci.search_text(&p.text, p.dir.as_deref()))
            .await
    }

    #[tool(
        description = "Go to the definition of a name, as the compiler resolves it (a \
                          method called through a trait, one of several functions with the \
                          same name). Give `file` and `line` with `column` or the `symbol` on \
                          that line, or a `symbol` alone when one definition has it."
    )]
    async fn find_definition(
        &self,
        Parameters(p): Parameters<LookupParams>,
    ) -> Result<String, String> {
        self.with_aci(move |aci| aci.find_definition(lookup_at(&p)))
            .await
    }

    #[tool(
        description = "Find every use of a name, as the compiler resolves it, its \
                          definition included: calls from other modules and crates, calls \
                          through a trait. Same position as `find_definition`; at most 50 \
                          listed."
    )]
    async fn find_references(
        &self,
        Parameters(p): Parameters<LookupParams>,
    ) -> Result<String, String> {
        self.with_aci(move |aci| aci.find_references(lookup_at(&p)))
            .await
    }

    #[tool(
        description = "Find files by name pattern. At most 50 results, otherwise asks \
                          to narrow."
    )]
    async fn find_file(&self, Parameters(p): Parameters<FindFileParams>) -> Result<String, String> {
        self.with_aci(move |aci| aci.find_file(&p.pattern, p.dir.as_deref()))
            .await
    }

    #[tool(
        description = "Open a file and show 100 numbered lines around `line`, with the \
                          number of lines hidden above and below."
    )]
    async fn open(&self, Parameters(p): Parameters<OpenParams>) -> Result<String, String> {
        self.with_aci(move |aci| aci.open(&p.file, p.line)).await
    }

    #[tool(description = "Show the 100 lines around a line of the open file.")]
    async fn goto(&self, Parameters(p): Parameters<GotoParams>) -> Result<String, String> {
        self.with_aci(move |aci| aci.goto(p.line)).await
    }

    #[tool(description = "Show the next 100 lines of the open file.")]
    async fn scroll_down(&self) -> Result<String, String> {
        self.with_aci(Aci::scroll_down).await
    }

    #[tool(description = "Show the previous 100 lines of the open file.")]
    async fn scroll_up(&self) -> Result<String, String> {
        self.with_aci(Aci::scroll_up).await
    }

    #[tool(
        description = "Create a new file, for example a test file. The file must not \
                          exist yet (use `edit` to change a file) and must parse and pass the \
                          repo's formatter, or nothing is written."
    )]
    async fn create_file(
        &self,
        Parameters(p): Parameters<CreateFileParams>,
    ) -> Result<String, String> {
        let outcome = self
            .run(move |aci| aci.create_file(&p.file, &p.content))
            .await?;
        hide(match outcome {
            EditOutcome::Applied(_) => Ok(outcome.to_string()),
            EditOutcome::Rejected { .. } => Err(outcome.to_string()),
        })
    }

    #[tool(
        description = "Delete a file you made with `create_file` in this job, for \
                          example one created by mistake, so it is not part of the \
                          change. Files of the repo, and files written any other way, \
                          cannot be deleted."
    )]
    async fn delete_file(
        &self,
        Parameters(p): Parameters<DeleteFileParams>,
    ) -> Result<String, String> {
        self.with_aci(move |aci| aci.delete_file(&p.file)).await
    }

    #[tool(
        description = "Replace lines `from` to `to` of a file with `content`. The result \
                          must parse and pass the repo's formatter, or the file is left \
                          unchanged and the proposed lines are shown. Returns the edited \
                          lines with 5 lines of context."
    )]
    async fn edit(&self, Parameters(p): Parameters<EditParams>) -> Result<String, String> {
        let outcome = self
            .run(move |aci| {
                aci.edit(EditRequest {
                    file: &p.file,
                    from: p.from,
                    to: p.to,
                    content: &p.content,
                })
            })
            .await?;
        // A refused edit is a failed call, so the agent does not take it
        // for written.
        hide(match outcome {
            EditOutcome::Applied(_) => Ok(outcome.to_string()),
            EditOutcome::Rejected { .. } => Err(outcome.to_string()),
        })
    }

    #[tool(
        description = "Run one test on the code as it is now, with the command and in \
                          the sandbox the checks use for the reproduction test. \
                          Returns PASSED or FAILED, the failing tests and the end of the \
                          output; a run that takes too long is stopped. Use it to see your \
                          reproduction test fail before the fix and pass after it. It is \
                          not a check run."
    )]
    async fn run_tests(&self, Parameters(p): Parameters<RunTestsParams>) -> Result<String, String> {
        self.with_aci(move |aci| aci.run_tests(&p.test)).await
    }
}

#[tool_handler(router = self.tool_router)]
impl ServerHandler for AciServer {
    fn get_info(&self) -> ServerConfig {
        ServerConfig::new(ServerCapabilities::builder().enable_tools().build()).with_instructions(
            "Find, view and edit code in one repo, and run one test on it. Paths are \
             relative to the repo root.",
        )
    }
}

#[cfg(test)]
mod tests {
    use aegis_lang::{Language, ProfileOverrides, Profiles};

    use super::*;

    fn tools(with_language_server: bool) -> Vec<String> {
        tools_with(with_language_server, &ProfileOverrides::default())
    }

    fn tools_with(with_language_server: bool, overrides: &ProfileOverrides) -> Vec<String> {
        let mut profile = Profiles::builtin()
            .unwrap()
            .get(Language::Rust)
            .unwrap()
            .resolve(overrides)
            .unwrap();
        if !with_language_server {
            profile.profile.aci.lsp = None;
        }
        let aci = Aci::new(&std::env::temp_dir(), profile).unwrap();
        let mut names: Vec<String> = AciServer::new(aci)
            .tool_router
            .list_all()
            .into_iter()
            .map(|t| t.name.to_string())
            .collect();
        names.sort();
        names
    }

    #[test]
    fn the_language_server_tools_come_only_with_a_language_server() {
        let with = tools(true);
        let without = tools(false);
        for name in LANGUAGE_SERVER_TOOLS {
            assert!(with.iter().any(|t| t == name), "{with:?}");
            assert!(!without.iter().any(|t| t == name), "{without:?}");
        }
        assert_eq!(with.len(), without.len() + LANGUAGE_SERVER_TOOLS.len());
    }

    #[test]
    fn run_tests_comes_only_with_a_command_for_one_test() {
        assert!(tools(true).iter().any(|t| t == "run_tests"));
        let overrides: ProfileOverrides = toml::from_str("[gate]\nrepro_test = false\n").unwrap();
        let without = tools_with(true, &overrides);
        assert!(!without.iter().any(|t| t == "run_tests"), "{without:?}");
        assert_eq!(without.len() + 1, tools(true).len());
    }
}
