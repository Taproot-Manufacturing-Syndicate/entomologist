//! Tests for `ent --discover` / `ent --repo`, driving the real `ent` binary.
//!
//! `--discover` replaced `-c/--collection`: there is no manifest any more, so
//! these tests lay repositories out as sibling directories under a parent and
//! point `ent` at the parent.  The scan that turns the parent into a repo list
//! is what is under test here, from the outside.
//!
//! These helpers live here rather than in tests/common/mod.rs because that
//! module is built around the process CWD, and nothing in a multi-repo test
//! may depend on the CWD: every git and ent command below runs with an
//! explicit `current_dir` inside a tempdir, so no test can reach the
//! repository it is being run from.
//!
//! `--discover` and `--repo` are mode selectors, declared on the top-level
//! command rather than on a subcommand, so they are written *before* the
//! subcommand: `ent --discover --repo alpha list`.  A flag that follows the
//! subcommand belongs to that subcommand, and `list --repo alpha` is therefore
//! a parse error rather than a second spelling.  `repo_flag_requires_discover`
//! and `mode_selector_flags_are_rejected_after_the_subcommand` pin that rule
//! down from both sides.

use std::path::{Path, PathBuf};
use std::process::Output;

const BRANCH: &str = "entomologist-data";

/// Run git with an explicit working directory, and assert it succeeded.
fn git(cwd: &Path, args: &[&str]) -> Output {
    let output = run_git(cwd, args);
    assert!(
        output.status.success(),
        "git {args:?} failed in {}:\nstdout: {}\nstderr: {}",
        cwd.display(),
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr),
    );
    output
}

/// Like `git()`, but hands back the Output whatever its exit status.
fn run_git(cwd: &Path, args: &[&str]) -> Output {
    std::process::Command::new("git")
        .args(args)
        .current_dir(cwd)
        .output()
        .unwrap()
}

/// A scratch git repo with its own bare `origin` remote and a valid HEAD, and
/// an empty `main` commit so the repo can carry a child issue.
///
/// The remote deliberately lives *outside* the scan directory - in its own
/// tempdir - because a bare repository reads as a git repo to the scan, and a
/// remote that got scanned would show up as a repository of its own.
///
/// A `TestRepo` never owns the directory it lives in: [`TestRepo::new`] hands
/// the caller the tempdir that owns it, and [`TestRepo::in_parent`] leaves
/// `parent` with the caller.  Naming the owner at the call site is what keeps
/// "keep this directory alive for as long as the repo is used" a visible
/// obligation; held as an owned-or-borrowed field instead, it was an obligation
/// nothing in the type or the code could show.
struct TestRepo {
    path: PathBuf,
    remote: tempfile::TempDir,
}

impl TestRepo {
    /// A repo in its own tempdir, with a bare remote elsewhere.  The returned
    /// `TempDir` owns the repository's directory and must outlive the repo, so
    /// it is returned rather than hidden inside it.
    fn new() -> (tempfile::TempDir, TestRepo) {
        let work = tempfile::tempdir().unwrap();
        let path = work.path().to_path_buf();
        let remote = Self::init(&path);
        (work, TestRepo { path, remote })
    }

    /// A committed repo at `parent/name`, *without* owning `parent` - so a scan
    /// of `parent` finds it beside whatever else lives there.  The caller must
    /// keep `parent` alive for as long as this repo is used.
    fn in_parent(parent: &Path, name: &str) -> TestRepo {
        let path = parent.join(name);
        std::fs::create_dir_all(&path).unwrap();
        let remote = Self::init(&path);
        TestRepo { path, remote }
    }

    /// `git init` `path` with a remote and a valid HEAD; returns the remote
    /// tempdir the caller must keep alive.
    fn init(path: &Path) -> tempfile::TempDir {
        let remote = tempfile::tempdir().unwrap();
        git(remote.path(), &["init", "--bare", "-q", "."]);

        git(path, &["init", "-q", "-b", "main", "."]);
        git(path, &["config", "user.name", "Test Person"]);
        git(path, &["config", "user.email", "test@example.com"]);
        git(
            path,
            &["remote", "add", "origin", &remote.path().display().to_string()],
        );
        git(path, &["commit", "-q", "--allow-empty", "-m", "I need a HEAD"]);

        remote
    }

