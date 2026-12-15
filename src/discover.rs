//! Finding the entomologist repositories that are already on disk.
//!
//! This is the only way ent learns about more than one repository at a time:
//! rather than a list of repositories someone writes down and keeps current by
//! hand, it asks the filesystem, walking a directory tree for git repositories
//! that hold an issue database, so the repositories it finds *are* the
//! workspace.  Nothing is configured and nothing is maintained; the scan runs
//! each time, over the directories that are actually there.
//!
//! The walk is deliberately blunt — no depth limit, no ignore list beyond the
//! ones spelled out on [`walk`] — because the only entry point is a flag the
//! user opts into, `--discover`, whose whole promise is "everything under
//! here".  What keeps it correct and fast is the two-stage detection: one
//! `Path::exists` per directory to find the checkouts, then one `git` probe per
//! checkout found, so a tree with a million directories costs a million `stat`s
//! and not a million process spawns.
//!
//! The walk does not descend into a git repository: the moment a directory is
//! a checkout it is recorded and the walk stops there.  Inside a repository,
//! anything that is itself a repository — a vendored checkout, a stray
//! worktree — is content, not workspace, and must not surface as its own tab;
//! stopping at the boundary also trims the scan, since a checkout's whole tree
//! is skipped once the checkout itself is found.
//!
//! The one edge that crosses a repository boundary is a submodule edge: after
//! recording a checkout, the walk reads that repository's `.gitmodules` and
//! follows every declared submodule whose checkout is actually initialized
//! (`.git` present), enqueueing it as though the walk had reached it through
//! plain directories.  A submodule so reached is itself a checkout, so it is
//! recorded and its own `.gitmodules` consulted in turn — nested submodules
//! come for free.  The net rule: the walk crosses a repository boundary only
//! along edges the parent repository itself declares, never into undeclared
//! nested repositories.  Repositories already visited are never enqueued
//! again, which is what keeps a self-referential `.gitmodules` entry from
//! looping forever.

use std::collections::{HashMap, VecDeque};
use std::path::{Path, PathBuf};
use std::process::Command;

use crate::git::{BranchLocation, repo_has_issue_branch};
use crate::repo::{DEFAULT_BRANCH, DEFAULT_REMOTE, Repo};

/// One repository found under the scan root, before worktrees are folded
/// together and before anyone has asked whether it holds an issue database.
#[derive(Debug)]
struct Candidate {
    path: PathBuf,
    /// How far below the scan root this repository sits; the root itself is 0.
    ///
    /// This is what picks the winner among the worktrees of one repository: the
    /// main worktree is the checkout someone made first and named after the
    /// repository, and every `git worktree add` of it lands somewhere deeper.
    depth: usize,
    /// The order the walk reached this directory in - shallowest first, then
    /// alphabetical within a depth.  A tie-breaker for two worktrees at the
    /// same depth, and the reason the tabs come out in a predictable order
    /// rather than in `readdir`'s.
    order: usize,
    /// The repository's shared git directory, which is the key every worktree
    /// of one repository answers with.
    common_dir: PathBuf,
}

/// What [`discover`] found: the repositories to open, and how much ground the
/// walk covered to find them.
///
/// The count is part of the result rather than only of the progress callback
/// because a caller that says "found nothing" has to be able to add "in this
/// many directories"; without it, an empty tree and a walk that never started
/// are the same message.
#[derive(Debug)]
pub struct Discovery {
    pub repos: Vec<Repo>,
    pub scanned: usize,
}

/// Walk `root` and return every repository under it that holds an issue
/// database, as the entries a tab (or a fanned-out command) is built from:
/// `path` the repository's own directory, `name` that directory's basename, and
/// the `branch`/`remote` a repository opened without either named gets.
///
/// `progress` is called once per directory visited, with that directory and the
/// number of checkouts found so far.  It is not optional and it is not a
/// nicety: the scan runs before the terminal is set up, so on a tree as large
/// as a home directory the run is otherwise a silent freeze from the user's
/// point of view.
///
/// A directory that cannot be read is skipped, and so is a checkout that cannot
/// be probed; neither fails the scan.  `--discover` offers every repository the
/// scan *can* show, and a directory tree with something unreadable in it is a
/// normal thing to find under a directory someone has been working in.
pub fn discover(root: &Path, progress: &mut dyn FnMut(&Path, usize)) -> Discovery {
    let (found, scanned) = walk(root, progress);
    let repos = dedupe(found)
        .into_iter()
        // Folded down to one checkout per repository, so that is the only
        // checkout the issue database gets probed in.
        .filter(|candidate| has_issue_database(&candidate.path))
        .map(Repo::from)
        .collect();
    Discovery { repos, scanned }
}

