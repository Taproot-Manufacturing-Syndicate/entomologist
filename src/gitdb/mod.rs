//! gitdb is a front end that lets you access a git branch by checking
//! it out in a temporary worktree.
//!
//! This module is used internally by entomologist, the user generally
//! doesn't need to care about it or use it directly.

pub mod worktree;

use std::io::Write;

// A "Directory" is a map from String (filename) to "DirEntry" (defined
// below).
pub type Directory = std::collections::HashMap<String, DirEntry>;

// A "DirEntry" is either a "File" (which contains a Vec<u8>) or a
// "Directory" (see above).
#[derive(Debug, PartialEq)]
pub enum DirEntry {
    File(Vec<u8>),
    Directory(Directory),
}

/// GitDb checks out a git ref in detached head mode, so any changes
/// made to the worktree can **not** be committed back to the ref. This
/// makes the GitDb effectively immutable, in the sense that there's no
/// way to make lasting changes to the git ref.
#[derive(Debug)]
pub struct GitDb {
    worktree: crate::gitdb::worktree::Worktree,
}

/// GitDbMut checks out a git ref in normal (named branch) mode, so
/// any changes made to the worktree **can** be committed back to the
/// ref. This makes the GitDbMut mutable, in the sense that it can add
/// commits to the git ref.
#[derive(Debug)]
pub struct GitDbMut {
    worktree: crate::gitdb::worktree::Worktree,
}

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error(transparent)]
    StdIoError(#[from] std::io::Error),

    #[error("Error from git:\nstdout: {stdout}\nstderr: {stderr}")]
    Git { stdout: String, stderr: String },

    // The GitError is a leftover, should go away when the
    // entomologist::git module gets incorporated into entomologist::gitdb.
    #[error(transparent)]
    GitError(#[from] crate::git::GitError),

    #[error(transparent)]
    Worktree(#[from] worktree::Error),

    #[error(
        "Git repo has no HEAD, make a commit and try again (e.g. 'git commit --allow-empty -m \"I need a HEAD\"')"
    )]
    NoHead,
}

impl GitDb {
    /// Check out a git ref into an ephemeral worktree, in detached
    /// head mode.
    pub fn get(git_ref: &str) -> Result<GitDb, Error> {
        let repo = std::env::current_dir()?;
        Self::get_in(&repo, git_ref)
    }

    /// Check out a git ref into an ephemeral worktree in the repository
    /// at `repo`, in detached head mode.
    pub fn get_in(repo: &std::path::Path, git_ref: &str) -> Result<GitDb, Error> {
        ensure_branch_exists(repo, git_ref)?;
        Ok(GitDb {
            worktree: worktree::Worktree::new_detached_in(repo, git_ref)?,
        })
    }

    /// Get the path of the worktree.
    pub fn path(&self) -> &std::path::Path {
        self.worktree.path()
    }

    pub fn read_contents(&self) -> Result<Directory, Error> {
        let mut dir = read_dir(self.path())?;
        // Remove this boilerplate entry that we don't care about,
        // but that we have to create to placate git.
        dir.remove("README.md");
        Ok(dir)
    }
}

impl GitDbMut {
    /// Check out a git ref into an ephemeral worktree, in normal (named
    /// branch) mode.
    pub fn get(git_ref: &str) -> Result<GitDbMut, Error> {
        let repo = std::env::current_dir()?;
        Self::get_in(&repo, git_ref)
    }

    /// Check out a git ref into an ephemeral worktree in the repository
    /// at `repo`, in normal (named branch) mode.
    pub fn get_in(repo: &std::path::Path, git_ref: &str) -> Result<GitDbMut, Error> {
        ensure_branch_exists(repo, git_ref)?;
        Ok(GitDbMut {
            worktree: worktree::Worktree::new_in(repo, git_ref)?,
        })
    }

    /// Get the path of the worktree.
    pub fn path(&self) -> &std::path::Path {
        self.worktree.path()
    }
}

fn read_dir(path: &std::path::Path) -> Result<Directory, Error> {
    let mut contents = Directory::new();
    for direntry in path.read_dir()? {
        let direntry = direntry?;
        let k = direntry.file_name().to_string_lossy().into();
        // Don't recurse down into the .git directory, that's not
        // something the user ever stored in the GitDb.
        if k == ".git" {
            continue;
        }
        let v = if direntry.metadata()?.is_dir() {
            DirEntry::Directory(read_dir(&direntry.path())?)
        } else {
            DirEntry::File(std::fs::read(direntry.path())?)
        };
        contents.insert(k, v);
    }
    Ok(contents)
}

