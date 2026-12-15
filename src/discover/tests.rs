//! Tests for the discovery scan.
//!
//! Every fixture is a real git repository in a real tempdir, because the whole
//! point of the scan is the answer `git` gives about a directory - which
//! checkout shares which gitdir, and which of them has an issue branch.  The
//! issue branches are made with the library's own API, the same call a tab
//! makes, so a branch the fixtures create is a branch discovery can find.

use std::path::{Path, PathBuf};

use super::*;

const BRANCH: &str = DEFAULT_BRANCH;

// --- fixtures -------------------------------------------------------------

/// Run git in `cwd`, panicking with its output if it fails.
fn git(cwd: &Path, args: &[&str]) {
    let output = std::process::Command::new("git")
        .args(args)
        .current_dir(cwd)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "git {args:?} failed in {}:\nstdout: {}\nstderr: {}",
        cwd.display(),
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr),
    );
}

/// A scratch git repository at `root/name`, with a commit, and configured
/// enough to commit an issue to a new branch.
fn checkout(root: &Path, name: &str) -> PathBuf {
    let path = root.join(name);
    std::fs::create_dir_all(&path).unwrap();
    git(&path, &["init", "-q", "-b", "main", "."]);
    git(&path, &["config", "user.name", "Test Person"]);
    git(&path, &["config", "user.email", "test@example.com"]);
    git(
        &path,
        &["commit", "-q", "--allow-empty", "-m", "I need a HEAD"],
    );
    path
}

/// Give `repo` an issue branch holding one issue, the way the library does when
/// a repo is opened for writing.
fn add_issue_branch(repo: &Path) {
    let issues = crate::IssuesMut::new_from_git_in(repo, BRANCH).unwrap();
    crate::Issue::new(issues.path(), &Some(String::from("a discovered issue"))).unwrap();
}

/// A repository at `root/name` *with* an issue database.
fn discovered_repo(root: &Path, name: &str) -> PathBuf {
    let path = checkout(root, name);
    add_issue_branch(&path);
    path
}

/// A repository at `root/name` whose issue branch exists only on `origin`, as
/// it does in a fresh clone that has fetched but never written an issue.  The
/// repository it was cloned from lives in `elsewhere`, outside the tree under
/// test, so the scan sees the clone and nothing else.
fn remote_only_repo(root: &Path, elsewhere: &Path, name: &str) -> PathBuf {
    let source = discovered_repo(elsewhere, &format!("{name}-source"));
    let path = checkout(root, name);
    git(
        &path,
        &["remote", "add", "origin", &source.to_string_lossy()],
    );
    git(
        &path,
        &[
            "fetch",
            "-q",
            "origin",
            &format!("+refs/heads/{BRANCH}:refs/remotes/origin/{BRANCH}"),
        ],
    );
    path
}

/// A linked worktree of `main` at `root/name`, checked out detached so it does
/// not have to claim a branch of its own.
fn worktree_of(root: &Path, name: &str, main: &Path) -> PathBuf {
    let path = root.join(name);
    git(
        main,
        &[
            "worktree",
            "add",
            "--detach",
            &path.to_string_lossy(),
            "HEAD",
        ],
    );
    path
}

/// Run the scan over a throwaway root, with the progress callback silenced.
fn discover_silently(root: &Path) -> Discovery {
    discover(root, &mut |_dir, _found| {})
}

/// The repositories the scan found, as `<depth>/<name>` paths relative to
/// `root` - so a test can name the whole result in one line, and so a result
/// that found the same repo twice shows up as a duplicate rather than hiding in
/// a set.
fn found(root: &Path, discovery: &Discovery) -> Vec<String> {
    discovery
        .repos
        .iter()
        .map(|repo| {
            repo.path
                .strip_prefix(root)
                .unwrap_or(&repo.path)
                .to_string_lossy()
                .replace('\\', "/")
        })
        .collect()
}

// --- what the scan finds --------------------------------------------------

/// The one thing `--discover` promises: a repository with an issue database
/// under the scan root becomes a tab, named by its own directory and opened on
/// the default branch and remote.  Nothing about the tab is supplied by the
/// user - the scan reads the repository itself, so there is nothing to get
/// wrong in a description of it.
#[test]
fn a_repo_with_an_issue_branch_is_found() {
    let root = tempfile::tempdir().unwrap();
    let alpha = discovered_repo(root.path(), "alpha");

    let discovery = discover_silently(root.path());

    assert_eq!(found(root.path(), &discovery), vec!["alpha"]);
    let repo = &discovery.repos[0];
    assert_eq!(repo.path, alpha);
    assert_eq!(repo.name, "alpha");
    assert_eq!(repo.branch, BRANCH);
    assert_eq!(repo.remote, DEFAULT_REMOTE);
}

