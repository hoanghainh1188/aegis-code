//! Commits exactly the tree the gate checked and pushes it to the agent
//! branch.
//!
//! Nothing of the repo's own git config is read: the commit and the push
//! run in a fresh git dir that only borrows the repo's objects
//! (`objects/info/alternates`), with no global or system config. So a
//! `url.*.insteadOf`, proxy, extra header or credential helper planted in
//! the repo cannot redirect the push or see the token. The token goes in
//! an HTTP header through git's environment, never in argv or a URL, and
//! only an `agent/*` ref is ever pushed.

use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::{Duration, Instant};

use crate::{AgentBranch, PrError};

/// A push or delete still running after this long is killed.
const NETWORK_TIMEOUT: Duration = Duration::from_secs(120);

/// Kept from this process: proxies and CA settings a network may need.
const INHERITED_ENV: &[&str] = &[
    "PATH",
    "HTTPS_PROXY",
    "https_proxy",
    "NO_PROXY",
    "no_proxy",
    "SSL_CERT_FILE",
    "SSL_CERT_DIR",
];

/// Name and email on the agent's commits.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Identity {
    pub name: String,
    pub email: String,
}

/// Where the agent's branch is pushed: the fork over HTTPS, or a local
/// bare repo (tests, dry runs). Built only through the checked
/// constructors.
#[derive(Clone, PartialEq, Eq)]
pub struct Remote {
    url: String,
    token: Option<String>,
    /// Who the token is sent as.
    user: &'static str,
}

/// Never the token (ADR 0017 §3): only whether there is one.
impl std::fmt::Debug for Remote {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Remote")
            .field("url", &self.url)
            .field("token", &self.token.as_ref().map(|_| "…"))
            .field("user", &self.user)
            .finish()
    }
}

fn plain_name(s: &str) -> bool {
    !s.is_empty()
        && s != "."
        && s != ".."
        && s.chars()
            .all(|c| c.is_ascii_alphanumeric() || "-_.".contains(c))
}

fn plain_host(s: &str) -> bool {
    !s.is_empty()
        && s.chars()
            .all(|c| c.is_ascii_alphanumeric() || "-.".contains(c))
        && !s.starts_with(['-', '.'])
}

impl Remote {
    /// `https://<host>/<owner>/<repo>.git`, pushed with `token`.
    pub fn https(host: &str, owner: &str, repo: &str, token: &str) -> Result<Self, PrError> {
        if !plain_host(host) || !plain_name(owner) || !plain_name(repo) {
            return Err(PrError::InvalidRemote(format!("{host}/{owner}/{repo}")));
        }
        Ok(Self {
            url: format!("https://{host}/{owner}/{repo}.git"),
            token: Some(token.to_owned()),
            user: GITHUB_USER,
        })
    }

    /// `https://<host>/<group/sub/project>.git` on GitLab (#252), pushed
    /// with `token`.
    pub fn gitlab(host: &str, project: &str, token: &str) -> Result<Self, PrError> {
        let parts: Vec<&str> = project.split('/').collect();
        let plain_path = (2..=crate::gitlab::MAX_PATH_PARTS).contains(&parts.len())
            && parts.iter().all(|p| plain_name(p));
        if !plain_host(host) || !plain_path {
            return Err(PrError::InvalidRemote(format!("{host}/{project}")));
        }
        Ok(Self {
            url: format!("https://{host}/{project}.git"),
            token: Some(token.to_owned()),
            user: GITLAB_USER,
        })
    }

    /// `https://<host>/<workspace>/<repo>.git` on Bitbucket Cloud (#634),
    /// pushed with `token`.
    pub fn bitbucket(
        host: &str,
        workspace: &str,
        repo: &str,
        token: &str,
    ) -> Result<Self, PrError> {
        if !plain_host(host) || !plain_name(workspace) || !plain_name(repo) {
            return Err(PrError::InvalidRemote(format!("{host}/{workspace}/{repo}")));
        }
        Ok(Self {
            url: format!("https://{host}/{workspace}/{repo}.git"),
            token: Some(token.to_owned()),
            user: BITBUCKET_USER,
        })
    }

