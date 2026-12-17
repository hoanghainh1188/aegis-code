//! [`ToolExecutor`] over MCP servers (ADR 0001, #8): the ACI server and
//! Codebase-Memory run as child processes speaking MCP on stdio, or on a
//! remote execution host over Streamable HTTP with mutual TLS (#664), and
//! the agent sees their tools as one list.
//!
//! The list is fixed when the servers connect and sorted by name, so the
//! cached prompt prefix stays byte-identical for the whole session (design
//! §4.4). A server's tools can be narrowed to an allow-list; a name in the
//! allow-list that the server does not offer, or a name offered by two
//! servers, fails the connection instead of quietly changing the list.

use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;
use std::time::Duration;

use aegis_provider::ToolDefinition;
use rmcp::model::{CallToolRequestParams, CallToolResult};
use rmcp::service::RunningService;
use rmcp::transport::TokioChildProcess;
use rmcp::transport::streamable_http_client::{
    StreamableHttpClientTransport, StreamableHttpClientTransportConfig,
};
use rmcp::{RoleClient, ServiceExt};
use serde_json::Value;
use thiserror::Error;
use tokio::process::Command;

use crate::{ToolExecutor, ToolOutcome};

/// One MCP server, started as `program args…` in `cwd`, with only
/// [`INHERITED_ENV`] and `env` in its environment. It is killed when
/// [`McpTools`] is dropped; [`McpTools::shutdown`] closes it cleanly.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct McpServerSpec {
    /// Shown in errors.
    pub name: String,
    pub program: String,
    pub args: Vec<String>,
    pub cwd: Option<PathBuf>,
    pub env: Vec<(String, String)>,
    /// Tools to offer the agent; `None` offers every tool of the server.
    pub tools: Option<Vec<String>>,
}

/// One MCP server on a remote execution host (#664): Streamable HTTP at
/// `url` (`https://<host>:<port>/mcp`), the worker's certificate shown,
/// only a host whose certificate chains to `tls.ca` and names the URL's
/// host trusted.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RemoteMcpSpec {
    /// Shown in errors.
    pub name: String,
    pub url: String,
    pub tls: aegis_mtls::MtlsFiles,
    /// Tools to offer the agent; `None` offers every tool of the server.
    pub tools: Option<Vec<String>>,
}

/// A server to connect to, local or remote.
#[derive(Clone, Copy)]
enum Endpoint<'a> {
    Local(&'a McpServerSpec),
    Remote(&'a RemoteMcpSpec),
}

impl Endpoint<'_> {
    fn name(&self) -> &str {
        match self {
            Self::Local(s) => &s.name,
            Self::Remote(s) => &s.name,
        }
    }

    fn tools(&self) -> Option<&Vec<String>> {
        match self {
            Self::Local(s) => s.tools.as_ref(),
            Self::Remote(s) => s.tools.as_ref(),
        }
    }
}

#[derive(Debug, Error)]
pub enum McpToolsError {
    #[error("cannot start MCP server `{server}`: {message}")]
    Start { server: String, message: String },

    #[error("cannot list the tools of MCP server `{server}`: {message}")]
    ListTools { server: String, message: String },

    #[error("MCP server `{server}` has no tool `{tool}`")]
    MissingTool { server: String, tool: String },

    #[error("tool `{tool}` is offered by both `{first}` and `{second}`")]
    DuplicateTool {
        tool: String,
        first: String,
        second: String,
    },
}

/// Text shown for content the agent cannot read (images, resources).
const NON_TEXT: &str = "[non-text content omitted]";

/// Shown when a tool returns no content at all.
const NO_OUTPUT: &str = "[no output]";

/// Bytes of a tool's output that go into the conversation (#875): as much
/// as the ACI's own runs keep. A server may be a third party's or remote,
/// and a huge reply would fill the context window in one turn.
pub const MAX_OUTPUT_BYTES: usize = 64 * 1024;

/// Variables a server gets from this process; everything else comes from
/// [`McpServerSpec::env`].
pub const INHERITED_ENV: &[&str] = &["PATH", "HOME", "TMPDIR", "LANG", "LC_ALL"];

pub struct McpTools {
    servers: Vec<(String, RunningService<RoleClient, ()>)>,
    /// Tool name to index in `servers`.
    routes: BTreeMap<String, usize>,
    definitions: Vec<ToolDefinition>,
    call_timeout: Duration,
}

impl std::fmt::Debug for McpTools {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("McpTools")
            .field(
                "servers",
                &self.servers.iter().map(|(n, _)| n).collect::<Vec<_>>(),
            )
            .field("routes", &self.routes)
            .finish_non_exhaustive()
    }
}