    fn path(&self) -> &Path {
        &self.path
    }

    fn remote_path(&self) -> &Path {
        self.remote.path()
    }

    /// The basename of the repo's directory, which is the name a discovered tab
    /// and the `== name ==` header show.
    fn dir_name(&self) -> String {
        self.path()
            .file_name()
            .unwrap()
            .to_string_lossy()
            .into_owned()
    }

    fn has_ref(&self, r: &str) -> bool {
        run_git(self.path(), &["show-ref", "--verify", "--quiet", r])
            .status
            .success()
    }

    fn remote_has_ref(&self, r: &str) -> bool {
        run_git(self.remote_path(), &["show-ref", "--verify", "--quiet", r])
            .status
            .success()
    }

    fn commit_count(&self, branch: &str) -> usize {
        let out = git(self.path(), &["rev-list", "--count", branch]);
        String::from_utf8_lossy(&out.stdout).trim().parse().unwrap()
    }

    /// Create the issue branch (via the repo-scoped API, which auto-creates
    /// it) and add an issue to it, so the scan finds this repo.  Returns the
    /// new issue's id.
    fn add_issue(&self, description: &str) -> String {
        let issues = entomologist::IssuesMut::new_from_git_in(self.path(), BRANCH).unwrap();
        entomologist::Issue::new(issues.path(), &Some(description.to_string()))
            .unwrap()
            .id
    }
}

/// Copy the issue directory `issue_id` from `from`'s issue branch into
/// `to`'s, so both repos carry the same issue id.  Issue ids are directory
/// names, so nothing stops two repos from holding the same id.
fn copy_issue(from: &TestRepo, to: &TestRepo, issue_id: &str) {
    // Issue directories live on the issue branch, not in either working
    // tree, so check both branches out and copy between them.
    let holder = tempfile::tempdir().unwrap();
    let from_wt = holder.path().join("from");
    let to_wt = holder.path().join("to");

    for (repo, wt) in [(from, &from_wt), (to, &to_wt)] {
        git(
            repo.path(),
            &["worktree", "add", "-q", &wt.display().to_string(), BRANCH],
        );
    }

    copy_dir(&from_wt.join(issue_id), &to_wt.join(issue_id));
    git(&to_wt, &["add", issue_id]);
    git(&to_wt, &["commit", "-q", "-m", "duplicate issue id"]);

    git(
        from.path(),
        &["worktree", "remove", "--force", &from_wt.display().to_string()],
    );
    git(
        to.path(),
        &["worktree", "remove", "--force", &to_wt.display().to_string()],
    );
}

fn copy_dir(from: &Path, to: &Path) {
    std::fs::create_dir_all(to).unwrap();
    for entry in std::fs::read_dir(from).unwrap() {
        let entry = entry.unwrap();
        let dest = to.join(entry.file_name());
        if entry.file_type().unwrap().is_dir() {
            copy_dir(&entry.path(), &dest);
        } else {
            std::fs::copy(entry.path(), dest).unwrap();
        }
    }
}

/// Run the `ent` binary under test.  `cwd` is always explicit, so a test can
/// never act on the repository the tests are being run from.
fn ent(cwd: &Path, args: &[&str]) -> Output {
    std::process::Command::new(env!("CARGO_BIN_EXE_ent"))
        .args(args)
        .current_dir(cwd)
        .output()
        .unwrap()
}

fn out(output: &Output) -> String {
    String::from_utf8_lossy(&output.stdout).into_owned()
}

fn err(output: &Output) -> String {
    String::from_utf8_lossy(&output.stderr).into_owned()
}

fn both(output: &Output) -> String {
    format!("{}{}", out(output), err(output))
}