/// A repository with no issue database is not offered.  This is the same probe
/// a discovered tab runs before opening, so a discovered repository is never a
/// tab that would have said "no issue database" - and, like that probe, the
/// scan must not create the branch to make the answer yes.
#[test]
fn a_repo_without_an_issue_branch_is_ignored() {
    let root = tempfile::tempdir().unwrap();
    let bare = checkout(root.path(), "no-issues");
    discovered_repo(root.path(), "alpha");

    let discovery = discover_silently(root.path());

    assert_eq!(found(root.path(), &discovery), vec!["alpha"]);
    assert_eq!(
        repo_has_issue_branch(&bare, BRANCH, DEFAULT_REMOTE).unwrap(),
        BranchLocation::Missing,
        "looking must not have created the branch",
    );
}

/// An issue branch that exists only as `origin/entomologist-data` still counts,
/// because that is what the tab-open probe accepts too.  What the tab then does
/// with it - read-only, no local branch - is the same as for any repository
/// whose issue branch is only on the remote, and discovery does not invent a
/// second answer.
#[test]
fn a_repo_whose_issue_branch_is_only_on_the_remote_is_found() {
    let root = tempfile::tempdir().unwrap();
    let outside = tempfile::tempdir().unwrap();
    let only_remote = remote_only_repo(root.path(), outside.path(), "cloned");

    assert_eq!(
        repo_has_issue_branch(&only_remote, BRANCH, DEFAULT_REMOTE).unwrap(),
        BranchLocation::Remote,
        "the fixture has the branch on origin and nowhere else",
    );
    assert_eq!(
        found(root.path(), &discover_silently(root.path())),
        vec!["cloned"]
    );
}

/// Repositories reached through *plain* directories are found at any depth, and
/// every one of them is a tab: the scan has no depth limit, because the flag
/// that runs it says "everything under here".  `projects` and `projects/team`
/// are ordinary directories, not repositories, so the walk passes straight
/// through them to the repositories below - the repository-boundary rule stops
/// the walk only at a checkout, never at a plain directory.
#[test]
fn nested_repos_are_all_found() {
    let root = tempfile::tempdir().unwrap();
    discovered_repo(root.path(), "alpha");
    let nested = discovered_repo(root.path(), "projects/beta");
    discovered_repo(root.path(), "projects/team/gamma");

    let discovery = discover_silently(root.path());

    assert_eq!(
        found(root.path(), &discovery),
        ["alpha", "projects/beta", "projects/team/gamma"],
    );
    // The nested repo's tab points at the nested repository itself, not at the
    // repository it happens to live inside.
    assert_eq!(discovery.repos[1].path, nested);
    assert_eq!(discovery.repos[1].name, "beta");
}

/// A repository that lives *inside* another repository without declaring itself
/// as a submodule is not part of the workspace: the walk records the outer
/// checkout and stops, so the inner one is never even reached.  A vendored
/// checkout with an `entomologist-data` branch would otherwise surface as a tab
/// the user never meant to add.  The inner repository's own issue branch is
/// irrelevant - the walk does not get that far - so this holds with or without
/// one.  (A *declared* submodule, by contrast, is followed - see the submodule
/// tests below; the edge must be in `.gitmodules`.)
#[test]
fn a_repo_nested_inside_a_repo_is_not_found() {
    let root = tempfile::tempdir().unwrap();
    let outer = discovered_repo(root.path(), "outer");
    // A vendored checkout with an issue database of its own, buried under the
    // outer repository - exactly the gunk this rule exists to hide.
    let vendored = discovered_repo(&outer.join("vendor/deps"), "inner");

    let discovery = discover_silently(root.path());

    assert_eq!(found(root.path(), &discovery), ["outer"]);
    assert!(
        !discovery.repos.iter().any(|repo| repo.path == vendored),
        "the vendored repo must not become a tab, got {:?}",
        discovery.repos,
    );
}