async fn start(spec: &McpServerSpec) -> Result<RunningService<RoleClient, ()>, McpToolsError> {
    let failed = |message: String| McpToolsError::Start {
        server: spec.name.clone(),
        message,
    };
    let mut command = Command::new(&spec.program);
    // Only a known set of variables, so provider credentials never reach
    // the server or the commands it runs for the repo.
    command
        .args(&spec.args)
        .env_clear()
        .envs(
            INHERITED_ENV
                .iter()
                .filter_map(|k| Some((*k, std::env::var_os(k)?))),
        )
        .envs(spec.env.iter().cloned())
        .kill_on_drop(true);
    if let Some(cwd) = &spec.cwd {
        command.current_dir(cwd);
    }
    let transport = TokioChildProcess::new(command).map_err(|e| failed(e.to_string()))?;
    ().serve(transport).await.map_err(|e| failed(e.to_string()))
}

/// Connects to a remote server over mutual TLS (#664).
async fn start_remote(
    spec: &RemoteMcpSpec,
) -> Result<RunningService<RoleClient, ()>, McpToolsError> {
    let failed = |message: String| McpToolsError::Start {
        server: spec.name.clone(),
        message,
    };
    if !spec.url.starts_with("https://") {
        return Err(failed(format!("`{}` is not an https:// URL", spec.url)));
    }
    let tls = aegis_mtls::client_config(&spec.tls).map_err(|e| failed(e.to_string()))?;
    let client = reqwest::Client::builder()
        .tls_backend_preconfigured((*tls).clone())
        .https_only(true)
        .build()
        .map_err(|e| failed(e.to_string()))?;
    let transport = StreamableHttpClientTransport::with_client(
        client,
        StreamableHttpClientTransportConfig::with_uri(spec.url.clone()),
    );
    ().serve(transport).await.map_err(|e| failed(e.to_string()))
}

async fn start_endpoint(
    endpoint: Endpoint<'_>,
) -> Result<RunningService<RoleClient, ()>, McpToolsError> {
    match endpoint {
        Endpoint::Local(spec) => start(spec).await,
        Endpoint::Remote(spec) => start_remote(spec).await,
    }
}

/// The server's tools as definitions, narrowed to its allow-list.
async fn definitions_of(
    spec: Endpoint<'_>,
    service: &RunningService<RoleClient, ()>,
) -> Result<Vec<ToolDefinition>, McpToolsError> {
    let tools = service
        .list_all_tools()
        .await
        .map_err(|e| McpToolsError::ListTools {
            server: spec.name().to_owned(),
            message: e.to_string(),
        })?;
    let offered: BTreeSet<&str> = tools.iter().map(|t| t.name.as_ref()).collect();
    if let Some(tool) = spec
        .tools()
        .into_iter()
        .flatten()
        .find(|w| !offered.contains(w.as_str()))
    {
        return Err(McpToolsError::MissingTool {
            server: spec.name().to_owned(),
            tool: tool.clone(),
        });
    }
    Ok(tools
        .into_iter()
        .filter(|t| spec.tools().is_none_or(|w| w.iter().any(|n| *n == t.name)))
        .map(|t| ToolDefinition {
            name: t.name.into_owned(),
            description: t.description.map(|d| d.into_owned()).unwrap_or_default(),
            input_schema: Value::Object((*t.input_schema).clone()),
        })
        .collect())
}

fn outcome(result: CallToolResult) -> ToolOutcome {
    let content = result
        .content
        .iter()
        .map(|c| c.as_text().map_or(NON_TEXT, |t| t.text.as_str()))
        .collect::<Vec<_>>()
        .join("\n");
    ToolOutcome {
        content: if content.is_empty() {
            NO_OUTPUT.to_owned()
        } else {
            capped(content, MAX_OUTPUT_BYTES)
        },
        is_error: result.is_error.unwrap_or(false),
    }
}

/// `text` cut to at most `max` bytes, on a character boundary, with a
/// marker that says how many bytes were left out.
fn capped(text: String, max: usize) -> String {
    if text.len() <= max {
        return text;
    }
    let end = (0..=max)
        .rev()
        .find(|&i| text.is_char_boundary(i))
        .unwrap_or(0);
    let dropped = text.len() - end;
    format!("{}\n[truncated {dropped} bytes]", &text[..end])
}

fn failure(content: String) -> ToolOutcome {
    ToolOutcome {
        content,
        is_error: true,
    }
}

impl McpTools {
    /// A tool call still running after this long fails.
    pub const DEFAULT_CALL_TIMEOUT: Duration = Duration::from_secs(300);

    /// Starting a server and listing its tools must finish within this.
    pub const CONNECT_TIMEOUT: Duration = Duration::from_secs(60);

    /// Starts every server and builds the tool list. Servers already
    /// started are shut down when a later one fails.
    pub async fn connect(specs: &[McpServerSpec]) -> Result<Self, McpToolsError> {
        Self::connect_with(specs, &[]).await
    }

