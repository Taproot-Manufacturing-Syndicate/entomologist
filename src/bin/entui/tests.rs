//! Tests for entui's tabbed, multi-repo view.
//!
//! The fixtures are throwaway git repos in a tempdir, each with its own
//! `entomologist-data` branch holding issues.  Nothing here may touch the
//! repository the tests run in, so no test uses `RepoTarget::Cwd` to load a
//! database; the plain-launch test builds its body from a temp repo and only
//! borrows the plain launch's *shape* (one tab, no tab bar) from it.

use std::path::{Path, PathBuf};

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::Modifier;
use ratatui::widgets::Widget;
use tempfile::TempDir;

use crate::app::{App, EmptyState, PopupState, Tab, ViewManager, is_git_repo};
use crate::components::entomologist::{
    Entry, IssueDetailWidget, RepoTarget, TabView, load_overview, reloaded_detail,
};
use crate::discover::Progress;
use crate::event::{AppEvent, DbEvent};
use crate::plural;
use entomologist::git::BranchLocation;

const BRANCH: &str = "entomologist-data";
/// A terminal big enough that the overview's fixed-height preview pane fits
/// below the issue list, so the layout under test is the real one.
fn area() -> Rect {
    Rect::new(0, 0, 60, 40)
}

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

/// `git init` with a configured identity, in a directory the caller chose.  The
/// setup every fixture repository needs, shared by the ones that own a tempdir
/// of their own and the ones - the `--discover` fixtures - that have to sit at a
/// path under a directory being scanned.
fn init_repo(path: &Path) {
    git(path, &["init", "-q", "-b", "main", "."]);
    git(path, &["config", "user.name", "Test Person"]);
    git(path, &["config", "user.email", "test@example.com"]);
}

/// A commit, so that HEAD resolves: creating a branch starts from HEAD, so a
/// repository with none can have no issue branch either.
fn initial_commit(path: &Path) {
    git(
        path,
        &["commit", "-q", "--allow-empty", "-m", "I need a HEAD"],
    );
}

/// A scratch git repo with a valid HEAD and (by default) no issue branch.
///
/// A `TestRepo` either owns its own tempdir (a lone repo, built with `new`)
/// or borrows one it was placed in by the caller (a sibling, built with
/// `in_dir`).  The second is what multi-repo fixtures use, so that several
/// repositories sit as sibling directories under one parent - exactly the
/// shape a `--discover` scan of that parent walks, and the reason a fixture is
/// a directory tree rather than a list of paths written down somewhere.
struct TestRepo {
    path: PathBuf,
    /// The tempdir this repo owns, if it owns one.  A repo made with `in_dir`
    /// lives in a tempdir its caller keeps alive and so owns nothing.  Held
    /// only for its `Drop`: reading it would delete the repo out from under us.
    _work: Option<TempDir>,
}

impl TestRepo {
    fn new() -> TestRepo {
        let work = tempfile::tempdir().unwrap();
        init_repo(work.path());
        initial_commit(work.path());
        TestRepo {
            path: work.path().to_path_buf(),
            _work: Some(work),
        }
    }

    /// A `git init` with nothing committed in it: a repository with no HEAD,
    /// which is as far as entui's issue-branch machinery can get in it.  The
    /// issue branch cannot be created there at all (creating a branch starts
    /// from HEAD, and the library stops with "Git repo has no HEAD"), and
    /// `git show-ref` can only report nothing, so that question cannot be asked
    /// of a repo like this one.
    fn with_no_commits() -> TestRepo {
        let work = tempfile::tempdir().unwrap();
        init_repo(work.path());
        TestRepo {
            path: work.path().to_path_buf(),
            _work: Some(work),
        }
    }

    /// A committed repository at `dir/name`, *without* owning `dir`: it lives
    /// where the caller put it, so a scan of `dir` finds it as a sibling of
    /// whatever else lives there.  The caller must keep `dir` alive.
    fn in_dir(dir: &Path, name: &str) -> TestRepo {
        let path = dir.join(name);
        std::fs::create_dir_all(&path).unwrap();
        init_repo(&path);
        initial_commit(&path);
        TestRepo {
            path,
            _work: None,
        }
    }

    fn path(&self) -> &Path {
        &self.path
    }

    /// The name the tab bar shows, which is the repository directory's basename.
    fn name(&self) -> String {
        self.path()
            .file_name()
            .unwrap()
            .to_string_lossy()
            .into_owned()
    }

    /// Create the issue branch (auto-created by the repo-scoped API) and put
    /// an issue on it.
    fn add_issue(&self, description: &str) -> String {
        let issues = entomologist::IssuesMut::new_from_git_in(self.path(), BRANCH).unwrap();
        let description = Some(String::from(description));
        entomologist::Issue::new(issues.path(), &description)
            .unwrap()
            .id
    }

    fn issue_branch(&self) -> BranchLocation {
        entomologist::git::repo_has_issue_branch(self.path(), BRANCH, "origin").unwrap()
    }
}

/// The `Repo` a tab is built from for a repository that lives on disk where it
/// was placed: named by its directory, on the default branch and remote.  Every
/// field is read off the checkout itself, with nothing written down beforehand
/// to read it from, so this is exactly the description a `--discover` scan hands
/// to the tab-opening path for a repository it found.
fn repo_of(repo: &TestRepo) -> entomologist::repo::Repo {
    entomologist::repo::Repo {
        path: repo.path().to_path_buf(),
        name: repo.name(),
        branch: String::from(BRANCH),
        remote: String::from("origin"),
    }
}

/// A `RepoTarget` naming a repository the way a discovered tab does.
fn target_of(repo: &TestRepo) -> RepoTarget {
    RepoTarget::Repo(repo_of(repo))
}

/// A multi-repo view manager on `repos`, built the way a `--discover` launch
/// builds one: one tab per repository, tab bar on.  `repos` must be laid out as
/// directories on disk already (they are, by construction); the tabs are named
/// straight from them.
fn manager_of(repos: &[&TestRepo]) -> ViewManager<'static> {
    ViewManager::discovered(repos.iter().map(|repo| repo_of(repo)).collect())
}

/// The whole app on `repos`, as `--discover` builds it.  Like
/// [`app_from_discovery`], the event channel is left unstarted: what a key
/// produces is read off `ViewManager::handle_key_events`' return value.
fn app_of(repos: &[&TestRepo]) -> App<'static> {
    App::new_discovered(repos.iter().map(|repo| repo_of(repo)).collect())
}

/// Two repositories with one issue each, laid out as sibling directories under
/// one parent - exactly what a `--discover` scan of that parent finds.  The
/// returned `TempDir` holds the repositories and must outlive the two
/// `TestRepo`s and any view manager built from them.
fn two_discovered_repos() -> (TempDir, TestRepo, TestRepo) {
    let root = tempfile::tempdir().unwrap();
    let alpha = TestRepo::in_dir(root.path(), "alpha");
    let beta = TestRepo::in_dir(root.path(), "beta");
    alpha.add_issue("first issue");
    beta.add_issue("second issue");
    (root, alpha, beta)
}

// --- buffer helpers -------------------------------------------------------

fn render(manager: &ViewManager<'_>, area: Rect) -> Buffer {
    let mut buf = Buffer::empty(area);
    manager.render(area, &mut buf);
    buf
}