/// `ent --discover DIR list` walks `DIR`, opens one section per repository that
/// has an issue database, and skips - without creating one in - the repositories
/// and directories that do not.
#[test]
fn discover_spans_repos_under_a_directory() {
    let parent = tempfile::tempdir().unwrap();
    let alpha = TestRepo::in_parent(parent.path(), "alpha");
    let beta = TestRepo::in_parent(parent.path(), "beta");
    let id_alpha = alpha.add_issue("issue in alpha");
    let id_beta = beta.add_issue("issue in beta");

    // A git repo with no issue database, and an ordinary directory: neither is
    // offered, and the scan must not create a database in the former.
    let empty = TestRepo::in_parent(parent.path(), "no-issues");
    assert!(
        !empty.has_ref("refs/heads/entomologist-data"),
        "the fixture must start with no issue branch",
    );
    std::fs::create_dir_all(parent.path().join("notes")).unwrap();

    let output = ent(parent.path(), &["--discover", "list"]);
    assert!(output.status.success(), "{}", err(&output));
    let stdout = out(&output);

    // Both repos with issues are listed, under a header naming each one.
    assert!(stdout.contains(&format!("== {} ==", alpha.dir_name())), "{stdout}");
    assert!(stdout.contains(&format!("== {} ==", beta.dir_name())), "{stdout}");
    assert!(stdout.contains(&id_alpha), "{stdout}");
    assert!(stdout.contains(&id_beta), "{stdout}");

    // The repo with no database and the plain directory are not listed at all.
    assert!(
        !stdout.contains(&format!("== {} ==", empty.dir_name())),
        "a repo with no database is skipped: {stdout}",
    );
    assert!(!stdout.contains("== notes =="), "{stdout}");

    // And skipping the branch-less repo did not create one: that is the whole
    // point of the scan's read-only probe.
    assert!(
        !empty.has_ref("refs/heads/entomologist-data"),
        "discovery must not create an issue branch",
    );
}

/// The repositories a scan found are presented in a stable order - by path - so
/// the same directory tree gives the same run every time.
#[test]
fn discover_orders_repos_by_path() {
    let parent = tempfile::tempdir().unwrap();
    let gamma = TestRepo::in_parent(parent.path(), "gamma");
    let alpha = TestRepo::in_parent(parent.path(), "alpha");
    let beta = TestRepo::in_parent(parent.path(), "beta");
    alpha.add_issue("issue in alpha");
    beta.add_issue("issue in beta");
    gamma.add_issue("issue in gamma");

    let stdout = out(&ent(parent.path(), &["--discover", "list"]));
    let alpha_at = stdout
        .find(&format!("== {} ==", alpha.dir_name()))
        .expect("alpha listed");
    let beta_at = stdout
        .find(&format!("== {} ==", beta.dir_name()))
        .expect("beta listed");
    let gamma_at = stdout
        .find(&format!("== {} ==", gamma.dir_name()))
        .expect("gamma listed");
    assert!(
        alpha_at < beta_at && beta_at < gamma_at,
        "repos must be listed in path order: {stdout}",
    );
}

/// `--discover` scans the working directory: the repositories it finds are the
/// ones under wherever `ent` was run from.  There is no `--discover DIR` form -
/// a bare directory token would collide with the subcommand - so scanning
/// somewhere else means running `ent` from there.
#[test]
fn discover_scans_the_working_directory() {
    let parent = tempfile::tempdir().unwrap();
    let alpha = TestRepo::in_parent(parent.path(), "alpha");
    let beta = TestRepo::in_parent(parent.path(), "beta");
    let id_alpha = alpha.add_issue("issue in alpha");
    let id_beta = beta.add_issue("issue in beta");

    // Run from the parent: both repos are seen.
    let stdout = out(&ent(parent.path(), &["--discover", "list"]));
    assert!(stdout.contains(&id_alpha) && stdout.contains(&id_beta), "{stdout}");
}

/// A write command across a multi-repo discovery is refused, and says which
/// repos it could have written to.
#[test]
fn discover_write_requires_repo_when_several_repos() {
    let parent = tempfile::tempdir().unwrap();
    let alpha = TestRepo::in_parent(parent.path(), "alpha");
    let beta = TestRepo::in_parent(parent.path(), "beta");
    alpha.add_issue("issue in alpha");
    beta.add_issue("issue in beta");
    let before_alpha = alpha.commit_count(BRANCH);
    let before_beta = beta.commit_count(BRANCH);

    let output = ent(parent.path(), &["--discover", "new", "an unwritten issue"]);

    assert!(!output.status.success(), "the write must be refused");
    let stderr = err(&output);
    assert!(stderr.contains("--repo"), "{stderr}");
    assert!(stderr.contains(&alpha.dir_name()), "{stderr}");
    assert!(stderr.contains(&beta.dir_name()), "{stderr}");

    // Neither repo was written to.
    assert_eq!(alpha.commit_count(BRANCH), before_alpha);
    assert_eq!(beta.commit_count(BRANCH), before_beta);
}