/// Is `repo` a repository whose issue database ent can open?
///
/// This is the same question a discovered tab asks before it opens a repo -
/// `repo_has_issue_branch`, which looks for a local ref, then a remote-tracking
/// one, and creates nothing - so the repositories discovered here are exactly
/// the tabs that will show issues.  A repository whose issue branch exists only
/// on `origin` counts for the same reason a repo with no local issue branch but
/// a remote-tracking one still opens: it is opened by the same read-only code
/// either way.
fn has_issue_database(repo: &Path) -> bool {
    matches!(
        repo_has_issue_branch(repo, DEFAULT_BRANCH, DEFAULT_REMOTE),
        Ok(BranchLocation::Local) | Ok(BranchLocation::Remote)
    )
}

/// Collect every directory under `root` that holds a git checkout, each with
/// the git directory it shares with the rest of its repository, plus the number
/// of directories visited on the way.
///
/// A directory that *is* a git repository is recorded as a candidate and then
/// left alone: the walk does not descend into it.  Whether or not it turns out
/// to hold an issue database, everything nested inside a repository is that
/// repository's own content - a vendored copy, a stray worktree - and none of
/// it is part of the workspace the user is asking for.  Stopping at the
/// repository boundary is what keeps a vendored checkout from surfacing as its
/// own tab, and is cheaper on top of it.  Repositories reached through plain
/// directories (`projects/team/repo`) are still found, because those plain
/// directories are walked as usual.
///
/// The one crossing the boundary rule allows is a declared submodule: on
/// recording a checkout the walk also enqueues every initialized submodule
/// checkout its `.gitmodules` declares (see [`submodule_paths`]), and each of
/// those is handled by the same rule in turn - recorded, followed along its own
/// declared submodules, never entered otherwise.  An uninitialized submodule -
/// declared but with no `.git` at the declared path - has nothing to show and
/// is skipped silently.
///
/// Four things keep the walk honest:
///
/// * A git checkout is a candidate but not a container - see above, with the
///   submodule-edge exception.  Because it is not entered, its `.git` is never
///   descended into either; a gitdir holds a bare repository's worth of objects
///   and refs, so walking it would spend most of the run on pack files, and
///   probing it would answer the branch question for the repository we are
///   already standing in.
/// * A directory is entered only when `read_dir` can read it, and a symlink is
///   never followed - between them these break the cycles an unbounded walk
///   through a tree of links would otherwise take forever in.
/// * Every repository - not merely every one that survives - is asked here for
///   its shared gitdir, so the checkouts of one repository can be folded into
///   one candidate before anything is probed.
fn walk(root: &Path, progress: &mut dyn FnMut(&Path, usize)) -> (Vec<Candidate>, usize) {
    let mut candidates: Vec<Candidate> = Vec::new();
    // A queue, not a stack: breadth-first plus sorted entries is what makes
    // `order` mean "shallowest first, then alphabetical within a depth".
    let mut queue: VecDeque<PathBuf> = VecDeque::new();
    queue.push_back(root.to_path_buf());
    let mut visited = 0usize;
    // Every path already enqueued along a submodule edge, resolved to a stable
    // identity (see [`visit_key`]).  The plain-directory walk cannot cycle -
    // symlinks are never followed - but a `.gitmodules` entry is an explicit
    // jump that can land anywhere, including back on a repository already seen
    // (`path = .`, or two repositories declaring each other), so each submodule
    // checkout is enqueued at most once per walk.  The scan root is seeded in,
    // so even a repository declaring itself as its own submodule turns back
    // here.
    let mut followed: std::collections::HashSet<PathBuf> =
        std::collections::HashSet::from([visit_key(root)]);

    while let Some(dir) = queue.pop_front() {
        visited += 1;
        progress(&dir, candidates.len());

        if is_checkout(&dir) {
            // This directory is a git repository, so it is recorded as a
            // candidate (when git can name its shared gitdir) and the walk
            // stops here: anything nested inside a repository is its content,
            // not the workspace, so a vendored checkout never becomes a tab.
            // A directory that is a checkout but that git cannot answer for is
            // still not descended into - it is a broken repository, but its
            // interior is content just the same.
            if let Some(common_dir) = common_dir(&dir) {
                candidates.push(Candidate {
                    depth: depth_under(&dir, root),
                    order: visited,
                    path: dir.clone(),
                    common_dir,
                });
            }
            // The one boundary crossing: the submodules this repository itself
            // declares.  Each initialized checkout is enqueued as though the
            // walk had reached it through plain directories, so it is recorded
            // and its own submodules followed by this same step - the
            // recursion into nested submodules needs no special case.
            for submodule in submodule_paths(&dir) {
                if !is_checkout(&submodule) {
                    // Declared but not initialized (or missing entirely):
                    // there is no checkout to show, so nothing to record.
                    continue;
                }
                if followed.insert(visit_key(&submodule)) {
                    queue.push_back(submodule);
                }
            }
            continue;
        }

        let Ok(entries) = std::fs::read_dir(&dir) else {
            // Unreadable, or removed from under us since its parent listed it.
            continue;
        };
        let mut subdirs: Vec<PathBuf> = entries
            .flatten()
            .filter(|entry| entry_is_a_directory(entry) && entry.file_name() != ".git")
            .map(|entry| entry.path())
            .collect();
        // `readdir` promises no ordering; sorting here is what makes the walk -
        // and so the tab order - reproducible from one run to the next.
        subdirs.sort();
        queue.extend(subdirs);
    }

    (candidates, visited)
}