    /// `<root>/scm/<project>/<repo>.git` on Bitbucket Data Center (#635),
    /// `root` its web root (`https://<host>[/<context>]`), pushed with
    /// `token` as a bearer token.
    pub fn bitbucket_data_center(
        root: &str,
        project: &str,
        repo: &str,
        token: &str,
    ) -> Result<Self, PrError> {
        let refused = || PrError::InvalidRemote(format!("{root}/scm/{project}/{repo}"));
        let rest = root.strip_prefix("https://").ok_or_else(refused)?;
        let mut parts = rest.split('/');
        let host = parts.next().unwrap_or_default();
        let context: Vec<&str> = parts.collect();
        if !plain_host(host)
            || !context.iter().all(|p| plain_name(p))
            || !plain_name(project)
            || !plain_name(repo)
        {
            return Err(refused());
        }
        Ok(Self {
            url: format!("{root}/scm/{project}/{repo}.git"),
            token: Some(token.to_owned()),
            user: BEARER_USER,
        })
    }

    /// `<collection>/<project>/_git/<repo>` on Azure DevOps (#636),
    /// `collection` the organization or collection URL
    /// (`https://dev.azure.com/<org>`, `https://<host>/tfs/<collection>`),
    /// pushed with `token` (see [`AZURE_DEVOPS_USER`]).
    pub fn azure_devops(
        collection: &str,
        project: &str,
        repo: &str,
        token: &str,
    ) -> Result<Self, PrError> {
        let refused = || PrError::InvalidRemote(format!("{collection}/{project}/_git/{repo}"));
        let rest = collection.strip_prefix("https://").ok_or_else(refused)?;
        let mut parts = rest.split('/');
        let host = parts.next().unwrap_or_default();
        let context: Vec<&str> = parts.collect();
        if !plain_host(host)
            || !context.iter().all(|p| plain_name(p))
            || !crate::azure_name(project)
            || !crate::azure_name(repo)
        {
            return Err(refused());
        }
        Ok(Self {
            url: format!(
                "{collection}/{}/_git/{}",
                crate::azure_segment(project),
                crate::azure_segment(repo)
            ),
            token: Some(token.to_owned()),
            user: AZURE_DEVOPS_USER,
        })
    }

    /// A bare repo on this machine; no token is sent.
    pub fn local(path: &Path) -> Result<Self, PrError> {
        let path = path
            .canonicalize()
            .map_err(|e| PrError::InvalidRemote(format!("{}: {e}", path.display())))?;
        Ok(Self {
            url: format!("file://{}", path.display()),
            token: None,
            user: GITHUB_USER,
        })
    }

    pub fn url(&self) -> &str {
        &self.url
    }

    /// The user and token git sends to this remote, to push to or fetch
    /// from it; none for a local one.
    pub fn credentials(&self) -> Option<(&'static str, &str)> {
        self.token.as_deref().map(|t| (self.user, t))
    }
}