/// The boundary rule bites on the scan root too: pointing `--discover` at a
/// repository finds that repository and nothing nested inside it, however many
/// issue databases lie below.
#[test]
fn the_scan_root_repo_hides_its_own_nested_repos() {
    let root = tempfile::tempdir().unwrap();
    let repo = discovered_repo(root.path(), "outer");
    discovered_repo(&repo.join("vendor/deps"), "inner");

    let discovery = discover_silently(repo.as_path());

    assert_eq!(discovery.repos.len(), 1);
    assert_eq!(discovery.repos[0].path, repo);
    assert_eq!(discovery.repos[0].name, "outer");
}

/// Two repositories with the same directory basename get two tabs with the same
/// label.  Nothing disambiguates them and nothing rejects the pair: the scan's
/// only input is the directory tree, which can hold two directories of the same
/// name at different depths, and dropping a repository nobody asked to drop
/// would be the worse mistake.
#[test]
fn duplicate_names_are_left_alone() {
    let root = tempfile::tempdir().unwrap();
    discovered_repo(root.path(), "one/alpha");
    discovered_repo(root.path(), "two/alpha");

    let discovery = discover_silently(root.path());

    assert_eq!(found(root.path(), &discovery), ["one/alpha", "two/alpha"],);
    let names: Vec<&str> = discovery
        .repos
        .iter()
        .map(|repo| repo.name.as_str())
        .collect();
    assert_eq!(names, ["alpha", "alpha"]);
}

/// A scan root that is itself a repository is found, and stays depth zero: the
/// user pointed `--discover` at it, so it is a workspace with one repo in it.
#[test]
fn the_scan_root_itself_is_a_candidate() {
    let root = tempfile::tempdir().unwrap();
    let repo = discovered_repo(root.path(), "itself");

    let discovery = discover_silently(repo.as_path());

    assert_eq!(discovery.repos.len(), 1);
    assert_eq!(discovery.repos[0].path, repo);
    assert_eq!(discovery.repos[0].name, "itself");
}

/// Nothing to find is an answer, not a failure: an empty tree, and a tree full
/// of directories that are not repositories, both scan to zero repositories -
/// with the number of directories visited to say the walk really ran.
#[test]
fn an_empty_tree_discovers_nothing() {
    let empty = tempfile::tempdir().unwrap();
    let discovery = discover_silently(empty.path());
    assert!(discovery.repos.is_empty());
    // The root itself is the one directory there is.
    assert_eq!(discovery.scanned, 1);

    // A tree of ordinary directories is the same answer, reached by a longer
    // walk.
    let not_repos = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(not_repos.path().join("a/b/c")).unwrap();
    std::fs::write(not_repos.path().join("a/b/file.txt"), "not a repo\n").unwrap();
    let discovery = discover_silently(not_repos.path());
    assert!(discovery.repos.is_empty());
    assert_eq!(discovery.scanned, 4);
}

/// The walk is not filtered by what a human would call a hidden directory: a
/// repository is a repository wherever it is, and the promise of the flag is
/// that nothing is skipped on a guess.
#[test]
fn dot_directories_are_walked_like_any_other() {
    let root = tempfile::tempdir().unwrap();
    discovered_repo(root.path(), ".config/secrets");
    discovered_repo(root.path(), "alpha");

    assert_eq!(
        found(root.path(), &discover_silently(root.path())),
        ["alpha", ".config/secrets"],
        "hidden directories are found, and the visible ones still sort first",
    );
}

// --- the walk's guards ----------------------------------------------------

/// `.git` is never descended into - now a corollary of the repository-boundary
/// rule, since a checkout is recorded and not entered at all, but worth keeping
/// as a direct guard.  A gitdir holds a bare repository's worth of objects and
/// refs, so descending costs most of the run on pack files - and, worse, a
/// gitdir *is* a repository as far as `git` is concerned, with the issue branch
/// in it, so walking one would hand back a second tab for the repository we are
/// already standing in.
#[test]
fn a_git_directory_is_never_descended_into() {
    let root = tempfile::tempdir().unwrap();
    let repo = discovered_repo(root.path(), "alpha");
    let objects = repo.join(".git/objects");
    assert!(
        std::fs::read_dir(&objects).unwrap().count() > 1,
        "expected a populated object store to walk, at {}",
        objects.display(),
    );

    let before = discover_silently(root.path());
    assert_eq!(found(root.path(), &before), ["alpha"]);
    // Root and the repository, and nothing under its .git.
    assert_eq!(before.scanned, 2, "{:?}", before.repos);

    // `git gc` rewrites the object store - repacking loose objects into a pack,
    // and dropping the loose-object directories behind it.  Everything it
    // touches is inside `.git`, so a walk that stayed out of `.git` covers
    // exactly the same directories afterwards; a walk that went in would find
    // a different tree to count.
    git(&repo, &["gc", "-q", "--prune=now"]);
    let after = discover_silently(root.path());

    assert_eq!(found(root.path(), &after), ["alpha"]);
    assert_eq!(after.scanned, before.scanned, "gc changed .git only");
}

