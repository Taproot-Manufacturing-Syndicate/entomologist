use std::path::PathBuf;

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error(transparent)]
    StdIoError(#[from] std::io::Error),
    #[error("Error from git:\nstdout: {stdout}\nstderr: {stderr}")]
    Git { stdout: String, stderr: String },
}

#[derive(Debug)]
/// `Worktree` manages a temporary directory containing a checkout of
/// a specific branch.  The worktree is removed and pruned when the
/// `Worktree` struct is dropped.
pub struct Worktree {
    path: tempfile::TempDir,
    repo: PathBuf,
}

impl Drop for Worktree {
    fn drop(&mut self) {
        let result = std::process::Command::new("git")
            .args([
                "worktree",
                "remove",
                "--force",
                &self.path.path().to_string_lossy(),
            ])
            .current_dir(&self.repo)
            .output();
        match result {
            Err(e) => {
                println!("failed to run git: {e:#?}");
            }
            Ok(result) => {
                if !result.status.success() {
                    println!("failed to remove git worktree: {result:#?}");
                }
            }
        }
    }
}

impl Worktree {
    /// Create a new worktree in a temporary directory, check out the
    /// named git branch in it.
    ///
    /// The named branch can be modified by committing in the worktree.
    ///
    /// The worktree will be pruned and its temporary directory removed
    /// when the returned Worktree object is dropped.
    pub fn new(branch: &str) -> Result<Worktree, Error> {
        let repo = std::env::current_dir()?;
        Self::new_in(&repo, branch)
    }

    /// Create a new worktree in a temporary directory, check out the
    /// named git branch in it, operating on the repository at `repo`.
    pub fn new_in(repo: &std::path::Path, branch: &str) -> Result<Worktree, Error> {
        let path = tempfile::tempdir()?;
        let result = std::process::Command::new("git")
            .args(["worktree", "add", &path.path().to_string_lossy(), branch])
            .current_dir(repo)
            .output()?;
        if !result.status.success() {
            return Err(Error::Git {
                stdout: String::from_utf8_lossy(&result.stdout).into(),
                stderr: String::from_utf8_lossy(&result.stderr).into(),
            });
        }
        Ok(Self {
            path,
            repo: repo.to_path_buf(),
        })
    }

    /// Create a new worktree in a temporary directory, make a *detached
    /// head* checkout of the named git branch in it.
    ///
    /// The current state of the named branch can be inspected in the
    /// worktree, but any commits made will *not* be added to the branch,
    /// and will be lost when the worktree is dropped.
    ///
    /// The worktree will be pruned and its temporary directory removed
    /// when the returned Worktree object is dropped.
    pub fn new_detached(branch: &str) -> Result<Worktree, Error> {
        let repo = std::env::current_dir()?;
        Self::new_detached_in(&repo, branch)
    }

    /// Create a new worktree in a temporary directory, make a *detached
    /// head* checkout of the named git branch in it, operating on the
    /// repository at `repo`.
    pub fn new_detached_in(repo: &std::path::Path, branch: &str) -> Result<Worktree, Error> {
        let path = tempfile::tempdir()?;
        let result = std::process::Command::new("git")
            .args([
                "worktree",
                "add",
                "--detach",
                &path.path().to_string_lossy(),
                branch,
            ])
            .current_dir(repo)
            .output()?;
        if !result.status.success() {
            return Err(Error::Git {
                stdout: String::from_utf8_lossy(&result.stdout).into(),
                stderr: String::from_utf8_lossy(&result.stderr).into(),
            });
        }
        Ok(Self {
            path,
            repo: repo.to_path_buf(),
        })
    }

    pub fn path(&self) -> &std::path::Path {
        self.path.as_ref()
    }
}