/// The text of row `y`, trailing spaces included.
fn row(buf: &Buffer, y: u16) -> String {
    (0..buf.area.width)
        .map(|x| buf[(x, y)].symbol())
        .collect::<String>()
}

/// Every row of the buffer, joined by newlines.
fn all_text(buf: &Buffer) -> String {
    (0..buf.area.height)
        .map(|y| row(buf, y))
        .collect::<Vec<String>>()
        .join("\n")
}

/// The top and bottom border rows of the bordered block whose title contains
/// `title`.
///
/// The title is drawn into a block's top border, so the block's top row is the
/// row carrying the title, and its bottom row is the next one carrying a
/// bottom-left corner in the same column as the top one.  The fields inside the
/// popup are inset by one column, so their corners cannot be mistaken for the
/// block's.
fn block_rows(buf: &Buffer, title: &str) -> (u16, u16) {
    let top = (0..buf.area.height)
        .find(|&y| row(buf, y).contains(title))
        .unwrap_or_else(|| panic!("no block titled {title:?} on screen:\n{}", all_text(buf)));
    let left = row(buf, top)
        .chars()
        .position(|c| c == '┌')
        .expect("a bordered block's title row carries its top-left corner");
    let bottom = (top..buf.area.height)
        .find(|&y| row(buf, y).chars().nth(left) == Some('└'))
        .unwrap_or_else(|| {
            panic!(
                "no bottom border under column {left} of the {title:?} block:\n{}",
                all_text(buf)
            )
        });
    (top, bottom)
}

/// Is every cell of `needle`'s first occurrence in row `y` highlighted?
///
/// The tab bar marks the active tab with `Modifier::REVERSED`, so this is how
/// a test tells the selected tab from the unselected ones.
fn is_highlighted(buf: &Buffer, y: u16, needle: &str) -> bool {
    let text = row(buf, y);
    let start = text
        .find(needle)
        .unwrap_or_else(|| panic!("{needle:?} not in tab row {text:?}"));
    // `find` gives a byte offset, and every cell here is one column wide
    // because repo names come from directory basenames.
    let start = text[..start].chars().count();
    let end = start + needle.chars().count();
    (start..end).all(|x| buf[(x as u16, y)].modifier.contains(Modifier::REVERSED))
}

fn key(code: KeyCode) -> KeyEvent {
    KeyEvent::new(code, KeyModifiers::NONE)
}

fn key_with(code: KeyCode, modifiers: KeyModifiers) -> KeyEvent {
    KeyEvent::new(code, modifiers)
}

/// Which popup, if any, the active tab has open.
#[derive(Debug, PartialEq, Eq)]
enum PopupKind {
    State,
    Tag,
    Assignee,
}

/// The popup the active tab has open, as a kind rather than an
/// `is_some()` flag.
///
/// The distinction matters: the bug this guards against does not close the
/// popup, it replaces the one the user was typing into with a different one,
/// which `popup_is_open()` cannot tell apart from the correct state.
///
/// Every popup hangs off a tab, so with no active tab - the empty screen -
/// there is no popup to report.
fn popup_kind(manager: &ViewManager<'_>) -> Option<PopupKind> {
    let popup = &manager.active()?.popup_state;
    Some(match popup {
        Some(PopupState::StateSelection { .. }) => PopupKind::State,
        Some(PopupState::TagEntry { .. }) => PopupKind::Tag,
        Some(PopupState::AssigneeEntry { .. }) => PopupKind::Assignee,
        None => return None,
    })
}

/// What the user has typed into the active tab's text-entry popup, asserting
/// first that the popup they expect is still the one that is open.
fn popup_text(manager: &ViewManager<'_>, expected: PopupKind) -> String {
    assert_eq!(
        popup_kind(manager),
        Some(expected),
        "the popup the user is typing into must still be the open one",
    );
    match &manager.active().unwrap().popup_state {
        Some(
            PopupState::TagEntry { inner_widget } | PopupState::AssigneeEntry { inner_widget },
        ) => inner_widget.get_input_string(),
        other => panic!("expected a text-entry popup, got {other:?}"),
    }
}

/// Type `text` into the running app one character at a time, the way the
/// event loop feeds a user's keystrokes in.
fn type_text(app: &mut App<'_>, text: &str) {
    for ch in text.chars() {
        app.handle_key_events(key(KeyCode::Char(ch))).unwrap();
    }
}

/// The same, for tests that drive a bare `ViewManager` rather than the whole
/// app.  Only correct for characters: the tab-switching keys are claimed above
/// the view manager, so they need `type_text` to be routed like a user's.
fn type_text_into(manager: &mut ViewManager<'_>, text: &str) {
    for ch in text.chars() {
        manager.handle_key_events(key(KeyCode::Char(ch))).unwrap();
    }
}

fn issue_count(manager: &ViewManager<'_>, index: usize) -> Option<usize> {
    match &manager.tabs[index].view {
        TabView::Overview(widget) => Some(widget.issue_count()),
        _ => None,
    }
}

// --- rendering ------------------------------------------------------------

/// A discovered view puts every repo's name in a tab bar, and shows that repo's
/// issues underneath it.
#[test]
fn a_discovered_view_renders_a_tab_bar_with_every_repo_name() {
    let (_root, alpha, beta) = two_discovered_repos();
    let manager = manager_of(&[&alpha, &beta]);
    assert_eq!(manager.tabs.len(), 2);
    assert!(
        manager.show_tabs,
        "a discovery always shows the tab bar"
    );

    let buf = render(&manager, area());
    let tab_row = row(&buf, 0);
    assert!(tab_row.contains(&alpha.name()), "{tab_row:?}");
    assert!(tab_row.contains(&beta.name()), "{tab_row:?}");

    // The body is pushed down by the three-line tab bar, so the issue list's
    // own border - the first row of a single-repo view - is on row 3.
    assert!(
        row(&buf, 3).contains("ISSUES"),
        "body should start below the tab bar: {:?}",
        row(&buf, 3)
    );
    assert!(!tab_row.contains("ISSUES"), "{tab_row:?}");

    // Each tab is labelled by the repo name, not by anything invented.
    assert!(manager.tabs[0].target.name() == alpha.name());
    assert!(manager.tabs[1].target.name() == beta.name());
}

/// Exactly one tab is highlighted, and it is the active one.
#[test]
fn a_discovered_view_highlights_only_the_active_tab() {
    let (_root, alpha, beta) = two_discovered_repos();
    let mut manager = manager_of(&[&alpha, &beta]);

    let buf = render(&manager, area());
    assert!(is_highlighted(&buf, 0, &alpha.name()), "{:?}", row(&buf, 0));
    assert!(
        !is_highlighted(&buf, 0, &beta.name()),
        "the inactive tab must not be highlighted: {:?}",
        row(&buf, 0)
    );

    manager.select_tab(1);
    let buf = render(&manager, area());
    assert!(
        !is_highlighted(&buf, 0, &alpha.name()),
        "the now-inactive tab must lose its highlight"
    );
    assert!(is_highlighted(&buf, 0, &beta.name()));
}