/// A symlink to a directory is not followed, which is what keeps a tree
/// containing a link back to one of its own ancestors from being walked
/// forever.
#[cfg(unix)]
#[test]
fn a_symlinked_directory_is_not_walked() {
    let root = tempfile::tempdir().unwrap();
    let repo = discovered_repo(root.path(), "alpha");
    std::os::unix::fs::symlink(root.path(), repo.join("link-to-root")).unwrap();

    let discovery = discover_silently(root.path());

    assert_eq!(found(root.path(), &discovery), ["alpha"]);
    // A walk that followed the link would have re-entered `alpha`, and so
    // found the same repository again - and kept going until the stack gave
    // out.
    assert_eq!(discovery.scanned, 2, "{:?}", discovery.repos);
}

/// Progress is reported as the walk happens, per directory, with the running
/// tally of checkouts: the scan runs before the terminal is set up, so these
/// calls are the only thing between the user and a silent freeze on a big tree.
#[test]
fn progress_is_reported_for_every_directory_with_the_running_count() {
    let root = tempfile::tempdir().unwrap();
    discovered_repo(root.path(), "alpha");
    discovered_repo(root.path(), "beta");
    let seen_root = root.path().to_path_buf();

    let mut visits: Vec<(PathBuf, usize)> = Vec::new();
    let discovery = discover(root.path(), &mut |dir, found| {
        visits.push((dir.to_path_buf(), found));
    });

    assert_eq!(discovery.repos.len(), 2);
    assert_eq!(visits.len(), discovery.scanned);
    // The first directory visited is the scan root.
    assert_eq!(visits[0].0, seen_root);
    // And the tally counts up: nothing found at first, one after `alpha`, two
    // by the time `beta` is reached.
    // Each directory is reported with what the walk had found *before* it:
    // nothing at the root, nothing yet in `alpha` itself, one by the time it
    // reaches `beta`.
    let tallies: Vec<usize> = visits.iter().map(|(_, found)| *found).collect();
    assert_eq!(tallies, [0, 0, 1], "{:?}", visits);
    assert!(
        tallies.windows(2).all(|pair| pair[1] >= pair[0]),
        "the tally never goes backwards: {tallies:?}",
    );
    assert_eq!(
        visits.iter().filter(|(dir, _)| *dir == seen_root).count(),
        1,
        "the scan root is visited once",
    );
}

// --- one tab per repository, not per checkout -----------------------------

/// A linked worktree is the same repository as the checkout it was added from,
/// and so gets one tab rather than two.  The worktree's `.git` is a file, which
/// is also why the cheap half of detection has to accept a file as a checkout.
#[test]
fn a_linked_worktree_yields_one_tab() {
    let root = tempfile::tempdir().unwrap();
    let main = discovered_repo(root.path(), "alpha");
    let linked = worktree_of(root.path(), "alpha-branch-work", &main);

    // The shape the cheap probe has to accept: a file, not a directory.
    assert!(
        linked.join(".git").is_file(),
        "expected a worktree's .git file"
    );

    let discovery = discover_silently(root.path());

    assert_eq!(
        found(root.path(), &discovery),
        ["alpha"],
        "the worktree folds into its main checkout",
    );
    assert_eq!(discovery.repos[0].path, main);
}

/// When the main checkout has moved out of the tree, the worktree is still a
/// repository and still gets a tab - it just gets the one tab.
#[test]
fn a_worktree_alone_is_one_tab() {
    let root = tempfile::tempdir().unwrap();
    let outside = tempfile::tempdir().unwrap();
    let main = discovered_repo(outside.path(), "alpha");
    let linked = worktree_of(root.path(), "alpha", &main);

    let discovery = discover_silently(root.path());

    assert_eq!(found(root.path(), &discovery), ["alpha"]);
    assert_eq!(discovery.repos[0].path, linked);
    // One repository, one tab, even though both of its checkouts answered the
    // cheap probe - which is exactly what the gitdir comparison is for.
    assert_eq!(
        common_dir(&main),
        common_dir(&linked),
        "both checkouts share one gitdir",
    );
}