/// When the scan finds exactly one repo there is no choice to make, so a write
/// does not need `--repo`.
#[test]
fn discover_with_one_repo_needs_no_repo_flag() {
    let parent = tempfile::tempdir().unwrap();
    let alpha = TestRepo::in_parent(parent.path(), "alpha");
    alpha.add_issue("an issue that makes it discoverable");
    // A second repo with no database is skipped by the scan, so this is still a
    // one-repo discovery.
    let empty = TestRepo::in_parent(parent.path(), "no-issues");
    assert!(!empty.has_ref("refs/heads/entomologist-data"));

    let output = ent(parent.path(), &["--discover", "new", "one repo, no ambiguity"]);
    assert!(output.status.success(), "{}", err(&output));
    assert!(out(&output).contains("created new issue"));

    let stdout = out(&ent(parent.path(), &["--discover", "list"]));
    assert!(stdout.contains("one repo, no ambiguity"), "{stdout}");
    assert!(!stdout.contains("== no-issues =="), "{stdout}");
}

/// `--repo` sends a write to exactly one repo, and also scopes a read.
#[test]
fn discover_repo_flag_routes_the_write() {
    let parent = tempfile::tempdir().unwrap();
    let alpha = TestRepo::in_parent(parent.path(), "alpha");
    let beta = TestRepo::in_parent(parent.path(), "beta");
    alpha.add_issue("issue in alpha");
    beta.add_issue("issue in beta");
    let before_alpha = alpha.commit_count(BRANCH);
    let before_beta = beta.commit_count(BRANCH);

    let output = ent(
        parent.path(),
        &[
            "--discover",
            "--repo",
            &beta.dir_name(),
            "new",
            "written only into beta",
        ],
    );
    assert!(output.status.success(), "{}", err(&output));
    assert_eq!(beta.commit_count(BRANCH), before_beta + 1);
    assert_eq!(alpha.commit_count(BRANCH), before_alpha);

    let output = ent(
        parent.path(),
        &["--discover", "--repo", &alpha.dir_name(), "list"],
    );
    assert!(output.status.success(), "{}", err(&output));
    let stdout = out(&output);
    assert!(stdout.contains(&alpha.dir_name()), "{stdout}");
    assert!(!stdout.contains(&beta.dir_name()), "{stdout}");
}

/// A read-only command finds its issue in whichever repo holds it.
#[test]
fn discover_read_finds_the_issue_across_repos() {
    let parent = tempfile::tempdir().unwrap();
    let alpha = TestRepo::in_parent(parent.path(), "alpha");
    let beta = TestRepo::in_parent(parent.path(), "beta");
    let id_alpha = alpha.add_issue("issue in alpha");
    let id_beta = beta.add_issue("issue in beta");

    for (id, expected) in [(&id_alpha, &alpha), (&id_beta, &beta)] {
        let output = ent(parent.path(), &["--discover", "show", id]);
        assert!(output.status.success(), "{}", err(&output));
        assert!(
            out(&output).starts_with(&format!("{}: issue {id}", expected.dir_name())),
            "{}",
            out(&output),
        );
    }

    let output = ent(
        parent.path(),
        &["--discover", "show", "00000000000000000000000000000000"],
    );
    assert!(!output.status.success());
    assert!(
        err(&output).contains("not found in the discovered repositories"),
        "{}",
        err(&output),
    );
}