/// A plain launch - standing in a repository without asking for a scan - has no
/// tab bar, and the body fills the whole area exactly as it always has.
#[test]
fn a_plain_launch_renders_no_tab_bar() {
    let (_root, alpha, _beta) = two_discovered_repos();

    // The shape of a plain (non-scan) single-repo view: one tab, and show_tabs
    // off.  The tab is the current directory's (`RepoTarget::Cwd`, the shape a
    // plain launch builds), but its body is loaded from a temp repo, because a
    // test must not open the real repository this test run is happening in.
    let body_target = RepoTarget::Repo(entomologist::repo::Repo {
        path: alpha.path().to_path_buf(),
        name: alpha.name(),
        branch: String::from(BRANCH),
        remote: String::from("origin"),
    });
    let tab = Tab {
        target: RepoTarget::Cwd,
        view: load_overview(&body_target),
        popup_state: None,
    };
    let manager = ViewManager {
        tabs: vec![tab],
        active_tab: 0,
        show_tabs: false,
        empty: None,
    };

    let buf = render(&manager, area());
    // Today's layout: the issue list's border is the very first row.
    assert!(
        row(&buf, 0).contains("ISSUES"),
        "the body must start at row 0, got {:#?}",
        row(&buf, 0)
    );
    // And no tab bar is drawn anywhere: no row carries a repo name.
    let text = all_text(&buf);
    assert!(
        !text.contains(&alpha.name()),
        "no tab bar may be rendered: {text}"
    );
}

// --- keys -----------------------------------------------------------------

/// Tab and Shift-Tab move between tabs, wrapping at both ends.
#[test]
fn tab_and_shift_tab_cycle_tabs_with_wrapping() {
    let (_root, alpha, beta) = two_discovered_repos();
    let mut app = app_of(&[&alpha, &beta]);

    assert_eq!(app.view_manager.active_tab, 0);
    app.handle_key_events(key(KeyCode::Tab)).unwrap();
    assert_eq!(app.view_manager.active_tab, 1);
    // Wraps forward past the last tab.
    app.handle_key_events(key(KeyCode::Tab)).unwrap();
    assert_eq!(app.view_manager.active_tab, 0);
    // Wraps backward past the first tab.
    app.handle_key_events(key(KeyCode::BackTab)).unwrap();
    assert_eq!(app.view_manager.active_tab, 1);
    app.handle_key_events(key(KeyCode::BackTab)).unwrap();
    assert_eq!(app.view_manager.active_tab, 0);
}

/// Digits jump straight to a tab: tab 1 is `1`, and a digit naming a tab that
/// isn't there does nothing.
#[test]
fn digits_jump_to_a_tab() {
    let alpha = TestRepo::new();
    let beta = TestRepo::new();
    let gamma = TestRepo::new();
    alpha.add_issue("first issue");
    beta.add_issue("second issue");
    gamma.add_issue("third issue");
    let mut app = app_of(&[&alpha, &beta, &gamma]);

    for (digit, expected) in [('1', 0), ('2', 1), ('3', 2)] {
        app.handle_key_events(key(KeyCode::Char(digit))).unwrap();
        assert_eq!(app.view_manager.active_tab, expected, "digit {digit}");
    }

    // `4` would be a fourth tab, and `9` beyond that; neither exists.
    for digit in ['4', '9'] {
        app.handle_key_events(key(KeyCode::Char(digit))).unwrap();
        assert_eq!(app.view_manager.active_tab, 2, "digit {digit}");
    }
}

/// Digits only pick tabs while a tab bar is showing: without one they are just
/// text, and a popup is where text goes.
#[test]
fn digits_pick_tabs_only_with_a_tab_bar_and_never_inside_a_popup() {
    let (_root, alpha, beta) = two_discovered_repos();
    let mut app = app_of(&[&alpha, &beta]);

    // Opening the tag popup puts the active tab in text-entry mode.
    app.handle_key_events(key(KeyCode::Char('t'))).unwrap();
    assert!(app.view_manager.active().unwrap().popup_state.is_some());

    // So `2` types a character instead of jumping to tab 2.
    app.handle_key_events(key(KeyCode::Char('2'))).unwrap();
    assert_eq!(app.view_manager.active_tab, 0);

    // Esc closes the popup, and now the digit is a tab selector again.
    app.handle_key_events(key(KeyCode::Esc)).unwrap();
    assert!(app.view_manager.active().unwrap().popup_state.is_none());
    app.handle_key_events(key(KeyCode::Char('2'))).unwrap();
    assert_eq!(app.view_manager.active_tab, 1);

    // And with the tab bar hidden, a digit never selects anything.
    let mut single = app_of(&[&alpha, &beta]);
    single.view_manager.show_tabs = false;
    single.handle_key_events(key(KeyCode::Char('2'))).unwrap();
    assert_eq!(single.view_manager.active_tab, 0);
}

/// Ctrl-S is only a sync when nothing else has the keyboard: while a popup is
/// open it goes to the popup, exactly as it did before there were tabs.
#[test]
fn ctrl_s_syncs_the_active_repo_and_not_an_open_popup() {
    let (_root, alpha, beta) = two_discovered_repos();
    let mut manager = manager_of(&[&alpha, &beta]);
    let ctrl_s = KeyEvent::new(KeyCode::Char('s'), KeyModifiers::CONTROL);

    // Type something that survives the keystroke, so that the assertion below
    // says "the popup kept the keyboard" rather than only "no Sync happened"
    // - the latter is also true of a keystroke dropped between the two.
    manager.handle_key_events(key(KeyCode::Char('t'))).unwrap();
    type_text_into(&mut manager, "foo");
    assert!(manager.popup_is_open());
    assert_eq!(manager.handle_key_events(ctrl_s).unwrap(), None);
    assert_eq!(popup_text(&manager, PopupKind::Tag), "foo");

    manager.handle_key_events(key(KeyCode::Esc)).unwrap();
    assert_eq!(
        manager.handle_key_events(ctrl_s).unwrap(),
        Some(AppEvent::Db(0, DbEvent::Sync))
    );
}

/// Every existing key still works, and does so in the active tab.
#[test]
fn existing_keys_still_reach_the_active_tab() {
    let (_root, alpha, beta) = two_discovered_repos();
    let mut manager = manager_of(&[&alpha, &beta]);

    // `j` moves the selection in the active tab's issue list.  (A widget
    // only materialises its selected issue when it renders, so render
    // around the key press.)
    let before = manager.get_selected_issue().map(|issue| issue.id);
    manager.handle_key_events(key(KeyCode::Char('j'))).unwrap();
    render(&manager, area());
    let after = manager.get_selected_issue().map(|issue| issue.id);
    assert_ne!(before, after, "j should move the selection");

    // `q` quits, from whichever tab is active.
    manager.select_tab(1);
    let event = manager
        .handle_key_events(key(KeyCode::Char('q')))
        .unwrap()
        .unwrap();
    assert!(matches!(event, AppEvent::Quit));
}

/// Ctrl-S means "sync the active repo", so it must arrive stamped with the
/// active tab, not with some other repo.
#[test]
fn ctrl_s_syncs_only_the_active_repo() {
    let (_root, alpha, beta) = two_discovered_repos();
    let mut manager = manager_of(&[&alpha, &beta]);

    let sync_key = KeyEvent::new(KeyCode::Char('s'), KeyModifiers::CONTROL);
    let event = manager.handle_key_events(sync_key).unwrap().unwrap();
    assert_eq!(
        event,
        AppEvent::Db(0, DbEvent::Sync),
        "Ctrl-S must name the active repo"
    );

    manager.select_tab(1);
    let event = manager.handle_key_events(sync_key).unwrap().unwrap();
    assert_eq!(event, AppEvent::Db(1, DbEvent::Sync));

    // The stamped index is the repo the event loop will open.
    assert_eq!(manager.writable_target(0), Some(target_of(&alpha)));
    assert_eq!(manager.writable_target(1), Some(target_of(&beta)));
}

