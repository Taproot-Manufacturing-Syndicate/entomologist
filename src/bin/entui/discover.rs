//! The `--discover` launch: the repositories under the current directory.
//!
//! The scanning itself - the walk, the worktree folding, the issue-database
//! probe - is `entomologist::discover`, and knows nothing about terminals.
//! What lives here is the part that cannot be separated from a launch: the
//! directory to scan, the report to give while it runs, and the way into the
//! ordinary multi-tab startup once there is a list of repositories to open.
//!
//! Discovery produces `entomologist::repo::Repo` values and hands them to the
//! same tab-opening path every other tab takes, so a discovered repository and
//! any other behave identically: the workspace on disk is the truth, and the
//! scan is how ent reads it.

use std::io::Write;
use std::path::{Component, Path, PathBuf};

use entomologist::repo::Repo;
use thiserror::Error;

/// What can stop a `--discover` launch before it reaches the terminal.
#[derive(Debug, Error)]
pub enum Error {
    #[error("--discover needs a current directory to scan: it could not be read ({0})")]
    NoCurrentDirectory(std::io::Error),

    #[error(
        "--discover cannot scan {0}: a path with \"..\" in it resolves outside itself, \
         and would scan directories that were not asked for"
    )]
    UnsoundScanRoot(PathBuf),
}

/// What a `--discover` scan found: the repositories to open as tabs, and how
/// many directories the walk covered to find them.
///
/// `repos` is empty exactly when the tree holds no repository with an issue
/// database in it, which is a result and not an error - the caller shows an
/// empty screen that says what was scanned, and quits on `q`.
#[derive(Debug)]
pub struct Discovered {
    pub repos: Vec<Repo>,
    pub scanned: usize,
}

/// Scan `root` - the directory entui was launched in - for repositories with an
/// issue database, calling `progress` once per directory visited.
///
/// `root` is passed in rather than read here for the same reason
/// `ViewManager::started_in` takes a working directory: the process's own
/// directory is shared by everything in the process, including its tests.
pub fn scan(root: &Path, progress: &mut dyn FnMut(&Path, usize)) -> Result<Discovered, Error> {
    // The walk has no depth limit and no ignore list, on the strength of the
    // user having asked for everything under here.  The one thing its root has
    // to guarantee is that it names the directory it appears to name: a `..`
    // resolves to somewhere else entirely once the process's own directory is
    // applied to it, and a walk that wide would not be the one that was asked
    // for.
    if root
        .components()
        .any(|component| matches!(component, Component::ParentDir))
    {
        return Err(Error::UnsoundScanRoot(root.to_path_buf()));
    }

    let discovery = entomologist::discover::discover(root, progress);
    Ok(Discovered {
        repos: discovery.repos,
        scanned: discovery.scanned,
    })
}

/// The running report a scan writes while the terminal is still the user's.
///
/// `--discover` takes over the screen only once it knows what to put on it, so
/// between the two there is a stretch of silence that a large tree can make long
/// enough to look like a hang.  This writes into that stretch: one line, saying
/// where the walk has got to and how many repositories it has found.
///
/// It is generic over its sink so the wording and the throttling are testable
/// without a terminal; `Progress::stderr` is what a real launch uses.
pub struct Progress<W: Write> {
    out: W,
    /// Rewrite the line where it stands, rather than print a new one?  Only a
    /// terminal can have its line rewritten; and a tree the size of a home
    /// directory would otherwise bury the one number the user is waiting for
    /// under a thousand lines of paths.
    in_place: bool,
    /// How often to print when the line cannot be rewritten.
    every: usize,
    /// Directories reported so far, which is what `every` counts.
    counted: usize,
}

impl Progress<std::io::Stderr> {
    /// A reporter writing to this process's stderr, rewriting its line if
    /// stderr is a terminal.
    pub fn stderr() -> Self {
        use std::io::IsTerminal;
        Self::new(std::io::stderr(), std::io::stderr().is_terminal())
    }
}

impl<W: Write> Progress<W> {
    /// A reporter on `out`.  `in_place` is the caller's assertion about whether
    /// `out` can have a line rewritten - stderr plus `IsTerminal` for a real
    /// launch, and whatever a test needs for its own sink.
    pub fn new(out: W, in_place: bool) -> Self {
        Self {
            out,
            in_place,
            every: 512,
            counted: 0,
        }
    }

    /// Report the directory the walk has just reached, with the number of
    /// repositories it has found before it.
    pub fn visited(&mut self, dir: &Path, found: usize) {
        self.counted += 1;
        let line = format!("discovering... {} ({found} found)", dir.display());
        let written = if self.in_place {
            // Back to the start of the line, then erase it, then the new one:
            // the line always reads as the place the walk has reached now.
            self.out.write_all(format!("\r\x1b[2K{line}").as_bytes())
        } else {
            // No cursor to move, so the same line cannot be revised; printing it
            // for every directory would be worse than printing it rarely.
            if self.counted % self.every == 1 {
                self.out.write_all(format!("{line}\n").as_bytes())
            } else {
                Ok(())
            }
        };
        // Progress is the one thing in this launch that must not fail the run:
        // a walk that cannot write its own progress report goes on walking
        // regardless, and the repositories it finds are the answer the user
        // came for.
        let _ = written;
    }

    /// Close the line the reporter last wrote, so that whatever the program
    /// prints next - or the shell's prompt, when it is done - starts on a line
    /// of its own instead of at the end of the progress line.
    pub fn finish(&mut self) {
        let _ = self.out.flush();
        if self.in_place {
            let _ = self.out.write_all(b"\n");
        }
    }
}

impl Progress<Vec<u8>> {
    /// Everything written so far.  The reason `Progress` is generic over its
    /// sink is so the wording, the rewriting and the throttling can be read
    /// back and asserted without a terminal; this is the reading half of that.
    pub fn written(&self) -> Vec<u8> {
        self.out.clone()
    }
}