/// Environment that makes git send `token` as an `Authorization` header
/// over HTTP, for that call only, with no credential helper asked: the
/// token is never in argv, a URL or a config file.
pub fn token_env(token: &str) -> [(&'static str, String); 5] {
    token_env_as(GITHUB_USER, token)
}

/// The user GitHub takes with a token over HTTPS.
pub const GITHUB_USER: &str = "x-access-token";
/// The user GitLab takes with a personal, project or group access token
/// over HTTPS (#252).
pub const GITLAB_USER: &str = "oauth2";
/// The user Bitbucket Cloud takes with a repository, project or workspace
/// access token over HTTPS (#634).
pub const BITBUCKET_USER: &str = "x-token-auth";

/// Not a user: Bitbucket Data Center takes an HTTP access token as a
/// bearer token, from git too (#635). No user name can be it.
pub const BEARER_USER: &str = "<bearer>";

/// Not a user: Azure DevOps (#636) takes a personal access token as Basic
/// auth and a Microsoft Entra access token (a JWT) as a bearer token;
/// which one a token is decides how it is sent ([`is_entra_token`]).
pub const AZURE_DEVOPS_USER: &str = "<azure-devops>";

/// Whether `token` is a Microsoft Entra access token: a JWT, three
/// base64url parts. A personal access token has no dot.
pub fn is_entra_token(token: &str) -> bool {
    let parts: Vec<&str> = token.split('.').collect();
    parts.len() == 3
        && parts.iter().all(|p| {
            !p.is_empty()
                && p.chars()
                    .all(|c| c.is_ascii_alphanumeric() || "-_".contains(c))
        })
}

/// [`token_env`] for `user`: [`GITHUB_USER`], [`GITLAB_USER`] or
/// [`BITBUCKET_USER`], sent with the token as Basic auth; for
/// [`BEARER_USER`], the token alone as a bearer token; for
/// [`AZURE_DEVOPS_USER`], either, by the token.
pub fn token_env_as(user: &str, token: &str) -> [(&'static str, String); 5] {
    let header = match user {
        BEARER_USER => format!("Authorization: Bearer {token}"),
        AZURE_DEVOPS_USER if is_entra_token(token) => format!("Authorization: Bearer {token}"),
        // Azure DevOps takes any user name with a personal access token.
        AZURE_DEVOPS_USER => format!(
            "Authorization: Basic {}",
            base64(format!("aegis:{token}").as_bytes())
        ),
        _ => format!(
            "Authorization: Basic {}",
            base64(format!("{user}:{token}").as_bytes())
        ),
    };
    [
        ("GIT_CONFIG_COUNT", "2".into()),
        ("GIT_CONFIG_KEY_0", "http.extraHeader".into()),
        ("GIT_CONFIG_VALUE_0", header),
        ("GIT_CONFIG_KEY_1", "credential.helper".into()),
        ("GIT_CONFIG_VALUE_1", String::new()),
    ]
}

fn base64(bytes: &[u8]) -> String {
    const ABC: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::new();
    for chunk in bytes.chunks(3) {
        let b = [
            chunk[0],
            *chunk.get(1).unwrap_or(&0),
            *chunk.get(2).unwrap_or(&0),
        ];
        let n = (u32::from(b[0]) << 16) | (u32::from(b[1]) << 8) | u32::from(b[2]);
        for i in 0..4 {
            if i <= chunk.len() {
                out.push(ABC[((n >> (18 - 6 * i)) & 63) as usize] as char);
            } else {
                out.push('=');
            }
        }
    }
    out
}

/// A git dir of our own that sees the repo's objects and nothing else.
pub(crate) struct Staging {
    dir: PathBuf,
}

impl Staging {
    pub fn new(repo: &Path) -> Result<Self, PrError> {
        let objects = {
            let out = Command::new("git")
                .env_clear()
                .envs(std::env::var_os("PATH").map(|p| ("PATH", p)))
                .env("GIT_CONFIG_GLOBAL", "/dev/null")
                .env("GIT_CONFIG_NOSYSTEM", "1")
                .arg("-C")
                .arg(repo)
                .args(["rev-parse", "--path-format=absolute", "--git-common-dir"])
                .output()
                .map_err(|e| git_error("rev-parse", e.to_string()))?;
            if !out.status.success() {
                return Err(git_error("rev-parse", stderr_of(&out.stderr)));
            }
            PathBuf::from(String::from_utf8_lossy(&out.stdout).trim()).join("objects")
        };
        static NEXT: AtomicU32 = AtomicU32::new(0);
        let dir = std::env::temp_dir().join(format!(
            "aegis-pr-staging-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        let staging = Self { dir };
        staging.run(&["init", "--quiet", "--bare"], None, None)?;
        let alternates = staging.dir.join("objects/info/alternates");
        std::fs::write(&alternates, format!("{}\n", objects.display()))
            .map_err(|e| git_error("alternates", e.to_string()))?;
        Ok(staging)
    }

    fn command(&self, args: &[&str]) -> Command {
        let mut c = Command::new("git");
        c.env_clear()
            .envs(
                INHERITED_ENV
                    .iter()
                    .filter_map(|k| Some((*k, std::env::var_os(k)?))),
            )
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("GIT_TERMINAL_PROMPT", "0")
            .env("GIT_DIR", &self.dir)
            .args(["-c", "core.hooksPath=/dev/null"])
            .args(args);
        c
    }

    /// Runs git here; `stdin` is fed to it, `auth` (user, token) becomes
    /// an `Authorization` header for this call only.
    fn run(
        &self,
        args: &[&str],
        stdin: Option<&str>,
        auth: Option<(&str, &str)>,
    ) -> Result<String, PrError> {
        let what = args.first().copied().unwrap_or("git");
        let mut c = self.command(args);
        if let Some((user, token)) = auth {
            c.envs(token_env_as(user, token));
        }
        let mut child = c
            .stdin(if stdin.is_some() {
                Stdio::piped()
            } else {
                Stdio::null()
            })
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|e| git_error(what, e.to_string()))?;
        if let (Some(text), Some(mut pipe)) = (stdin, child.stdin.take()) {
            // git may exit early; its stderr then says why.
            let _ = pipe.write_all(text.as_bytes());
        }
        let started = Instant::now();
        let status = loop {
            if let Some(status) = child
                .try_wait()
                .map_err(|e| git_error(what, e.to_string()))?
            {
                break status;
            }
            if started.elapsed() > NETWORK_TIMEOUT {
                let _ = child.kill();
                let _ = child.wait();
                return Err(git_error(what, "timed out".into()));
            }
            std::thread::sleep(Duration::from_millis(50));
        };
        let read = |pipe: Option<&mut dyn Read>| {
            let mut buf = Vec::new();
            if let Some(p) = pipe {
                let _ = p.read_to_end(&mut buf);
            }
            buf
        };
        let stdout = read(child.stdout.as_mut().map(|p| p as &mut dyn Read));
        let stderr = read(child.stderr.as_mut().map(|p| p as &mut dyn Read));
        if status.success() {
            Ok(String::from_utf8_lossy(&stdout).trim().to_owned())
        } else {
            Err(git_error(what, stderr_of(&stderr)))
        }
    }
}

impl Drop for Staging {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

fn stderr_of(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes).trim().to_owned()
}

/// Errors name the git command only, never its arguments (the URL).
fn git_error(what: &str, message: String) -> PrError {
    PrError::Git {
        args: what.to_owned(),
        message,
    }
}

/// A commit of `tree` on top of `parent`, with `message`.
pub fn commit_tree(
    staging: &Staging,
    tree: &str,
    parent: &str,
    message: &str,
    who: &Identity,
) -> Result<String, PrError> {
    let mut args = vec!["commit-tree", tree, "-p", parent, "-F", "-"];
    let name = format!("user.name={}", who.name);
    let email = format!("user.email={}", who.email);
    let mut prefix = vec!["-c", name.as_str(), "-c", email.as_str()];
    prefix.append(&mut args);
    staging.run(&prefix, Some(message), None)
}

/// Pushes `commit` to `branch`. Fails if the branch already exists there
/// with other commits.
pub fn push(
    staging: &Staging,
    remote: &Remote,
    branch: &AgentBranch,
    commit: &str,
) -> Result<(), PrError> {
    push_ref(staging, remote, &branch.full_ref(), commit)
}

/// `commit` to `full_ref`; callers only pass `agent/*` and `eval/*` refs.
pub fn push_ref(
    staging: &Staging,
    remote: &Remote,
    full_ref: &str,
    commit: &str,
) -> Result<(), PrError> {
    let refspec = format!("{commit}:{full_ref}");
    let args = ["push", "--porcelain", remote.url.as_str(), refspec.as_str()];
    staging.run(&args, None, remote.credentials()).map(drop)
}

/// Moves `branch` to `commit` only while it still points at `expected`
/// (#702): a rebase of the agent's own branch, which a person or another
/// job who pushed since is not overwritten by.
pub fn force_with_lease(
    staging: &Staging,
    remote: &Remote,
    branch: &AgentBranch,
    commit: &str,
    expected: &str,
) -> Result<(), PrError> {
    let full = branch.full_ref();
    let lease = format!("--force-with-lease={full}:{expected}");
    let refspec = format!("{commit}:{full}");
    let args = [
        "push",
        "--porcelain",
        lease.as_str(),
        remote.url.as_str(),
        refspec.as_str(),
    ];
    staging.run(&args, None, remote.credentials()).map(drop)
}

/// Removes `branch` only while it still points at `commit`, so a branch a
/// person has since pushed to is left alone.
pub fn delete(
    staging: &Staging,
    remote: &Remote,
    branch: &AgentBranch,
    commit: &str,
) -> Result<(), PrError> {
    let full = branch.full_ref();
    let lease = format!("--force-with-lease={full}:{commit}");
    let refspec = format!(":{full}");
    let args = [
        "push",
        "--porcelain",
        lease.as_str(),
        remote.url.as_str(),
        refspec.as_str(),
    ];
    staging.run(&args, None, remote.credentials()).map(drop)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn base64_matches_the_standard_alphabet() {
        assert_eq!(base64(b""), "");
        assert_eq!(base64(b"f"), "Zg==");
        assert_eq!(base64(b"fo"), "Zm8=");
        assert_eq!(base64(b"foo"), "Zm9v");
        assert_eq!(base64(b"x-access-token:abc"), "eC1hY2Nlc3MtdG9rZW46YWJj");
    }

    #[test]
    fn a_gitlab_remote_is_its_project_path_and_sends_the_token_as_oauth2() {
        let r = Remote::gitlab("gitlab.example.com", "acme/platform/app", "t").unwrap();
        assert_eq!(r.url(), "https://gitlab.example.com/acme/platform/app.git");
        assert_eq!(r.credentials(), Some(("oauth2", "t")));
        for project in ["app", "acme/../app", "acme//app", "--upload-pack=x/app"] {
            assert!(
                Remote::gitlab("gitlab.com", project, "t").is_err(),
                "{project}"
            );
        }
        let header = &token_env_as(GITLAB_USER, "t")[2].1;
        assert_eq!(
            header,
            &format!("Authorization: Basic {}", base64(b"oauth2:t"))
        );
        assert_eq!(
            Remote::https("github.com", "me", "app", "t")
                .unwrap()
                .credentials(),
            Some(("x-access-token", "t"))
        );
    }

    #[test]
    fn a_data_center_remote_is_under_scm_and_sends_a_bearer_token() {
        for root in ["https://git.acme.example", "https://acme.example/bitbucket"] {
            let r = Remote::bitbucket_data_center(root, "PAY", "cart", "t").unwrap();
            assert_eq!(r.url(), format!("{root}/scm/PAY/cart.git"));
            assert_eq!(r.credentials(), Some((BEARER_USER, "t")));
        }
        for (root, project) in [
            ("http://git.acme.example", "PAY"),
            ("https://git.acme.example/../x", "PAY"),
            ("https://git.acme.example", "~me"),
            ("https://evil.com/a b", "PAY"),
        ] {
            assert!(
                Remote::bitbucket_data_center(root, project, "cart", "t").is_err(),
                "{root} {project}"
            );
        }
        assert_eq!(
            token_env_as(BEARER_USER, "t")[2].1,
            "Authorization: Bearer t"
        );
    }

    #[test]
    fn an_azure_remote_sends_a_pat_as_basic_and_an_entra_token_as_bearer() {
        for root in [
            "https://dev.azure.com/acme",
            "https://tfs.acme.example/tfs/Main",
        ] {
            let r = Remote::azure_devops(root, "Shop", "cart", "t").unwrap();
            assert_eq!(r.url(), format!("{root}/Shop/_git/cart"));
            assert_eq!(r.credentials(), Some((AZURE_DEVOPS_USER, "t")));
            let spaced = Remote::azure_devops(root, "My Shop", "cart", "t").unwrap();
            assert_eq!(spaced.url(), format!("{root}/My%20Shop/_git/cart"));
        }
        for (root, project) in [
            ("http://dev.azure.com/acme", "Shop"),
            ("https://dev.azure.com/../x", "Shop"),
            ("https://dev.azure.com/acme", "My/Shop"),
            ("https://dev.azure.com/acme", "My..Shop"),
        ] {
            assert!(
                Remote::azure_devops(root, project, "cart", "t").is_err(),
                "{root} {project}"
            );
        }
        assert_eq!(
            token_env_as(AZURE_DEVOPS_USER, "pat")[2].1,
            format!("Authorization: Basic {}", base64(b"aegis:pat"))
        );
        assert_eq!(
            token_env_as(AZURE_DEVOPS_USER, "eyJh.eyJz.c2ln")[2].1,
            "Authorization: Bearer eyJh.eyJz.c2ln"
        );
        assert!(!is_entra_token("a.b"));
        assert!(!is_entra_token("a..b"));
    }

    #[test]
    fn remotes_are_https_to_a_plain_repo_name() {
        let r = Remote::https("github.com", "me", "typst", "t").unwrap();
        assert_eq!(r.url(), "https://github.com/me/typst.git");
        for (host, owner, repo) in [
            ("github.com", "me/../x", "typst"),
            ("github.com", "--exec=x", "typst"),
            ("evil.com/github.com", "me", "typst"),
            ("", "me", "typst"),
            ("github.com", "me", ".."),
        ] {
            assert!(
                Remote::https(host, owner, repo, "t").is_err(),
                "{host}/{owner}/{repo}"
            );
        }
    }
}