// --- popups own the keyboard ----------------------------------------------

/// The reported bug, reproduced exactly: assigning an issue to `assignee`
/// was impossible because the manager claimed the popup's own binding
/// letters first.  `a` re-opened a blank assignee box (so `a` could never be
/// typed, and every earlier character was thrown away with the old popup),
/// `s` swapped in the state picker - which the user saw as the box closing -
/// and `t` swapped in the tag box.
///
/// A popup owns the keyboard while it is open, so all eight letters have to
/// reach it and it has to still be the assignee box at the end.
#[test]
fn typing_a_name_that_contains_binding_letters_reaches_the_assignee_popup() {
    let (_root, alpha, beta) = two_discovered_repos();
    let mut app = app_of(&[&alpha, &beta]);

    app.handle_key_events(key(KeyCode::Char('a'))).unwrap();
    assert_eq!(popup_kind(&app.view_manager), Some(PopupKind::Assignee));

    type_text(&mut app, "assignee");

    assert_eq!(
        popup_text(&app.view_manager, PopupKind::Assignee),
        "assignee",
    );
}

/// The same bug in the tag box, whose example text contains all three bound
/// letters: `s` opened the state picker, `t` re-opened the tag box, `a`
/// opened the assignee box.
#[test]
fn typing_a_tag_that_contains_binding_letters_reaches_the_tag_popup() {
    let (_root, alpha, beta) = two_discovered_repos();
    let mut app = app_of(&[&alpha, &beta]);

    app.handle_key_events(key(KeyCode::Char('t'))).unwrap();
    assert_eq!(popup_kind(&app.view_manager), Some(PopupKind::Tag));

    type_text(&mut app, "status");

    assert_eq!(popup_text(&app.view_manager, PopupKind::Tag), "status");
}

/// Shifted letters reach the text box too.  They were never captured by the
/// bindings, which match the unshifted characters, so this is a guard that
/// the fix did not start swallowing them.
#[test]
fn shifted_binding_letters_reach_an_open_popup() {
    let (_root, alpha, beta) = two_discovered_repos();
    let mut app = app_of(&[&alpha, &beta]);

    app.handle_key_events(key(KeyCode::Char('a'))).unwrap();
    type_text(&mut app, "assignee");
    for letter in ['A', 'S', 'T'] {
        app.handle_key_events(key_with(KeyCode::Char(letter), KeyModifiers::SHIFT))
            .unwrap();
    }

    assert_eq!(
        popup_text(&app.view_manager, PopupKind::Assignee),
        "assigneeAST",
    );
}

/// Digits are text inside a popup even when a tab bar is showing and they pick
/// tabs everywhere else.  Already correct - `1`..`9` were gated on there
/// being no popup - but it is the same class of bug, so it stays pinned.
#[test]
fn digits_typed_in_a_popup_do_not_switch_tabs() {
    let (_root, alpha, beta) = two_discovered_repos();
    let mut app = app_of(&[&alpha, &beta]);
    assert!(
        app.view_manager.show_tabs,
        "a tab bar is showing: digits pick tabs"
    );

    app.handle_key_events(key(KeyCode::Char('a'))).unwrap();
    type_text(&mut app, "2s4");

    assert_eq!(
        app.view_manager.active_tab, 0,
        "a digit typed into a popup must not move the tabs",
    );
    assert_eq!(popup_text(&app.view_manager, PopupKind::Assignee), "2s4");
}

/// Tab and Shift-Tab pick tabs, but only when nothing is being typed into.
/// They are free keys only for the issue list and the state picker; the text
/// box binds Tab to inserting a tab, so with a popup open they have to stay
/// where the user put them.
#[test]
fn tab_keys_switch_tabs_only_when_no_popup_is_open() {
    let (_root, alpha, beta) = two_discovered_repos();
    let mut app = app_of(&[&alpha, &beta]);

    // With no popup they still do what they did before: cycle, wrapping.
    app.handle_key_events(key(KeyCode::Tab)).unwrap();
    assert_eq!(app.view_manager.active_tab, 1);
    app.handle_key_events(key(KeyCode::BackTab)).unwrap();
    assert_eq!(app.view_manager.active_tab, 0);

    // With a popup open in the active tab, neither one moves the tabs.
    app.handle_key_events(key(KeyCode::Char('a'))).unwrap();
    assert_eq!(popup_kind(&app.view_manager), Some(PopupKind::Assignee));

    app.handle_key_events(key(KeyCode::Tab)).unwrap();
    assert_eq!(
        app.view_manager.active_tab, 0,
        "Tab must not switch tabs while a popup is open",
    );
    app.handle_key_events(key(KeyCode::BackTab)).unwrap();
    assert_eq!(
        app.view_manager.active_tab, 0,
        "Shift-Tab must not switch tabs while a popup is open",
    );

    // The popup the user was typing into is still there to type into.
    assert_eq!(popup_kind(&app.view_manager), Some(PopupKind::Assignee));

    // And they switch tabs again the moment the popup is dismissed.
    app.handle_key_events(key(KeyCode::Esc)).unwrap();
    app.handle_key_events(key(KeyCode::Tab)).unwrap();
    assert_eq!(app.view_manager.active_tab, 1);
}

/// The state picker swallows the bound letters as well.  It takes no text, so
/// the letters do nothing in it - but they must not reach the manager, which
/// would swap the picker out for the tag or assignee box while the user is
/// still choosing a state.
#[test]
fn the_state_picker_is_not_replaced_by_another_popup() {
    let (_root, alpha, beta) = two_discovered_repos();
    let mut app = app_of(&[&alpha, &beta]);

    // The picker opens on the selected issue, and a widget only materialises
    // its selection when it renders.
    app.view_manager
        .handle_key_events(key(KeyCode::Char('j')))
        .unwrap();
    render(&app.view_manager, area());

    app.handle_key_events(key(KeyCode::Char('s'))).unwrap();
    assert_eq!(popup_kind(&app.view_manager), Some(PopupKind::State));

    for letter in ['a', 's', 't'] {
        app.handle_key_events(key(KeyCode::Char(letter))).unwrap();
        assert_eq!(
            popup_kind(&app.view_manager),
            Some(PopupKind::State),
            "`{letter}` must not replace the state picker",
        );
    }
}