/// Two repos can hold the same issue id, so a read of an ambiguous id must be
/// refused rather than guessed, and `--repo` must settle it.
#[test]
fn discover_ambiguous_issue_id_is_refused() {
    let parent = tempfile::tempdir().unwrap();
    let alpha = TestRepo::in_parent(parent.path(), "alpha");
    let beta = TestRepo::in_parent(parent.path(), "beta");
    let id_alpha = alpha.add_issue("issue in alpha");
    beta.add_issue("issue in beta");
    copy_issue(&alpha, &beta, &id_alpha);

    for read_only in [
        vec!["show", id_alpha.as_str()],
        vec!["state", id_alpha.as_str()],
        vec!["tag", id_alpha.as_str()],
        vec!["done-time", id_alpha.as_str()],
    ] {
        let mut args = vec!["--discover"];
        args.extend(read_only.iter().copied());
        let output = ent(parent.path(), &args);
        assert!(!output.status.success(), "ent {args:?} => {}", both(&output));
        let stderr = err(&output);
        assert!(stderr.contains("--repo"), "ent {args:?} => {stderr}");
        assert!(stderr.contains(&alpha.dir_name()), "ent {args:?} => {stderr}");
        assert!(stderr.contains(&beta.dir_name()), "ent {args:?} => {stderr}");
    }

    // Naming a repo settles it, even for a write.
    let output = ent(
        parent.path(),
        &[
            "--discover",
            "--repo",
            &beta.dir_name(),
            "state",
            &id_alpha,
            "done",
        ],
    );
    assert!(output.status.success(), "{}", err(&output));

    let issues = entomologist::Issues::new_from_git_in(beta.path(), BRANCH).unwrap();
    assert_eq!(
        issues.get_issue(&id_alpha).unwrap().state,
        entomologist::State::Done,
    );
    let issues = entomologist::Issues::new_from_git_in(alpha.path(), BRANCH).unwrap();
    assert_eq!(
        issues.get_issue(&id_alpha).unwrap().state,
        entomologist::State::New,
        "the write must not have touched the other repo",
    );
}

/// `sync` fans out over every discovered repo, and one repo's failure neither
/// stops the others nor turns into a success exit status.
#[test]
fn discover_sync_fans_out_and_survives_a_bad_repo() {
    let parent = tempfile::tempdir().unwrap();
    let alpha = TestRepo::in_parent(parent.path(), "alpha");
    let beta = TestRepo::in_parent(parent.path(), "beta");
    alpha.add_issue("issue in alpha");
    beta.add_issue("issue in beta");
    for repo in [&alpha, &beta] {
        assert!(!repo.remote_has_ref("refs/heads/entomologist-data"));
    }

    let output = ent(parent.path(), &["--discover", "sync"]);
    assert!(output.status.success(), "{}", err(&output));
    for repo in [&alpha, &beta] {
        assert!(
            repo.remote_has_ref("refs/heads/entomologist-data"),
            "{} received no push",
            repo.dir_name(),
        );
    }

    // Break beta's remote: alpha must still sync, and the exit status must
    // still report that something failed.
    git(
        beta.path(),
        &[
            "remote",
            "set-url",
            "origin",
            &beta.remote_path().join("gone").display().to_string(),
        ],
    );
    let output = ent(parent.path(), &["--discover", "sync"]);
    assert!(!output.status.success());
    let combined = both(&output);
    assert!(combined.contains(&alpha.dir_name()), "{combined}");
    assert!(combined.contains(&beta.dir_name()), "{combined}");
}

/// A scan that finds no repository with an issue database is an error naming the
/// directory it looked in - not a silent success that looks like an empty repo -
/// and it does not fall back to reaching into whatever the process happens to be
/// sitting in.
#[test]
fn discover_of_a_directory_with_no_repos_is_an_error_naming_it() {
    let parent = tempfile::tempdir().unwrap();
    let output = ent(parent.path(), &["--discover", "list"]);
    assert!(!output.status.success(), "{}", both(&output));
    let combined = both(&output);
    assert!(combined.contains("no repository"), "{combined}");
    assert!(combined.contains(&parent.path().display().to_string()), "{combined}");
    assert!(!combined.contains("New:"), "it must not have read some other repo:\n{combined}");
}