    /// [`Self::connect`], with servers on a remote execution host too
    /// (#664), after the local ones.
    pub async fn connect_with(
        local: &[McpServerSpec],
        remote: &[RemoteMcpSpec],
    ) -> Result<Self, McpToolsError> {
        let mut tools = Self {
            servers: Vec::new(),
            routes: BTreeMap::new(),
            definitions: Vec::new(),
            call_timeout: Self::DEFAULT_CALL_TIMEOUT,
        };
        let endpoints: Vec<Endpoint<'_>> = local
            .iter()
            .map(Endpoint::Local)
            .chain(remote.iter().map(Endpoint::Remote))
            .collect();
        match tools.add_all(&endpoints).await {
            Ok(()) => Ok(tools),
            Err(e) => {
                tools.shutdown().await;
                Err(e)
            }
        }
    }

    async fn add_all(&mut self, specs: &[Endpoint<'_>]) -> Result<(), McpToolsError> {
        for &spec in specs {
            let timed_out = || McpToolsError::Start {
                server: spec.name().to_owned(),
                message: format!("no answer within {}s", Self::CONNECT_TIMEOUT.as_secs()),
            };
            let service = tokio::time::timeout(Self::CONNECT_TIMEOUT, start_endpoint(spec))
                .await
                .map_err(|_| timed_out())??;
            let index = self.servers.len();
            self.servers.push((spec.name().to_owned(), service));
            let definitions = tokio::time::timeout(
                Self::CONNECT_TIMEOUT,
                definitions_of(spec, &self.servers[index].1),
            )
            .await
            .map_err(|_| timed_out())??;
            for definition in definitions {
                if let Some(&other) = self.routes.get(&definition.name) {
                    return Err(McpToolsError::DuplicateTool {
                        tool: definition.name,
                        first: self.servers[other].0.clone(),
                        second: spec.name().to_owned(),
                    });
                }
                self.routes.insert(definition.name.clone(), index);
                self.definitions.push(definition);
            }
        }
        self.definitions.sort_by(|a, b| a.name.cmp(&b.name));
        Ok(())
    }

    pub fn with_call_timeout(mut self, timeout: Duration) -> Self {
        self.call_timeout = timeout;
        self
    }

    /// Calls `name` on the server named `server`, whether or not the agent
    /// was given that tool: the platform's own calls, as indexing the repo
    /// for Codebase-Memory (#185).
    pub async fn call_server(&self, server: &str, name: &str, input: &Value) -> ToolOutcome {
        let Some((_, service)) = self.servers.iter().find(|(n, _)| n == server) else {
            return failure(format!("no tool server `{server}`"));
        };
        self.call_on(server, service, name, input).await
    }

    async fn call_on(
        &self,
        server: &str,
        service: &RunningService<RoleClient, ()>,
        name: &str,
        input: &Value,
    ) -> ToolOutcome {
        let arguments = match input {
            Value::Object(map) => map.clone(),
            Value::Null => serde_json::Map::new(),
            _ => return failure(format!("the input of `{name}` must be a JSON object")),
        };
        let params = CallToolRequestParams::new(name.to_owned()).with_arguments(arguments);
        match tokio::time::timeout(self.call_timeout, service.call_tool(params)).await {
            Ok(Ok(result)) => outcome(result),
            Ok(Err(e)) => failure(format!("tool server `{server}` failed on `{name}`: {e}")),
            Err(_) => failure(format!(
                "`{name}` did not finish within {}s",
                self.call_timeout.as_secs()
            )),
        }
    }

    /// Closes every server and waits for it to exit.
    pub async fn shutdown(self) {
        for (_, service) in self.servers {
            let _ = service.cancel().await;
        }
    }
}

impl ToolExecutor for McpTools {
    fn definitions(&self) -> &[ToolDefinition] {
        &self.definitions
    }

    async fn call(&self, name: &str, input: &Value) -> ToolOutcome {
        let Some(&index) = self.routes.get(name) else {
            return failure(format!("unknown tool `{name}`"));
        };
        let (server, service) = &self.servers[index];
        self.call_on(server, service, name, input).await
    }
}

#[cfg(test)]
mod tests {
    use rmcp::model::ContentBlock;

    use super::*;

    /// #875: a reply past the cap is cut, on a character boundary, and
    /// says how much was left out.
    #[test]
    fn a_huge_reply_is_cut_with_a_marker() {
        // "é" is two bytes, so the cap falls inside a character.
        let text = format!("a{}", "é".repeat(MAX_OUTPUT_BYTES));
        let out = outcome(CallToolResult::success(vec![ContentBlock::text(
            text.clone(),
        )]));
        let (kept, marker) = out.content.rsplit_once('\n').unwrap();
        assert_eq!(kept.len(), MAX_OUTPUT_BYTES - 1);
        assert!(text.starts_with(kept));
        assert_eq!(
            marker,
            format!("[truncated {} bytes]", text.len() - kept.len())
        );
        assert!(!out.is_error);
    }

    #[test]
    fn a_reply_within_the_cap_is_kept_whole() {
        let text = "x".repeat(MAX_OUTPUT_BYTES);
        let out = outcome(CallToolResult::error(vec![ContentBlock::text(
            text.clone(),
        )]));
        assert_eq!(out.content, text);
        assert!(out.is_error);
    }
}