/// Giving the popup first refusal must not cost it the keys that end it:
/// Enter submits what was typed, stamped with the tab it was typed in, and
/// Esc dismisses it without submitting anything.
///
/// The keystrokes go through `App::handle_key_events`, i.e. the whole stack,
/// so this covers the `App` level too.  The submitted `AppEvent` is read off
/// `ViewManager::handle_key_events`' return value rather than out of the
/// event channel, because the channel is only readable from async code.
#[test]
fn a_popup_still_submits_with_enter_and_dismisses_with_esc() {
    let (_root, alpha, beta) = two_discovered_repos();
    let mut app = app_of(&[&alpha, &beta]);

    // Type into tab 1, so the submitted event has to name tab 1 and not tab 0.
    app.handle_key_events(key(KeyCode::Tab)).unwrap();
    assert_eq!(app.view_manager.active_tab, 1);

    app.handle_key_events(key(KeyCode::Char('a'))).unwrap();
    type_text(&mut app, "ada");

    // Enter submits exactly what was typed, from the tab that typed it.
    let event = app
        .view_manager
        .handle_key_events(key(KeyCode::Enter))
        .unwrap();
    assert_eq!(
        event,
        Some(AppEvent::Db(1, DbEvent::Assign(Some(String::from("ada"))))),
    );

    // Esc dismisses without submitting.
    let event = app
        .view_manager
        .handle_key_events(key(KeyCode::Esc))
        .unwrap();
    assert_eq!(event, None, "Esc must not submit the text");
    assert_eq!(popup_kind(&app.view_manager), None, "Esc must close it");

    // And the `App` level still does its half: an Enter that produces an
    // event also clears the tab that produced it, which is how the popup that
    // submitted goes away.  A swallowed Enter would leave it open.
    app.handle_key_events(key(KeyCode::Char('a'))).unwrap();
    type_text(&mut app, "ada");
    app.handle_key_events(key(KeyCode::Enter)).unwrap();
    assert_eq!(
        popup_kind(&app.view_manager),
        None,
        "Enter dismisses it too"
    );
}

/// The other half of the fix: with no popup open, the popup-opening bindings
/// still open popups and the list still navigates.  A "fix" that simply
/// deleted the bindings would pass every test above and fail this one.
#[test]
fn bindings_outside_a_popup_still_do_what_they_always_did() {
    let (_root, alpha, beta) = two_discovered_repos();
    let mut manager = manager_of(&[&alpha, &beta]);

    // Two issues so `k` has somewhere to go, and one selected so the state
    // picker has an issue to open on (a widget only materialises its
    // selection when it renders).
    alpha.add_issue("a second issue");
    manager.refresh_active();
    manager.handle_key_events(key(KeyCode::Char('j'))).unwrap();
    render(&manager, area());
    let selected_once = manager.get_selected_issue().map(|issue| issue.id);
    assert!(selected_once.is_some(), "j should select an issue");

    // `a`, `s` and `t` each open their own popup, and `Esc` closes it again.
    // There is no re-press-`s`-to-close-the-state-picker any more: with a
    // popup open, `s` belongs to the popup - which is also how `main` worked.
    for (letter, kind) in [
        ('a', PopupKind::Assignee),
        ('s', PopupKind::State),
        ('t', PopupKind::Tag),
    ] {
        manager
            .handle_key_events(key(KeyCode::Char(letter)))
            .unwrap();
        assert_eq!(popup_kind(&manager), Some(kind), "`{letter}` opens it");
        manager.handle_key_events(key(KeyCode::Esc)).unwrap();
        assert_eq!(popup_kind(&manager), None, "`{letter}` closes it");
    }

    // `j`/`k` move the selection, Enter opens what is selected, and Esc backs
    // out of it again.
    let move_to = |manager: &mut ViewManager<'_>, code: KeyCode| {
        manager.handle_key_events(key(code)).unwrap();
        render(manager, area());
        manager.get_selected_issue().map(|issue| issue.id)
    };
    let down_once = move_to(&mut manager, KeyCode::Char('j'));
    let back_up = move_to(&mut manager, KeyCode::Char('k'));
    assert_ne!(down_once, selected_once, "j should move the selection down");
    assert_eq!(back_up, selected_once, "k should move it back up");

    let selected = manager.get_selected_issue().unwrap();
    let event = manager.handle_key_events(key(KeyCode::Enter)).unwrap();
    assert!(
        matches!(&event, Some(AppEvent::View(entry)) if entry.id == selected.id),
        "Enter should open the selected issue, got {event:?}",
    );
    // It is the event loop that swaps the view in, so do what it does.
    match event {
        Some(AppEvent::View(entry)) => manager.view_issue(entry),
        _ => unreachable!(),
    }
    assert!(matches!(
        manager.active().unwrap().view,
        TabView::IssueDetail(_)
    ));
    manager.handle_key_events(key(KeyCode::Esc)).unwrap();
    assert!(matches!(
        manager.active().unwrap().view,
        TabView::Overview(_)
    ));

    // `q` still quits.
    let event = manager.handle_key_events(key(KeyCode::Char('q'))).unwrap();
    assert_eq!(event, Some(AppEvent::Quit));
}

// --- per-tab state --------------------------------------------------------

/// Each tab has its own view state, and switching tabs preserves it -
/// including being deep inside an issue's detail view.
#[test]
fn each_tab_keeps_its_own_view_state() {
    // The repos themselves are only needed to keep their tempdirs alive.
    let (_root, alpha, beta) = two_discovered_repos();
    let mut manager = manager_of(&[&alpha, &beta]);

    // Select an issue in tab 0 and open its detail view.
    manager.handle_key_events(key(KeyCode::Char('j'))).unwrap();
    render(&manager, area());
    let alpha_issue = manager.get_selected_issue().unwrap();
    manager.view_issue(alpha_issue.clone());
    assert!(matches!(manager.tabs[0].view, TabView::IssueDetail(_)));

    // Tab 1 has its own view state: an overview of its own, with its own
    // selection.
    manager.select_tab(1);
    manager.handle_key_events(key(KeyCode::Char('j'))).unwrap();
    render(&manager, area());
    assert!(matches!(manager.tabs[1].view, TabView::Overview(_)));
    let beta_issue = manager.get_selected_issue().unwrap();
    assert_ne!(beta_issue.id, alpha_issue.id);

    // Switching back restores tab 0 exactly as it was left: still deep in
    // the detail view of the same issue.
    manager.select_tab(0);
    match &manager.tabs[0].view {
        TabView::IssueDetail(widget) => assert_eq!(widget.get_issue().id, alpha_issue.id),
        other => panic!("tab 0 should still show an issue detail, got {other:?}"),
    }
}

/// Refreshing rebuilds only the tab the user acted on, because each rebuild
/// costs a `git worktree add`.
#[test]
fn refresh_rebuilds_only_the_active_tab() {
    let (_root, alpha, beta) = two_discovered_repos();
    let mut manager = manager_of(&[&alpha, &beta]);
    assert_eq!(issue_count(&manager, 0), Some(1));
    assert_eq!(issue_count(&manager, 1), Some(1));

    // A new issue lands in both repos behind the TUI's back.
    alpha.add_issue("a third issue");
    beta.add_issue("a fourth issue");

    // Only the active tab notices.
    manager.select_tab(0);
    manager.refresh_active();
    assert_eq!(issue_count(&manager, 0), Some(2), "tab 0 was acted on");
    assert_eq!(
        issue_count(&manager, 1),
        Some(1),
        "tab 1 must not have been rebuilt"
    );

    // Switching to tab 1 and refreshing there picks up its own change.
    manager.select_tab(1);
    manager.refresh_active();
    assert_eq!(issue_count(&manager, 1), Some(2));

    // A refresh keeps the selection, so the user does not lose their place.
    manager.handle_key_events(key(KeyCode::Char('j'))).unwrap();
    render(&manager, area());
    let selected = manager.get_selected_issue().unwrap();
    manager.refresh_active();
    render(&manager, area());
    assert_eq!(manager.get_selected_issue().unwrap().id, selected.id);
}

// --- a repo with no issue database ---------------------------------------