/// Worktrees fold into the *shallowest* checkout, which is the main one: the
/// directory named after the repository, not a branch scratch-space someone
/// added inside a subdirectory of it.  Without that rule, a repository that
/// keeps its worktrees below itself would be represented by whichever of them
/// the walk happened to reach first.
#[test]
fn the_shallowest_checkout_of_a_repository_wins() {
    let root = tempfile::tempdir().unwrap();
    let main = discovered_repo(root.path(), "alpha");
    worktree_of(root.path(), "alpha/deep-work", &main);
    worktree_of(root.path(), "alpha/deep-work/deeper-work", &main);

    let discovery = discover_silently(root.path());

    assert_eq!(found(root.path(), &discovery), ["alpha"]);
    assert_eq!(discovery.repos[0].path, main);
}

/// The common-dir dedup still earns its place after the repository-boundary
/// rule, for the one shape it can still reach: two worktrees of one repository
/// that sit *beside* each other under plain directories, so neither contains the
/// other and the walk records both.  They share a gitdir, so they fold to one
/// tab - the shallowest, and on a tie the one the walk reached first, here
/// `src/alpha` over `wt/alpha`.  A worktree nested *inside* its own repository
/// is now unreachable (the walk stops at that repository), which is why folding
/// is no longer exercised by that shape.
#[test]
fn sibling_worktrees_in_separate_directories_fold_to_one_tab() {
    let root = tempfile::tempdir().unwrap();
    let main = discovered_repo(root.path(), "src/alpha");
    let sibling = worktree_of(root.path(), "wt/alpha", &main);

    // Both checkouts share one gitdir, and both were reached (each sits under a
    // plain directory), so the fold - not the walk - is what collapses them.
    assert_eq!(
        common_dir(&main),
        common_dir(&sibling),
        "both worktrees share one gitdir",
    );

    let discovery = discover_silently(root.path());

    assert_eq!(
        found(root.path(), &discovery),
        ["src/alpha"],
        "the sibling worktree folds into the main checkout's tab",
    );
    assert_eq!(discovery.repos[0].path, main);
}

/// Two checkouts at the same depth fold to the one the walk reached first,
/// which - with entries sorted - is the alphabetically earlier path.  The rule
/// exists to make the tab order reproducible, not to pick a winner on merit:
/// either tab would have worked.
#[test]
fn same_depth_ties_fold_to_the_first_the_walk_reached() {
    let root = tempfile::tempdir().unwrap();
    let main = discovered_repo(root.path(), "src/alpha");
    worktree_of(root.path(), "src/alpha-linked", &main);

    let discovery = discover_silently(root.path());

    assert_eq!(found(root.path(), &discovery), ["src/alpha"]);
}

// --- submodule edges: the one crossing of the repository boundary ---------

/// Add `source` (a repository outside the parent) to `parent` as a submodule at
/// `name`, and commit.  `git submodule add` reaches the child over the file
/// "protocol", which git restricts by default; the fixture is the reason that
/// restriction exists, and the reason to lift it here.
fn add_submodule(parent: &Path, name: &str, source: &Path) {
    git(
        parent,
        &[
            "-c",
            "protocol.file.allow=always",
            "submodule",
            "add",
            "-q",
            &source.to_string_lossy(),
            name,
        ],
    );
    git(parent, &["commit", "-q", "-m", "add a submodule"]);
}