fn create_orphan_branch(repo: &std::path::Path, branch: &str) -> Result<(), Error> {
    // FIXME: This code currently relies on a valid HEAD ref :-(
    if !crate::git::git_branch_exists_in(repo, "HEAD")? {
        return Err(Error::NoHead);
    }

    let worktree = worktree::Worktree::new_detached_in(repo, "HEAD")?;

    // Create a new empty orphan branch in the worktree.
    let result = std::process::Command::new("git")
        .args(["switch", "--orphan", branch])
        .current_dir(worktree.path())
        .output()?;
    if !result.status.success() {
        return Err(Error::Git {
            stdout: String::from_utf8_lossy(&result.stdout).into(),
            stderr: String::from_utf8_lossy(&result.stderr).into(),
        });
    }

    // Create a README file in the new orphan branch so we can make a
    // commit here.
    let mut readme_filename = std::path::PathBuf::from(worktree.path());
    readme_filename.push("README.md");
    let mut readme = std::fs::File::create(readme_filename)?;
    write!(
        readme,
        "This branch is used by entomologist to track issues."
    )?;

    let result = std::process::Command::new("git")
        .args(["add", "README.md"])
        .current_dir(worktree.path())
        .output()?;
    if !result.status.success() {
        return Err(Error::Git {
            stdout: String::from_utf8_lossy(&result.stdout).into(),
            stderr: String::from_utf8_lossy(&result.stderr).into(),
        });
    }

    let result = std::process::Command::new("git")
        .args(["commit", "-m", "create entomologist issue branch"])
        .current_dir(worktree.path())
        .output()?;
    if !result.status.success() {
        return Err(Error::Git {
            stdout: String::from_utf8_lossy(&result.stdout).into(),
            stderr: String::from_utf8_lossy(&result.stderr).into(),
        });
    }

    Ok(())
}

fn ensure_branch_exists(repo: &std::path::Path, branch: &str) -> Result<(), Error> {
    // Check for a local branch with the specified name.
    let result = std::process::Command::new("git")
        .args(["show-ref", "--verify", "--quiet", &format!("refs/heads/{branch}")])
        .current_dir(repo)
        .output()?;
    if result.status.success() {
        return Ok(());
    }

    // Check for *any* branch with the specified name, even remote.
    let result = std::process::Command::new("git")
        .args(["show-ref", branch])
        .current_dir(repo)
        .output()?;
    match result.status.success() {
        true => {
            // Some remote has this branch, make a local branch from
            // the first one found.
            let output = String::from_utf8_lossy(&result.stdout);
            let line = output.split('\n').next().ok_or(Error::Git {
                stdout: String::from_utf8_lossy(&result.stdout).into(),
                stderr: String::from_utf8_lossy(&result.stderr).into(),
            })?;
            let remote_branch = line.split_whitespace().last().ok_or(Error::Git {
                stdout: String::from_utf8_lossy(&result.stdout).into(),
                stderr: String::from_utf8_lossy(&result.stderr).into(),
            })?;

            let result = std::process::Command::new("git")
                .args(["branch", branch, remote_branch])
                .current_dir(repo)
                .output()?;
            if !result.status.success() {
                return Err(Error::Git {
                    stdout: String::from_utf8_lossy(&result.stdout).into(),
                    stderr: String::from_utf8_lossy(&result.stderr).into(),
                });
            }
        }
        false => {
            // No remote has this branch, make an empty one locally now.
            create_orphan_branch(repo, branch)?;
        }
    }

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use pretty_assertions::assert_eq;

    fn git_remove_branch(branch: &str) -> Result<(), Error> {
        let result = std::process::Command::new("git")
            .args(["branch", "-D", branch])
            .output()?;
        if !result.status.success() {
            return Err(Error::Git {
                stdout: String::from_utf8_lossy(&result.stdout).into(),
                stderr: String::from_utf8_lossy(&result.stderr).into(),
            });
        }
        Ok(())
    }

    #[test]
    fn test_create_orphan_branch() {
        let rnd: u128 = rand::random();
        let mut branch = std::string::String::from("entomologist-test-branch-");
        branch.push_str(&format!("{:032x}", rnd));
        let cwd = std::env::current_dir().unwrap();
        create_orphan_branch(&cwd, &branch).unwrap();
        assert_eq!(crate::git::git_branch_exists(&branch).unwrap(), true);
        git_remove_branch(&branch).unwrap();
    }
}
