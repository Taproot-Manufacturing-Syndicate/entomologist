Entomologist is a distributed, collaborative, offline-first issue tracker,
backed by git.


# Quick start

`git clone` this repo and `cargo build`.

Entomologist provides a single executable called `ent` which performs
all interaction with the issues database.  `ent --help` provides terse
usage info.

No initialization is needed, just start using `ent` inside your git repo:

```
$ git clone git@server:my-repo.git
$ cd my-repo
$ ent list
# no issues shown, unless my-repo contained some already
```

Create an issue:
```
$ ent new
# Starts your $EDITOR.  Type in the issue description, "git-commit
# style" with a title line, optionally followed by an empty line and
# free form text.
```

List issues with `ent list`.  Optionally takes a filter argument that
controls which issues are shown, see `ent list --help` for details.
For example, to show only new and backlog issues assigned to me or
unassigned, run `ent list state=new,backlog assignee=$(whoami),`.

Show all details of an issue with `ent show`.

Modify the state of an issue using `ent state`.  Supported states are New,
Backlog, InProgress, Done, and WontDo.

Assign an issue to a person using `ent assign`.  The person is just
a free-form text field for now.  Make it a name, or an email address,
or whatever you want.

Add a comment on an issue with `ent comment`.

Edit an issue or a comment with `ent edit`.

Add or remove tags on an issue using `ent tag`.


# Synchronization

Synchronize your local issue database with the server using `ent sync`.
This will:

1. Fetch the remote issue database branch into your local repo.

2. Show the list of local changes not yet on the remote.

3. Show the list of remote changes not yet incorporated into the local
   branch.

4. Merge the branches.

5. Push the result back to the remote.

Step 4 might fail if (for example) both sides edited the same issue in
a way that git can't merge automatically.  In this case, check out the
`entomologist-data` branch, merge by hand and resolve the conflicts,
and run `ent sync` again.


# Multiple repositories

By default `ent` and `entui` work on the one repository you are standing
in.  To work across several at once, point them at a directory and let them
discover the repositories inside it — there is no manifest or list file to
maintain.  Pass `--discover`.

```bash
$ cd ~/projects
$ ent --discover list                              # every repo, one block each
$ ent --discover -r firmware new "spin up the test bench"
$ entui --discover                                 # one tab per repo
```

`--discover` walks the directory you run it in, and every git repository
underneath it that has an `entomologist-data` branch becomes a repository to
work on — sorted by path, so the same tree gives the same order every time.
Repositories that share one git repository count once: a linked worktree folds
into the checkout it was added from.  A repository with no issue branch is not
offered, and the scan creates nothing anywhere — it looks, and reports.  The
walk has no depth limit and no ignore list, so the directory you start it in is
exactly the tree that gets read; it does stop at every repository, so a
submodule or vendored checkout buried inside one never surfaces on its own.
`ent --discover` scans quietly; `entui --discover` prints where the walk has got
to on stderr before taking over the screen, and ends with a one-line summary.

`--discover` takes no directory argument: it scans the current directory, so
scanning somewhere else means running the command from there.

Within a discovery, reads search the repositories in path order and writes
target exactly one.  A command that only reads (`show`, or `state` / `assign` /
`tag` / `done-time` / `depend` with no new value) finds the issue across the
repositories, and refuses to guess if two of them carry the same issue id — pass
`--repo` to pick one.  Any command that writes requires `--repo`, unless the scan
found a single repository.  `sync` visits every repository, or just the one named
by `--repo`.  Because the scan only surfaces repositories that already have an
issue database, a read never creates one; standing in a repo and running plain
`ent` (no `--discover`) still creates its `entomologist-data` branch on first
use, as it always has.

Opening a repository does not contact its remote — it reads whatever is already
local, so a repository whose issue branch lives only on a remote shows as of
your last `git fetch` or `ent sync`.  Run `ent --discover sync` to bring every
discovered repository up to date.

`--repo` selects one of the discovered repositories, so it requires
`--discover`, and `--discover` cannot be combined with `--issues-branch`, since
each discovered repository uses its own default issue branch.  Both are mode
selectors and go *before* the subcommand — `ent --discover -r firmware list`,
never `ent list --discover` — because a flag written after the subcommand is one
of *its* arguments, and `list` has no `--repo` of its own.

In `entui`, `--discover` gives one tab per discovered repository — and the tab
bar is shown even when the scan found exactly one, so the tabs are labelled and
`Tab` / `Shift-Tab` cycle them and `1`..`9` jump to one.  Every other keystroke
acts on the highlighted repository only, including `Ctrl-S`, which syncs just
that repository.  There is nothing to append to a scan, so no key grows the set:
the repositories are simply what the scan found.

Launched without `--discover`, `entui` looks exactly as it always has — one view
of the repository you are standing in, no tab bar.  If the directory it was
launched in is not a git repository at all, there is no repository to show, so it
says so and points you at `--discover`.

# Git storage

Issues are stored in a normal orphan branch in a git repo, next to but
independent of whatever else is stored in the repo.  The default branch
name is `entomologist-data`.

Anyone who has a clone of the repo has the complete issue database.

Anyone who has write-access to the repo can modify the issue database.
The issue database branch can be modified by pull request, same as any
other branch.


# Fearful concurrency

This crate calls out to the `git` CLI for all its git operations.
git keeps all its state in the repo's .git directory, and this state
is not thread-safe. So this crate is not thread-safe. For example,
the test suite can not run reliably in cargo's default multi-threaded
mode.

This repo includes a `.cargo/config.toml` file that sets the
environment variable `RUST_TEST_THREADS = "1"`, which makes the
tests run single-threaded. Just something to be aware of.