/// A repo with no issue branch shows why, and refuses to be mutated rather
/// than creating one.
///
/// A real scan filters a branch-less repo out before it ever becomes a tab, so
/// this drives the tab-opening path directly - the guard it pins down is still
/// load-bearing for the window between the scan and the open, where a repo's
/// issue branch can go away.
#[test]
fn a_repo_without_an_issue_database_is_read_only() {
    let alpha = TestRepo::new();
    let empty = TestRepo::new();
    alpha.add_issue("first issue");
    assert_eq!(empty.issue_branch(), BranchLocation::Missing);

    let mut manager = manager_of(&[&alpha, &empty]);
    assert_eq!(manager.tabs.len(), 2);

    // The branch-less repo is still a tab, and the app is still alive.
    let text = all_text(&render(&manager, area()));
    assert!(
        !text.contains("no issue database"),
        "the active tab is the good repo: {text}"
    );
    manager.select_tab(1);
    let text = all_text(&render(&manager, area()));
    assert!(text.contains("no issue database"), "{text}");

    // It is not selectable for anything: every key that would touch the
    // database produces nothing.
    for code in [
        KeyCode::Char('n'),
        KeyCode::Char('c'),
        KeyCode::Char('e'),
        KeyCode::Char('s'),
        KeyCode::Char('t'),
        KeyCode::Char('a'),
        KeyCode::Char('j'),
        KeyCode::Char('k'),
        KeyCode::Enter,
    ] {
        let event = manager.handle_key_events(key(code)).unwrap();
        assert!(event.is_none(), "{code:?} must not mutate a missing db");
        // `s`, `t` and `a` open popups; close it so the next key in the list
        // reaches the tab rather than the popup.
        manager.handle_key_events(key(KeyCode::Esc)).unwrap();
    }

    // And the event loop would refuse the mutation even if it were asked.
    assert_eq!(manager.writable_target(1), None);
    assert_eq!(manager.writable_target(0), Some(target_of(&alpha)));
    assert!(!manager.tabs[1].view.is_mutable());
}

/// Opening a discovered repo must not create an issue branch in a repo that has
/// none: `Issues::new_from_git_in()` would commit a fresh orphan branch, and a
/// repo the user merely wanted to look at must not be changed.
#[test]
fn opening_a_repo_never_creates_an_issue_branch() {
    let empty = TestRepo::new();
    assert_eq!(empty.issue_branch(), BranchLocation::Missing);

    let manager = manager_of(&[&empty]);
    assert_eq!(manager.tabs.len(), 1);
    assert!(!manager.tabs[0].view.is_mutable());

    assert_eq!(
        empty.issue_branch(),
        BranchLocation::Missing,
        "opening a tab must not create the issue branch"
    );
}

/// The other half of the landmine test above: the hazard is real.  Opening a
/// discovered repository the ordinary way *does* commit an issue branch into it,
/// which is exactly what `ViewManager::new()` must not do.  If this test ever
/// stops failing to create the branch, the probe above is no longer load
/// bearing and can go away.
#[test]
fn opening_a_repo_without_a_probe_does_create_an_issue_branch() {
    let empty = TestRepo::new();
    assert_eq!(empty.issue_branch(), BranchLocation::Missing);

    let _ = entomologist::Issues::new_from_git_in(empty.path(), BRANCH).unwrap();

    assert_eq!(
        empty.issue_branch(),
        BranchLocation::Local,
        "the library auto-creates the branch, so the probe must stay"
    );
}

// --- startup --------------------------------------------------------------

/// A `--discover` scan that found nothing shows the empty screen that says so,
/// with no tab bar - a bar with no repositories to name is a strip of dead space
/// with a highlight on nothing - and no repository's view, because there is no
/// repository whose view could be shown.
#[test]
fn a_scan_that_found_nothing_renders_the_discovery_empty_state() {
    let manager = ViewManager::discovered(Vec::new());
    assert_eq!(manager.tabs.len(), 0);
    assert_eq!(manager.empty, Some(EmptyState::NothingDiscovered));
    assert!(!manager.show_tabs, "nothing to label, so no bar");

    let buf = render(&manager, area());
    let text = all_text(&buf);
    for wanted in [
        "NOTHING DISCOVERED",
        "No repositories with issues were found",
    ] {
        assert!(text.contains(wanted), "{wanted:?} is on screen:\n{text}");
    }
    // No repository's view, and no advice this screen has no business giving.
    for absent in ["ISSUES", "PREVIEW", "--discover"] {
        assert!(!text.contains(absent), "{absent:?} is not this screen:\n{text}");
    }
    // The empty state is the whole screen.
    let (top, bottom) = block_rows(&buf, "NOTHING DISCOVERED");
    assert_eq!((top, bottom), (0, area().height - 1), "{text}");
}

/// The empty screen can still be left: with no tab to bind `q` - the issue list
/// and the detail view each bind it for themselves, and neither is here - the
/// view manager binds it itself, so a launch that found nothing is not a dead
/// end that only a process kill escapes.
#[test]
fn the_empty_discovery_screen_quits_on_q() {
    let mut manager = ViewManager::discovered(Vec::new());
    let event = manager
        .handle_key_events(key(KeyCode::Char('q')))
        .unwrap();
    assert_eq!(event, Some(AppEvent::Quit), "q leaves the empty screen");
}

/// A plain launch somewhere that is not a git repository - and without a scan -
/// has no repository to show, so it says exactly that and names the flag that
/// would have found one.  It does not silently invent a repository, and it does
/// not open the process's own working directory just because it was pointed at
/// a directory that is not a repo.
#[test]
fn a_directory_that_is_not_a_git_repo_shows_a_discover_hint() {
    let dir = tempfile::tempdir().unwrap();
    let manager = ViewManager::started_in(dir.path());

    assert_eq!(manager.tabs.len(), 0, "there is no repo here to show");
    assert_eq!(manager.empty, Some(EmptyState::NotAGitRepo));

    let text = all_text(&render(&manager, area()));
    assert!(text.contains("not a git repository"), "{text}");
    assert!(text.contains("--discover"), "the message names the way in:\n{text}");
    // The discovery-empty-screen's advice, and the old add-repo ask, are both
    // the wrong message for this case.
    for absent in ["ISSUES", "NO REPOSITORIES", "NOTHING DISCOVERED"] {
        assert!(!text.contains(absent), "{absent:?} is not this screen:\n{text}");
    }
}

/// A launch with repositories to look at - here, a `--discover` scan that found
/// two - shows a tab each and the tab bar, and no empty state: the empty screen
/// is for a launch with nothing to show, not a way to interrupt someone reading
/// issues.
#[test]
fn a_startup_that_has_repositories_shows_tabs_and_no_empty_state() {
    let (_root, alpha, beta) = two_discovered_repos();
    let app = app_of(&[&alpha, &beta]);
    assert_eq!(app.view_manager.tabs.len(), 2);
    assert!(app.view_manager.show_tabs, "a scan's tabs are labelled");
    assert_eq!(app.view_manager.empty, None, "there is something to look at");

    let text = all_text(&render(&app.view_manager, area()));
    for absent in ["NOTHING DISCOVERED", "not a git repository"] {
        assert!(
            !text.contains(absent),
            "{absent:?} is not drawn over real tabs:\n{text}",
        );
    }
    assert!(text.contains("ISSUES"), "the repos are on screen:\n{text}");
}

