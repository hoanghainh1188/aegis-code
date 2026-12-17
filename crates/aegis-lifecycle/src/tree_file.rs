//! Reading a file of a job's tree (#903). The tree holds what the repo
//! committed and what code run by the gate wrote, so a path in it may be a
//! symlink to anywhere on the host (`x -> /proc/self/environ`). A file is
//! read only when it is still inside the tree once links are resolved, is
//! a regular file, and is no larger than its caller allows; the same rule
//! as [`aegis_aci::Workspace::resolve`] on the agent's side.

use std::io::Read;
use std::path::{Component, Path, PathBuf};

/// A source file, manifest or lockfile the lifecycle reads to check or
/// carry what the agent did.
pub(crate) const MAX_TREE_FILE_BYTES: u64 = 16 * 1024 * 1024;

/// A coverage report the gate's coverage step wrote.
pub(crate) const MAX_REPORT_BYTES: u64 = 64 * 1024 * 1024;

/// Why a file of the tree was not read.
#[derive(Debug)]
pub(crate) enum TreeReadError {
    /// No such file (a dangling link too).
    NotFound,
    /// The path, or a link on it, leads out of the tree or into `.git`.
    Outside,
    /// Not a regular file: a directory, a FIFO, a device.
    NotFile,
    /// Larger than the caller allows.
    TooLarge {
        limit: u64,
    },
    /// Not UTF-8.
    NotText,
    Io(std::io::Error),
}

impl std::fmt::Display for TreeReadError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::NotFound => write!(f, "no such file"),
            Self::Outside => write!(f, "it leads outside the repository"),
            Self::NotFile => write!(f, "not a regular file"),
            Self::TooLarge { limit } => write!(f, "larger than {limit} bytes"),
            Self::NotText => write!(f, "not UTF-8 text"),
            Self::Io(e) => write!(f, "{e}"),
        }
    }
}

/// `path` has only plain names (no `..`, no root, no prefix) and none of
/// them is `.git`.
fn plain_inside(path: &Path) -> bool {
    path.components().all(|c| match c {
        Component::CurDir => true,
        Component::Normal(name) => !name.eq_ignore_ascii_case(".git"),
        _ => false,
    })
}

/// Where `rel` (relative to `tree`) really is, if that is a regular file
/// inside `tree`.
fn resolve(tree: &Path, rel: &Path) -> Result<PathBuf, TreeReadError> {
    if rel.as_os_str().is_empty() || rel.is_absolute() || !plain_inside(rel) {
        return Err(TreeReadError::Outside);
    }
    let root = tree.canonicalize().map_err(TreeReadError::Io)?;
    let real = tree.join(rel).canonicalize().map_err(|e| match e.kind() {
        std::io::ErrorKind::NotFound => TreeReadError::NotFound,
        _ => TreeReadError::Io(e),
    })?;
    match real.strip_prefix(&root) {
        Ok(inside) if !inside.as_os_str().is_empty() && plain_inside(inside) => {}
        _ => return Err(TreeReadError::Outside),
    }
    // Checked before opening: opening a FIFO for reading waits for a writer.
    let meta = std::fs::metadata(&real).map_err(TreeReadError::Io)?;
    if !meta.is_file() {
        return Err(TreeReadError::NotFile);
    }
    Ok(real)
}

/// The bytes of `rel`, a file of `tree`, at most `max_bytes` of them.
pub(crate) fn read_bytes_in_tree(
    tree: &Path,
    rel: &Path,
    max_bytes: u64,
) -> Result<Vec<u8>, TreeReadError> {
    let real = resolve(tree, rel)?;
    let file = std::fs::File::open(&real).map_err(TreeReadError::Io)?;
    let mut bytes = Vec::new();
    file.take(max_bytes.saturating_add(1))
        .read_to_end(&mut bytes)
        .map_err(TreeReadError::Io)?;
    if bytes.len() as u64 > max_bytes {
        return Err(TreeReadError::TooLarge { limit: max_bytes });
    }
    Ok(bytes)
}