/// Does `path` hold a git checkout?
///
/// The cheap half of the detection, and the half that runs once per directory:
/// one `stat` instead of one `git` process.  A `.git` *file* counts too,
/// because that is how a linked worktree and a submodule mark their checkouts -
/// `git worktree add` and `git submodule` both leave a file naming the real
/// gitdir in place of a directory.
fn is_checkout(path: &Path) -> bool {
    path.join(".git").exists()
}

/// The submodule checkouts `repo` declares, as paths relative to `repo`'s root
/// joined onto it.  Existence is *not* checked here; the caller decides what an
/// uninitialized entry is worth.
///
/// The authoritative list is the parent's `.gitmodules`, and rather than parse
/// that INI-shaped file by hand the enumeration asks git itself:
/// `git config -f .gitmodules --get-regexp '^submodule\..*\.path$'`, which
/// answers with one `<key>\n<value>` record per `submodule.<name>.path` entry.
/// The `-z` flag matters twice over: values come back raw, so a declared path
/// containing spaces or quotes survives intact (without `-z` the output is
/// whitespace-separated and quoting-dependent), and a `path` entry with no
/// checkout at it - the uninitialized case - still shows up here, where the
/// caller can test it.  A repository with no `.gitmodules`, or one with no
/// `path` entries in it, answers with a non-zero exit and no output: not an
/// error, just no edges to follow.
fn submodule_paths(repo: &Path) -> Vec<PathBuf> {
    let output = match Command::new("git")
        .arg("-C")
        .arg(repo)
        .args([
            "config",
            "-z",
            "-f",
            ".gitmodules",
            "--get-regexp",
            r"^submodule\..*\.path$",
        ])
        .output()
    {
        Ok(output) => output,
        Err(_) => return Vec::new(),
    };
    if !output.status.success() {
        return Vec::new();
    }
    let mut paths = Vec::new();
    for record in output.stdout.split(|byte| *byte == 0) {
        if record.is_empty() {
            continue; // the trailing split past the last NUL
        }
        // Each record is `<key>\n<value>`; split on the *first* newline, which
        // is the one between key and value - config keys cannot hold one, so
        // any later newline belongs to the path itself.
        let Some(separator) = record.iter().position(|byte| *byte == b'\n') else {
            continue;
        };
        let Some(relative) = os_str_from_bytes(&record[separator + 1..]) else {
            continue;
        };
        // `.gitmodules` paths are relative to the repository root, which `-C`
        // fixed to be `repo`.
        paths.push(repo.join(relative));
    }
    paths
}

/// Reinterpret a NUL-delimited config value as an OS string.  On unix paths are
/// arbitrary bytes, so nothing can fail; elsewhere git's output is taken as
/// UTF-8 and an answer that is not is skipped rather than guessed at.
#[cfg(unix)]
fn os_str_from_bytes(bytes: &[u8]) -> Option<&std::ffi::OsStr> {
    use std::os::unix::ffi::OsStrExt;
    Some(std::ffi::OsStr::from_bytes(bytes))
}