/// The fork in the road at startup, and the reason the git repo path is
/// unchanged: a directory is not a repository, a repository is - even one with
/// no commits in it, which is still a repository the user is standing in and
/// still gets the tab it always got, dead database and all.
///
/// `is_git_repo` is the probe, so it must not write anything: opening the
/// current directory's repo goes on creating its issue branch, and creating it
/// during a probe would make entui write to repos it was only asked to look at.
#[test]
fn is_git_repo_tells_a_repository_from_a_directory_without_touching_either() {
    // A plain directory.  Tempdirs live outside every repository here, which is
    // what makes it a plain one; `repo_is_git_repo_at_any_depth` checks the
    // other side of that coin.
    let plain = tempfile::tempdir().unwrap();
    assert!(!is_git_repo(plain.path()));

    // A repository with nothing committed in it is still a repository.
    let empty = TestRepo::with_no_commits();
    assert!(is_git_repo(empty.path()));

    // A repository with commits, and one with the issue branch.
    let repo = TestRepo::new();
    assert!(is_git_repo(repo.path()));
    assert_eq!(repo.issue_branch(), BranchLocation::Missing);
    repo.add_issue("an issue");
    assert_eq!(repo.issue_branch(), BranchLocation::Local);

    // A subdirectory of a repository is inside one.
    let inside = repo.path().join("src");
    std::fs::create_dir(&inside).unwrap();
    assert!(is_git_repo(&inside));

    // A bare repository too: entui's worktree dance works there, so it gets the
    // tab it always got rather than a multi-repo view it never asked for.
    let bare = tempfile::tempdir().unwrap();
    git(bare.path(), &["init", "-q", "--bare", "."]);
    assert!(is_git_repo(bare.path()));
}

// --- per-repo views -----------------------------------------------------
/// `IssueDetailWidget` is reached through the view manager, and its rendering
/// is the same for every tab, so this keeps it used (and proves the detail
/// view is a per-tab thing).
#[test]
fn a_detail_view_is_built_per_repo() {
    let (_root, alpha, beta) = two_discovered_repos();
    let manager = manager_of(&[&alpha, &beta]);

    for (index, repo) in [&alpha, &beta].iter().enumerate() {
        let issues = entomologist::Issues::new_from_git_in(repo.path(), BRANCH).unwrap();
        let (id, issue) = issues.iter().next().unwrap();
        let entry = Entry::new_from_id_issue(id, issue);
        let widget = IssueDetailWidget::new_in(&target_of(repo), entry.clone()).unwrap();
        assert_eq!(widget.get_issue().id, entry.id);
        assert_eq!(manager.tabs[index].target, target_of(repo));
    }

    // A detail view re-reads from its own repo, so an id that isn't there -
    // deleted in another repo, or by another process - lands the tab back on
    // its issue list rather than panicking or showing a stale issue.
    let view = reloaded_detail(&target_of(&beta), "00000000000000000000000000000000");
    assert!(
        matches!(view, TabView::Overview(_)),
        "a vanished issue should fall back to that tab's list, got {view:?}"
    );
}

// --- discovery: the repositories under the directory ------------------------

// `--discover` is the only way to get more than one repository in front of
// entui, so what these tests pin down is everything on that path: that the
// repositories the scan found open as ordinary tabs, that the old `A` key is
// gone from the interface entirely, and that a scan which found nothing says
// what it looked at instead of asking for a clone.

/// A git repository at `dir/name`, with a commit and no issue database.  It sits
/// where the caller put it because that is the whole question a scan asks: not
/// "is this a repository" but "is there one under here".
fn repo_in(dir: &Path, name: &str) -> PathBuf {
    let path = dir.join(name);
    std::fs::create_dir_all(&path).unwrap();
    init_repo(&path);
    initial_commit(&path);
    path
}

/// The same, with an issue database: one issue on the issue branch, made with
/// the same call a repo makes when someone files an issue in it.
fn repo_with_issues_in(dir: &Path, name: &str) -> PathBuf {
    let path = repo_in(dir, name);
    let issues = entomologist::IssuesMut::new_from_git_in(&path, BRANCH).unwrap();
    entomologist::Issue::new(issues.path(), &Some(String::from("a discovered issue"))).unwrap();
    path
}

/// The launch's scan of `root`, with the progress report discarded: what these
/// tests follow is what the scan hands to the startup path.
fn scanned(root: &Path) -> Vec<entomologist::repo::Repo> {
    crate::discover::scan(root, &mut |_dir, _found| {})
        .expect("a scan of a tempdir must succeed")
        .repos
}

/// A whole app on discovered repositories, as `--discover` builds one.  The
/// event channel is left unstarted: what a key produces is read off
/// `ViewManager::handle_key_events`' return value.
fn app_from_discovery(repos: Vec<entomologist::repo::Repo>) -> App<'static> {
    App::new_discovered(repos)
}

/// A directory of repositories, scanned: one tab each, named by their
/// directories, with the tab bar and the issues - ordinary tabs, driven like
/// any others, the only difference being that a walk of the directory, and not
/// a list written out beforehand, chose them.
#[test]
fn a_scan_opens_one_tab_per_repository() {
    let root = tempfile::tempdir().unwrap();
    let alpha = repo_with_issues_in(root.path(), "alpha");
    let beta = repo_with_issues_in(root.path(), "projects/beta");
    // A repository with no issues in it is not offered, so the tabs that do
    // open are tabs with something to show.
    repo_in(root.path(), "no-issues");

    let repos = scanned(root.path());
    let names: Vec<&str> = repos.iter().map(|repo| repo.name.as_str()).collect();
    assert_eq!(names, ["alpha", "beta"], "{repos:?}");

    let app = app_from_discovery(repos);
    assert_eq!(app.view_manager.tabs.len(), 2);
    assert!(
        app.view_manager.show_tabs,
        "the repos a scan found are a tabbed view, tab bar and all"
    );
    assert_eq!(
        app.view_manager.empty,
        None,
        "the scan found repos, so this is not the empty screen",
    );

    let buf = render(&app.view_manager, area());
    let text = all_text(&buf);
    let tab_row = row(&buf, 0);
    assert!(
        tab_row.contains("alpha") && tab_row.contains("beta"),
        "{tab_row:?}"
    );
    assert!(is_highlighted(&buf, 0, "alpha"), "{tab_row:?}");
    assert!(text.contains("ISSUES"), "the issues are on screen:\n{text}");
    assert!(alpha.is_dir() && beta.is_dir());
}

/// The one place a scan could plausibly have left the tab bar off: a scan that
/// found a single repository, where the bar would label exactly one thing.
///
/// It does not.  `show_tabs` records *how entui was launched*, not how many
/// repositories turned up, and two things follow that are worth having pinned
/// rather than left to whichever way a future refactor happens to fall.  First,
/// the user asked to see the repositories under here, and the label is what
/// names the one that was found - a bare view would leave them unable to tell
/// "one repository" from "the current directory".  Second, branching on the
/// count would put the whole tabbed view behind a condition with two halves,
/// each needing its own tests, to save drawing a single label.
#[test]
fn a_scan_that_finds_exactly_one_repo_still_shows_the_tab_bar() {
    let root = tempfile::tempdir().unwrap();
    let alpha = repo_with_issues_in(root.path(), "alpha");
    // A second repository, with no issue database: the scan walks past it, so
    // what reaches the startup path really is a single repository.
    repo_in(root.path(), "no-issues");

    let repos = scanned(root.path());
    assert_eq!(repos.len(), 1, "{repos:?}");

    let app = app_from_discovery(repos);
    assert_eq!(app.view_manager.tabs.len(), 1);
    assert_eq!(app.view_manager.active_tab, 0);
    assert!(
        app.view_manager.show_tabs,
        "one discovered repository is still a discovery, and the bar is what names it",
    );
    assert_eq!(
        app.view_manager.empty,
        None,
        "a single repository is a result, not the empty screen",
    );
    assert!(matches!(
        &app.view_manager.tabs[0].target,
        RepoTarget::Repo(repo) if repo.path == alpha,
    ));

    // And the bar is not merely switched on: it draws the repository's name,
    // which is the entire reason a one-repo scan has one.
    let buf = render(&app.view_manager, area());
    let tab_row = row(&buf, 0);
    assert!(tab_row.contains("alpha"), "{tab_row:?}");
    assert!(is_highlighted(&buf, 0, "alpha"), "{tab_row:?}");
    assert!(
        row(&buf, 3).contains("ISSUES"),
        "the body sits below the bar, as it does with two tabs: {:?}",
        row(&buf, 3),
    );
}