/// A submodule declared in `.gitmodules` and initialized on disk is followed:
/// the walk crosses the parent's boundary exactly along the edge the parent
/// itself declares, so the submodule is a tab next to its parent.  The
/// submodule's gitdir lives under the parent's `.git/modules`, which is what
/// makes it a separate repository - a different common dir, so nothing folds it
/// back into the parent's tab.
#[test]
fn an_initialized_submodule_is_found_with_its_parent() {
    let root = tempfile::tempdir().unwrap();
    let parent = discovered_repo(root.path(), "parent");
    let child_source = discovered_repo(root.path(), "child-source");
    add_submodule(&parent, "child", &child_source);
    let submodule = parent.join("child");
    // Give the submodule an issue database of its own: the point of this test
    // is that the walk *reaches* it, so the probe gets to ask.
    add_issue_branch(&submodule);

    // The submodule's gitdir is inside its parent's `.git`, which is what makes
    // it a separate repository rather than part of the one holding it.
    let submodule_git = common_dir(&submodule).expect("the submodule is a repository");
    assert!(
        submodule_git.starts_with(parent.join(".git")),
        "expected the submodule's gitdir under the parent's .git, got {}",
        submodule_git.display(),
    );
    assert_ne!(submodule_git, common_dir(&parent).unwrap());

    let discovery = discover_silently(root.path());

    assert_eq!(
        found(root.path(), &discovery),
        ["child-source", "parent", "parent/child"],
        "{:?}",
        discovery.repos,
    );
    let child = discovery
        .repos
        .iter()
        .find(|repo| repo.path == submodule)
        .expect("the initialized submodule is a tab");
    assert_eq!(child.name, "child");
}

/// Following the submodule edge does not mean following the submodule blindly:
/// the issue-database probe still filters.  A declared, initialized submodule
/// with no `entomologist-data` branch anywhere stays invisible; the parent,
/// which has one, is the only tab.
#[test]
fn a_submodule_without_an_issue_branch_is_not_found() {
    let root = tempfile::tempdir().unwrap();
    let parent = discovered_repo(root.path(), "parent");
    // The submodule's source has no issue database either, so the freshly
    // added checkout has none, and adding it must not have given the parent one
    // by accident.
    let child_source = checkout(root.path(), "child-source");
    add_submodule(&parent, "child", &child_source);

    assert!(has_issue_database(&parent));
    assert!(!has_issue_database(&parent.join("child")));

    let discovery = discover_silently(root.path());

    assert_eq!(found(root.path(), &discovery), ["parent"]);
}

/// A submodule declared in `.gitmodules` but never initialized - an empty
/// directory, or no directory at all, where the entry's `path` says its
/// checkout should be - has nothing to show and is skipped silently: no tab,
/// no crash, and the walk keeps going over the rest of the tree.
#[test]
fn an_uninitialized_submodule_is_skipped() {
    let root = tempfile::tempdir().unwrap();
    let parent = discovered_repo(root.path(), "parent");
    // Declare two submodules in `.gitmodules` without ever cloning either: one
    // leaves an empty directory behind, the other is missing entirely.  git
    // parses the file for the scan, so plain INI text is all the fixture needs.
    let _ = std::fs::create_dir(parent.join("empty"));
    std::fs::write(
        parent.join(".gitmodules"),
        "[submodule \"empty\"]\n\tpath = empty\n\turl = ../nowhere\n\
         [submodule \"gone\"]\n\tpath = gone\n\turl = ../nowhere\n",
    )
    .unwrap();
    git(&parent, &["add", ".gitmodules"]);
    git(&parent, &["commit", "-q", "-m", "declare submodules, clone none"]);
    // An unrelated sibling still has to be found, so a skip that silently
    // aborted the walk would fail the test rather than pass it by luck.
    discovered_repo(root.path(), "sibling");

    let discovery = discover_silently(root.path());

    assert_eq!(found(root.path(), &discovery), ["parent", "sibling"]);
}

/// The submodule step is recursive: a submodule of a submodule is reached
/// because the submodule itself is a checkout, so the walk records it and
/// consults *its* `.gitmodules` in turn.  All three repositories are tabs.
#[test]
fn a_submodule_of_a_submodule_is_found_too() {
    let root = tempfile::tempdir().unwrap();
    let parent = discovered_repo(root.path(), "parent");
    let child_source = discovered_repo(root.path(), "child-source");
    add_submodule(&parent, "child", &child_source);
    let child = parent.join("child");
    let grandchild_source = discovered_repo(root.path(), "grandchild-source");
    add_submodule(&child, "grandchild", &grandchild_source);
    let grandchild = child.join("grandchild");
    add_issue_branch(&grandchild);

    let discovery = discover_silently(root.path());

    assert_eq!(
        found(root.path(), &discovery),
        [
            "child-source",
            "grandchild-source",
            "parent",
            "parent/child",
            "parent/child/grandchild",
        ],
        "{:?}",
        discovery.repos,
    );
}