#[cfg(not(unix))]
fn os_str_from_bytes(bytes: &[u8]) -> Option<&std::ffi::OsStr> {
    std::str::from_utf8(bytes).ok().map(std::ffi::OsStr::new)
}

/// The stable identity of `path` for cycle detection across submodule edges.
///
/// Symlinked submodule directories, and the same repository reached through
/// two spelling, must land on one key - so the path is resolved with
/// `canonicalize` first.  A path that cannot be resolved (a dangling symlink,
/// say) falls back to absolutizing it, and only then to itself; a key that is
/// merely pessimistic still terminates the walk, which is all the guard is for.
fn visit_key(path: &Path) -> PathBuf {
    std::fs::canonicalize(path)
        .or_else(|_| std::path::absolute(path))
        .unwrap_or_else(|_| path.to_path_buf())
}

/// A directory worth descending into - and only a real one: `DirEntry`'s file
/// type comes from `lstat`, so a symlink to a directory reads as a symlink and
/// is left alone, which is what keeps the walk inside the tree it started in.
fn entry_is_a_directory(entry: &std::fs::DirEntry) -> bool {
    entry.file_type().is_ok_and(|file_type| file_type.is_dir())
}

/// The git directory `repo` shares with every other worktree of its repository,
/// absolute, or `None` when `git` cannot answer for that directory at all.
///
/// This is the identity of a repository, and the only question that separates
/// two checkouts of the same one: the main worktree reports its own `.git`, and
/// every linked worktree reports that same directory instead of the `.git` file
/// inside it.  `--path-format=absolute` keeps the answer independent of the
/// directory `git` ran in, so two checkouts reached by different paths still
/// land on one key.
fn common_dir(repo: &Path) -> Option<PathBuf> {
    let output = Command::new("git")
        .arg("-C")
        .arg(repo)
        .args(["rev-parse", "--path-format=absolute", "--git-common-dir"])
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }
    let stdout = String::from_utf8_lossy(&output.stdout);
    let answered = stdout.lines().find(|line| !line.trim().is_empty())?;
    let shared = Path::new(answered.trim());
    // Belt and braces: the flag asks for an absolute path, and a git that
    // answered relatively would otherwise key one repository twice.
    if shared.is_absolute() {
        Some(shared.to_path_buf())
    } else {
        std::path::absolute(repo.join(shared)).ok()
    }
}

/// How many components deep below `root` `path` sits: `root` itself is 0, a
/// child of it is 1.
fn depth_under(path: &Path, root: &Path) -> usize {
    path.strip_prefix(root).unwrap_or(path).components().count()
}

/// Fold the checkouts of one repository into the single candidate that gets the
/// tab - the shallowest, so the main worktree wins over any worktree added from
/// it - and put the survivors in the order the walk found them.
fn dedupe(candidates: Vec<Candidate>) -> Vec<Candidate> {
    let mut by_repository: HashMap<PathBuf, Candidate> = HashMap::new();
    for candidate in candidates {
        match by_repository.entry(candidate.common_dir.clone()) {
            std::collections::hash_map::Entry::Vacant(slot) => {
                slot.insert(candidate);
            }
            std::collections::hash_map::Entry::Occupied(mut slot) => {
                if (candidate.depth, candidate.order) < (slot.get().depth, slot.get().order) {
                    slot.insert(candidate);
                }
            }
        }
    }

    let mut kept: Vec<Candidate> = by_repository.into_values().collect();
    kept.sort_by_key(|candidate| (candidate.depth, candidate.order));
    kept
}

impl From<Candidate> for Repo {
    /// Describe a found checkout as a [`Repo`], with the two defaults a repo
    /// opened without a branch or remote named gets.
    ///
    /// Nothing here disambiguates names: two repositories whose directories
    /// share a basename get two tabs that share a label.  It is left alone on
    /// purpose - the scan reports what it found, and a tab with the right path
    /// and a repeated label beats a repository that was quietly dropped.
    fn from(candidate: Candidate) -> Repo {
        let name = candidate
            .path
            .file_name()
            .unwrap_or_default()
            .to_string_lossy()
            .into_owned();
        Repo {
            path: candidate.path,
            name,
            branch: DEFAULT_BRANCH.to_string(),
            remote: DEFAULT_REMOTE.to_string(),
        }
    }
}

#[cfg(test)]
mod tests;