/// The tabs a scan opened behave like any other tabs, including the keys that
/// only make sense with more than one of them.
#[test]
fn discovered_tabs_are_navigated_like_any_other_tabs() {
    let root = tempfile::tempdir().unwrap();
    repo_with_issues_in(root.path(), "alpha");
    repo_with_issues_in(root.path(), "beta");

    let mut app = app_from_discovery(scanned(root.path()));

    app.handle_key_events(key(KeyCode::Tab)).unwrap();
    assert_eq!(app.view_manager.active_tab, 1);
    app.handle_key_events(key(KeyCode::Char('1'))).unwrap();
    assert_eq!(app.view_manager.active_tab, 0);

    // And the tab's own keys reach it, so a discovered tab is a working tab
    // rather than a label.
    let event = app
        .view_manager
        .handle_key_events(key(KeyCode::Char('q')))
        .unwrap();
    assert!(matches!(event, Some(AppEvent::Quit)));
}

/// `A` is gone from the interface entirely, not merely unbound in one mode: it
/// opens no popup and draws nothing of one, and the keystroke is inert rather
/// than swallowed - the tab still gets the keys it normally gets.
#[test]
fn the_a_key_opens_nothing_anymore() {
    let root = tempfile::tempdir().unwrap();
    repo_with_issues_in(root.path(), "alpha");

    let mut app = app_from_discovery(scanned(root.path()));
    assert!(app.view_manager.show_tabs, "the scan's tabs are labelled");
    assert_eq!(popup_kind(&app.view_manager), None, "nothing open yet");

    app.handle_key_events(key_with(KeyCode::Char('A'), KeyModifiers::SHIFT))
        .unwrap();

    assert_eq!(popup_kind(&app.view_manager), None, "no popup");
    let text = all_text(&render(&app.view_manager, area()));
    assert!(
        !text.contains("ADD REPOSITORY"),
        "nothing of the popup may be drawn:\n{text}",
    );

    // Inert rather than swallowed: the tab still gets the keys it normally gets.
    let event = app
        .view_manager
        .handle_key_events(key(KeyCode::Char('q')))
        .unwrap();
    assert!(matches!(event, Some(AppEvent::Quit)));
}

/// A scan that found nothing draws an empty state that says what was looked for,
/// with no add-repo popup over it - there is no list to add to, only a directory
/// that turned out to hold nothing with issues in it.  The way out is a
/// different directory, and the screen says so.
#[test]
fn a_discovery_that_found_nothing_says_so() {
    let root = tempfile::tempdir().unwrap();
    // A repository here, and an ordinary directory, and neither of them has
    // anything in entui to show.
    repo_in(root.path(), "no-issues");
    std::fs::create_dir_all(root.path().join("notes")).unwrap();

    let repos = scanned(root.path());
    assert!(repos.is_empty(), "{repos:?}");

    let mut app = app_from_discovery(repos);
    assert_eq!(popup_kind(&app.view_manager), None, "no popup");

    let buf = render(&app.view_manager, area());
    let text = all_text(&buf);
    // This screen is the one *after* a `--discover` that came up empty, so it
    // says what was looked for; the `--discover` hint belongs to the
    // not-a-git-repo screen (`a_directory_that_is_not_a_git_repo_shows_a_discover_hint`),
    // where the flag has not been passed yet.
    for wanted in [
        "NOTHING DISCOVERED",
        "No repositories with issues were found",
    ] {
        assert!(text.contains(wanted), "{wanted:?} is on screen:\n{text}");
    }
    // Nothing of the old add-repo ask, and no offer of a key this screen does
    // not answer.
    for absent in ["ADD REPOSITORY", "PRESS A", "NAME", "URL"] {
        assert!(
            !text.contains(absent),
            "{absent:?} belongs to the add-repo popup, not this screen:\n{text}",
        );
    }
    // And the tab bar is not drawn over an empty screen.
    assert!(!text.contains("ISSUES"), "{text}");

    // `A` is still not bound here, and the screen can still be left.
    app.view_manager
        .handle_key_events(key_with(KeyCode::Char('A'), KeyModifiers::SHIFT))
        .unwrap();
    assert_eq!(popup_kind(&app.view_manager), None, "no popup from `A`");
    let event = app
        .view_manager
        .handle_key_events(key(KeyCode::Char('q')))
        .unwrap();
    assert!(matches!(event, Some(AppEvent::Quit)), "q leaves");
}

/// The scan report is the only thing between the user and what looks like a
/// hang, so it says both where the walk has got to and how much it has found -
/// and on a terminal it says it by rewriting its own line, which is the only way
/// to keep a scan of a home directory from printing a thousand of them.
#[test]
fn the_scan_reports_where_it_is_while_it_walks() {
    let mut progress = Progress::new(Vec::new(), false);
    progress.visited(Path::new("/home/me/projects/alpha"), 3);
    assert_eq!(
        String::from_utf8(progress.written()).unwrap(),
        "discovering... /home/me/projects/alpha (3 found)\n",
    );

    let mut progress = Progress::new(Vec::new(), true);
    progress.visited(Path::new("/home/me"), 0);
    progress.visited(Path::new("/home/me/projects"), 1);
    progress.finish();
    assert_eq!(
        String::from_utf8(progress.written()).unwrap(),
        "\r\x1b[2Kdiscovering... /home/me (0 found)\
         \r\x1b[2Kdiscovering... /home/me/projects (1 found)\n",
        "one line, rewritten, closed at the end",
    );
}

/// Without a terminal there is no line to rewrite, so the report is rare rather
/// than constant: enough to show a run is moving, not a line per directory.
#[test]
fn the_scan_report_is_rare_when_the_line_cannot_be_rewritten() {
    let mut progress = Progress::new(Vec::new(), false);
    for _ in 0..10_000 {
        progress.visited(Path::new("/"), 0);
    }
    let lines = String::from_utf8(progress.written()).unwrap();
    assert!(lines.lines().count() > 1, "some progress is reported");
    assert!(
        lines.lines().count() < 100,
        "but nowhere near one line per directory: {} lines",
        lines.lines().count(),
    );
}

/// The summary line a scan ends with, in the one number the user is reading.
#[test]
fn the_summary_counts_in_the_right_form() {
    assert_eq!(plural(0, "repository", "repositories"), "0 repositories");
    assert_eq!(plural(1, "repository", "repositories"), "1 repository");
    assert_eq!(plural(12, "repository", "repositories"), "12 repositories");
}