/// `--repo` is meaningless without `--discover`: it names one repository out of
/// the set a scan produces, and without the scan there is no set.  Saying so is
/// a usage error (exit status 2) that names `--discover` as the missing half,
/// and not a silent fallback to whatever repository `ent` happens to be run in -
/// the failure mode a quietly-ignored `--repo` would have left.
#[test]
fn repo_flag_requires_discover() {
    let (_work, repo) = TestRepo::new();
    let id = repo.add_issue("issue in repo");
    let name = repo.dir_name();

    for args in [
        vec!["--repo", name.as_str(), "list"],
        vec!["-r", name.as_str(), "list"],
        vec!["--repo", name.as_str(), "new", "an issue"],
    ] {
        let output = ent(repo.path(), &args);
        assert_eq!(
            output.status.code(),
            Some(2),
            "ent {args:?} => stdout: {} stderr: {}",
            out(&output),
            err(&output),
        );
        let stderr = err(&output);
        assert!(stderr.contains("--discover"), "ent {args:?} => {stderr}");
        assert!(
            stderr.contains("--repo"),
            "the error should also name the flag that was wrong: ent {args:?} => {stderr}",
        );
        assert!(
            !out(&output).contains(&id),
            "a rejected --repo must not have read the current directory's repo: ent {args:?}",
        );
    }

    // The same commands with `--discover` are accepted, so the rejections above
    // are about the missing flag and not about `--repo` being broken.
    let output = ent(repo.path(), &["--discover", "--repo", name.as_str(), "list"]);
    assert!(output.status.success(), "{}", err(&output));
    assert!(out(&output).contains(&id));

    // Adding `--issues-branch` must not open a way through.  clap drops a
    // `requires` requirement when the required argument conflicts with something
    // the user typed, so `--repo`'s need for `--discover` would be dropped here
    // (`--discover` would fix the clash but cannot be added), and `--repo` would
    // parse, go unread, and the command would quietly run on the current
    // directory instead - which is the one failure mode the whole check exists
    // to prevent.  `--repo` therefore conflicts with `--issues-branch` in its own
    // right; this is what pins that down.
    let output = ent(
        repo.path(),
        &["--repo", name.as_str(), "--issues-branch", "other", "list"],
    );
    assert_eq!(output.status.code(), Some(2), "{}", both(&output));
    let stderr = err(&output);
    assert!(
        stderr.contains("--repo") && stderr.contains("--issues-branch"),
        "{stderr}",
    );
    assert!(!out(&output).contains(&id), "{stderr}");
}

/// `--discover` and `--repo` are declared on the top-level command, so they are
/// mode selectors and belong before the subcommand.  Written after it they are
/// arguments of the subcommand, which does not define them, and clap says so
/// rather than quietly treating them as the mode selectors they were meant to
/// be.
///
/// This is a deliberate narrowing.  While both flags were `global` they parsed
/// after the subcommand as well, and `--repo`'s `requires` could not be declared
/// because clap checked it against the subcommand's own matches, where
/// `--discover` is not visible - so a working `ent --discover list --repo alpha`
/// had to be rejected.  Neither flag is on `main` yet, so there was no spelling
/// to preserve, and the single position is what buys the declarative check.
#[test]
fn mode_selector_flags_are_rejected_after_the_subcommand() {
    let parent = tempfile::tempdir().unwrap();
    let alpha = TestRepo::in_parent(parent.path(), "alpha");
    let id = alpha.add_issue("issue in alpha");
    let name = alpha.dir_name();

    for args in [
        vec!["list", "--discover"],
        vec!["list", "--repo", name.as_str()],
        vec!["show", id.as_str(), "--repo", name.as_str()],
        vec!["new", "an issue", "-r", name.as_str()],
    ] {
        let output = ent(parent.path(), &args);
        assert_eq!(
            output.status.code(),
            Some(2),
            "ent {args:?} => stdout: {} stderr: {}",
            out(&output),
            err(&output),
        );
        let stderr = err(&output);
        let flag = args.iter().find(|a| a.starts_with('-')).unwrap();
        assert!(
            stderr.contains("unexpected argument") && stderr.contains(flag),
            "ent {args:?} => {stderr}",
        );
    }

    // The preceding form of each of those still works, so what changed is the
    // position and not the flag.
    for args in [
        vec!["--discover", "list"],
        vec!["--discover", "--repo", name.as_str(), "list"],
        vec!["--discover", "-r", name.as_str(), "show", id.as_str()],
    ] {
        let output = ent(parent.path(), &args);
        assert!(output.status.success(), "ent {args:?} => {}", err(&output));
    }
}