/// A nested repository that is *not* declared in `.gitmodules` stays invisible
/// even in the same parent that has a declared submodule: the crossing is only
/// ever along declared edges, so the vendored-checkout rule of the boundary is
/// untouched by the submodule step.
#[test]
fn a_nested_repo_not_declared_as_a_submodule_stays_hidden() {
    let root = tempfile::tempdir().unwrap();
    let parent = discovered_repo(root.path(), "parent");
    let child_source = discovered_repo(root.path(), "child-source");
    add_submodule(&parent, "child", &child_source);
    // An undeclared repository inside the same parent - a vendored checkout
    // with an issue database of its own - must stay content, not a tab.
    let vendored = discovered_repo(&parent.join("vendor/deps"), "inner");

    let discovery = discover_silently(root.path());

    assert_eq!(
        found(root.path(), &discovery),
        ["child-source", "parent", "parent/child"],
        "{:?}",
        discovery.repos,
    );
    assert!(
        !discovery.repos.iter().any(|repo| repo.path == vendored),
        "the undeclared repo must not become a tab, got {:?}",
        discovery.repos,
    );
}

/// A pathological `.gitmodules` cannot make the walk hang.  A repository that
/// declares *itself* (`path = .`) and one whose declared submodule declares
/// the parent back again (a two-node cycle through `path = ..`) both terminate,
/// because every repository enqueued along a submodule edge is marked visited
/// first and never enqueued a second time.
#[test]
fn self_referential_submodule_paths_do_not_loop() {
    let root = tempfile::tempdir().unwrap();
    let parent = discovered_repo(root.path(), "parent");
    std::fs::write(
        parent.join(".gitmodules"),
        "[submodule \"me\"]\n\tpath = .\n\turl = .\n\
         [submodule \"up\"]\n\tpath = ..\n\turl = .\n\
         [submodule \"child\"]\n\tpath = child\n\turl = .\n",
    )
    .unwrap();
    let child = parent.join("child");
    std::fs::create_dir(&child).unwrap();
    git(&child, &["init", "-q", "-b", "main", "."]);
    // The child declares its parent as *its* submodule: parent -> child -> ..
    // -> parent.  Without the visited guard the walk follows these forever.
    std::fs::write(
        child.join(".gitmodules"),
        "[submodule \"back\"]\n\tpath = ..\n\turl = ..\n",
    )
    .unwrap();

    // A hang here is a test-harness timeout; the assertion is that this
    // returns at all, with each repository visited exactly once.
    let discovery = discover_silently(root.path());

    assert_eq!(found(root.path(), &discovery), ["parent"]);
    let paths: Vec<&std::path::Path> = discovery.repos.iter().map(|repo| repo.path.as_path()).collect();
    let mut sorted = paths.clone();
    sorted.sort();
    sorted.dedup();
    assert_eq!(sorted.len(), paths.len(), "no repository twice: {paths:?}");
}

/// A repository that git cannot answer for is skipped rather than fatal.  An
/// unreadable directory elsewhere in the tree costs one repository, not the
/// whole workspace: the flag offers what the scan *can* show.
#[cfg(unix)]
#[test]
fn an_unreadable_directory_is_skipped_and_the_walk_carries_on() {
    use std::os::unix::fs::PermissionsExt;

    let root = tempfile::tempdir().unwrap();
    discovered_repo(root.path(), "alpha");
    let hidden = root.path().join("locked");
    discovered_repo(root.path(), "locked/beta");
    std::fs::set_permissions(&hidden, std::fs::Permissions::from_mode(0o000)).unwrap();

    // A panic here is a failure, which is what the test harness is for: the
    // scan's contract is to skip what it cannot read and keep walking.
    let discovery = discover_silently(root.path());

    // Restore the mode so the tempdir can be removed again.
    std::fs::set_permissions(&hidden, std::fs::Permissions::from_mode(0o755)).unwrap();

    if discovery.repos.len() == 2 {
        // Running as root, where mode 000 does not lock a directory: nothing
        // could be made unreadable, but the scan still ran over the whole tree.
        eprintln!("locked directory was still readable; ran as root?");
        assert_eq!(found(root.path(), &discovery), ["alpha", "locked/beta"]);
    } else {
        assert_eq!(found(root.path(), &discovery), ["alpha"]);
        assert!(
            discovery.scanned >= 3,
            "the locked directory was visited and skipped, not fatal: {:?}",
            discovery.scanned,
        );
    }
}