/// The text of `rel`, a file of `tree`, at most `max_bytes` long.
pub(crate) fn read_in_tree(
    tree: &Path,
    rel: impl AsRef<Path>,
    max_bytes: u64,
) -> Result<String, TreeReadError> {
    let bytes = read_bytes_in_tree(tree, rel.as_ref(), max_bytes)?;
    String::from_utf8(bytes).map_err(|_| TreeReadError::NotText)
}

/// [`read_in_tree`] for a path found under `tree` (an absolute path, as
/// [`aegis_lang::find_reports`] gives).
pub(crate) fn read_found_in_tree(
    tree: &Path,
    found: &Path,
    max_bytes: u64,
) -> Result<String, TreeReadError> {
    let rel = found
        .strip_prefix(tree)
        .map_err(|_| TreeReadError::Outside)?;
    read_in_tree(tree, rel, max_bytes)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A directory holding `tree/`, removed when dropped.
    struct Dir(PathBuf);

    impl Drop for Dir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    impl Dir {
        fn path(&self) -> &Path {
            &self.0
        }
    }

    fn tree(name: &str) -> (Dir, PathBuf) {
        let dir =
            std::env::temp_dir().join(format!("aegis-tree-file-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let tree = dir.join("tree");
        std::fs::create_dir_all(&tree).unwrap();
        (Dir(dir), tree)
    }

    #[test]
    fn reads_a_file_of_the_tree_and_a_link_that_stays_inside() {
        let (_dir, tree) = tree("inside");
        std::fs::create_dir(tree.join("src")).unwrap();
        std::fs::write(tree.join("src/a.rs"), "fn a() {}\n").unwrap();
        std::os::unix::fs::symlink("src/a.rs", tree.join("alias.rs")).unwrap();
        assert_eq!(read_in_tree(&tree, "src/a.rs", 100).unwrap(), "fn a() {}\n");
        assert_eq!(read_in_tree(&tree, "alias.rs", 100).unwrap(), "fn a() {}\n");
    }

    #[test]
    fn refuses_a_link_out_of_the_tree() {
        let (dir, tree) = tree("outside");
        std::fs::write(dir.path().join("secret.txt"), "TOKEN=x").unwrap();
        std::os::unix::fs::symlink(dir.path().join("secret.txt"), tree.join("leak")).unwrap();
        std::os::unix::fs::symlink("..", tree.join("up")).unwrap();
        assert!(matches!(
            read_in_tree(&tree, "leak", 100),
            Err(TreeReadError::Outside)
        ));
        assert!(matches!(
            read_in_tree(&tree, "up/secret.txt", 100),
            Err(TreeReadError::Outside)
        ));
        assert!(matches!(
            read_in_tree(&tree, "../secret.txt", 100),
            Err(TreeReadError::Outside)
        ));
    }

    #[test]
    fn refuses_git_a_directory_a_fifo_and_a_file_too_large() {
        let (_dir, tree) = tree("refused");
        std::fs::create_dir(tree.join(".git")).unwrap();
        std::fs::write(tree.join(".git/config"), "[core]").unwrap();
        std::os::unix::fs::symlink(".git/config", tree.join("cfg")).unwrap();
        std::fs::create_dir(tree.join("dir")).unwrap();
        std::fs::write(tree.join("big"), "x".repeat(11)).unwrap();
        let fifo = tree.join("pipe");
        assert!(
            std::process::Command::new("mkfifo")
                .arg(&fifo)
                .status()
                .unwrap()
                .success()
        );
        assert!(matches!(
            read_in_tree(&tree, ".git/config", 100),
            Err(TreeReadError::Outside)
        ));
        assert!(matches!(
            read_in_tree(&tree, "cfg", 100),
            Err(TreeReadError::Outside)
        ));
        assert!(matches!(
            read_in_tree(&tree, "dir", 100),
            Err(TreeReadError::NotFile)
        ));
        assert!(matches!(
            read_in_tree(&tree, "pipe", 100),
            Err(TreeReadError::NotFile)
        ));
        assert!(matches!(
            read_in_tree(&tree, "big", 10),
            Err(TreeReadError::TooLarge { limit: 10 })
        ));
        assert_eq!(read_in_tree(&tree, "big", 11).unwrap().len(), 11);
        assert!(matches!(
            read_in_tree(&tree, "missing", 10),
            Err(TreeReadError::NotFound)
        ));
    }
}