/// `--discover` gives every repository its own default issue branch, so
/// `--issues-branch` would be a second answer to "which branch holds the
/// issues"; the two are refused together rather than one being quietly preferred.
///
/// The trap this pins down is `--issues-branch`'s `default_value`: clap's
/// conflict check looks only at what was actually typed, so the default does not
/// make every plain `--discover` invocation self-contradictory.  Both halves of
/// that are asserted here, because either one failing quietly turns into
/// "--discover stopped working" or "--issues-branch is ignored".
#[test]
fn discover_and_issues_branch_are_refused_together() {
    let parent = tempfile::tempdir().unwrap();
    let alpha = TestRepo::in_parent(parent.path(), "alpha");
    let id = alpha.add_issue("issue in alpha");

    // Typing it, in either spelling and either order, is a usage error that
    // names both flags.
    for args in [
        vec!["--discover", "--issues-branch", "other", "list"],
        vec!["--discover", "-b", "other", "list"],
        vec!["-b", "other", "--discover", "list"],
    ] {
        let output = ent(parent.path(), &args);
        assert_eq!(
            output.status.code(),
            Some(2),
            "ent {args:?} => stdout: {} stderr: {}",
            out(&output),
            err(&output),
        );
        let stderr = err(&output);
        assert!(
            stderr.contains("--discover") && stderr.contains("--issues-branch"),
            "ent {args:?} => {stderr}",
        );
    }

    // Not typing it is not a conflict: `--discover` on its own still runs, on
    // each repository's own default branch.
    let output = ent(parent.path(), &["--discover", "list"]);
    assert!(output.status.success(), "{}", err(&output));
    assert!(out(&output).contains(&id));

    // ...and `--issues-branch` on its own, without a scan, still selects the
    // branch it always selected.
    let output = ent(alpha.path(), &["--issues-branch", BRANCH, "list"]);
    assert!(output.status.success(), "{}", err(&output));
    assert!(out(&output).contains(&id));

    // Naming the default value explicitly is still *typing* the flag, so it is
    // refused like any other value.  A check that compared the parsed value
    // against the default instead of looking at what was passed would accept
    // this one, which is the whole reason it is pinned here.
    let output = ent(parent.path(), &["--discover", "-b", BRANCH, "list"]);
    assert_eq!(output.status.code(), Some(2), "{}", both(&output));
}

/// Without `--discover`, ent still works on the repo it is run in, and prints
/// no per-repo headers - discovery is the only thing that turns the view into a
/// scan.
#[test]
fn no_discover_flag_keeps_single_repo_behavior() {
    let parent = tempfile::tempdir().unwrap();
    let alpha = TestRepo::in_parent(parent.path(), "alpha");
    let beta = TestRepo::in_parent(parent.path(), "beta");
    let id_alpha = alpha.add_issue("issue in alpha");
    let id_beta = beta.add_issue("issue in beta");

    // Only `--discover` turns multi-repo mode on.
    let output = ent(alpha.path(), &["list"]);
    assert!(output.status.success(), "{}", err(&output));
    let stdout = out(&output);
    assert!(stdout.contains(&id_alpha), "{stdout}");
    assert!(!stdout.contains(&id_beta), "{stdout}");
    assert!(!stdout.contains("=="), "no per-repo headers: {stdout}");

    let stdout = out(&ent(beta.path(), &["list"]));
    assert!(stdout.contains(&id_beta), "{stdout}");
    assert!(!stdout.contains(&id_alpha), "{stdout}");

    // A repo with no issue branch still gets one created for it, which is how
    // ent has always behaved outside discovery.
    let fresh = TestRepo::in_parent(parent.path(), "fresh");
    assert!(!fresh.has_ref("refs/heads/entomologist-data"));
    let output = ent(fresh.path(), &["list"]);
    assert!(output.status.success(), "{}", err(&output));
    assert!(fresh.has_ref("refs/heads/entomologist-data"));

    // ...and adding `--discover` really is what changes the view.
    let stdout = out(&ent(parent.path(), &["--discover", "list"]));
    assert!(stdout.contains(&id_alpha) && stdout.contains(&id_beta), "{stdout}");
    assert!(stdout.contains(&beta.dir_name()), "{stdout}");
}
