use std::path::Path;

use clap::Parser;

use entomologist::issue::State;
use entomologist::repo::Repo;

/// The branch `ent` uses for a single repository's issues when the user
/// doesn't name one with --issues-branch.
const DEFAULT_ISSUES_BRANCH: &str = "entomologist-data";

#[derive(Debug, clap::Parser)]
#[command(version, about, long_about = None)]
struct Args {
    /// Branch containing issues.
    #[arg(short = 'b', long, default_value_t = String::from(DEFAULT_ISSUES_BRANCH))]
    issues_branch: String,

    /// Work across every repository with an issue database under the current
    /// directory, found by scanning the filesystem.
    ///
    /// Without this, ent works on the repository in the current directory.
    /// With it, each discovered repository carries its own issue branch, so
    /// --issues-branch no longer applies.
    ///
    /// Like --repo this is a mode selector, so it goes before the subcommand:
    /// `ent --discover list`, never `ent list --discover`.
    //
    // Deliberately not `global`.  A global flag is also validated against the
    // subcommand's own matches, where its siblings are not visible, and that is
    // fatal for --repo's `requires`: declared alongside `global`, it would
    // reject the well-formed `ent --discover list --repo alpha`, because the
    // subcommand's matches hold --repo but never the parent's --discover.  A
    // hand-rolled check stood in for that declaration until both flags were made
    // top-level-only.
    #[arg(long = "discover", conflicts_with = "issues_branch")]
    discover: bool,

    /// Repository to operate on, by directory name (basename) or path; the
    /// default is every discovered repository.  It names one repository out of
    /// the set --discover scans for, so it requires --discover, and - like
    /// --discover - it goes before the subcommand.
    //
    // The conflict with --issues-branch is declared here too, and not only
    // because --discover declares it: clap drops a `requires` requirement when
    // the required argument conflicts with something the user actually typed.
    // `--repo alpha --issues-branch foo` would therefore get past `requires`
    // (--discover would settle it, but --discover cannot be added, conflicting
    // as it does with the --issues-branch already there), and --repo would be
    // parsed and then never read.  Conflicting directly closes that gap;
    // main()'s debug_assert is what notices if it ever opens again.
    #[arg(
        short = 'r',
        long = "repo",
        value_name = "REPO",
        requires = "discover",
        conflicts_with = "issues_branch"
    )]
    repo: Option<String>,

    /// Type of behavior/output.
    #[command(subcommand)]
    command: Commands,
}

/// The commands that the `ent` command line utility can handle.
#[derive(clap::Subcommand, Debug)]
enum Commands {
    /// List issues.
    List {
        /// Filter strings, describes issues to include in the list.
        /// Each filter string is of the form "name=condition".
        /// The supported names and their matching conditions are:
        ///
        /// "state": Comma-separated list of states to list.
        /// Example: "state=new,backlog".  Defaults to
        /// "new,backlog,blocked,inprogress".
        ///
        /// "assignee": Comma-separated list of assignees to include in
        /// the list.  The empty string includes issues with no assignee.
        /// Example: "assignee=seb," lists issues assigned to "seb" and
        /// issues without an assignee.  Defaults to include all issues.
        ///
        /// "tag": Comma-separated list of tags to include, or exclude
        /// if prefixed with "-".  Example: "tag=bug,-docs" shows issues
        /// that are tagged "bug" and not tagged "docs".  Defaults to
        /// including all tags and excluding none.
        ///
        /// "done-time": Time range of issue completion, in the form
        /// `[START]..[END]`.  Includes issues that were marked Done
        /// between START and END.  START and END are both in RFC 3339
        /// format, e.g. "YYYY-MM-DDTHH:MM:SS[+-]HH:MM".  If START
        /// is omitted, defaults to the beginning of time.  If END is
        /// omitted, defaults to the end of time.
        filter: Vec<String>,
    },

    /// Create a new issue.
    New { description: Option<String> },

    /// Edit the description of an Issue or a Comment.
    Edit { uuid: String },

    /// Show the full description of an issue.
    Show {
        issue_id: String,

        /// Only show the most recent N comments.
        #[arg(long)]
        comments: Option<u32>,
    },

    /// Modify the state of an issue (New, Backlog, Blocked, InProgress, Done, WontDo).
    State {
        issue_id: String,
        new_state: Option<State>,
    },

    /// Create a new comment on an issue.
    Comment {
        issue_id: String,
        description: Option<String>,
    },

    /// Sync entomologist data with remote.  This fetches from the remote,
    /// merges the remote entomologist data branch with the local one,
    /// and pushes the result back to the remote.
    Sync {
        /// Name of the git remote to sync with.
        #[arg(default_value_t = String::from("origin"))]
        remote: String,
    },

    /// Get or set the Assignee field of an Issue.
    Assign {
        issue_id: String,
        new_assignee: Option<String>,
    },

    /// Add or remove a Tag to/from an Issue, or list the Tags on an Issue.
    Tag {
        issue_id: String,

        /// Can be "TAG" to add the tag, or "-TAG" to remove the tag, or omit to list the current tags.
        #[arg(allow_hyphen_values = true)]
        tag: Option<String>,
    },

    /// Get or set the `done_time` of the Issue.
    DoneTime {
        issue_id: String,
        done_time: Option<String>,
    },

    /// get or add a dependency to the issue
    Depend {
        issue_id: String,
        dependency_id: Option<String>,
    },
}

/// The repository that a command operates on.
///
/// These two cases are deliberately kept apart, because they differ in one
/// important way: opening the issue branch of `Target::Cwd` auto-creates the
/// branch when it doesn't exist (the long-standing behavior of `ent` in a
/// single repo), while opening the issue branch of `Target::Repo` only ever
/// reads a branch that is already there.  That keeps a read-only
/// `ent --discover list` from committing a new branch into every repo it passes.
#[derive(Debug)]
enum Target<'a> {
    /// The repository in the current working directory.
    Cwd,
    /// One repository the `--discover` scan found.
    Repo(&'a Repo),
}

impl Target<'_> {
    /// Open the issue branch read-only.
    fn open(&self, args: &Args) -> anyhow::Result<entomologist::Issues> {
        match self {
            Target::Cwd => Ok(entomologist::Issues::new_from_git(&args.issues_branch)?),
            Target::Repo(repo) => {
                Ok(entomologist::Issues::new_from_git_in(&repo.path, &repo.branch)?)
            }
        }
    }

    /// Open the issue branch read-write.
    fn open_mut(&self, args: &Args) -> anyhow::Result<entomologist::IssuesMut> {
        match self {
            Target::Cwd => Ok(entomologist::IssuesMut::new_from_git(&args.issues_branch)?),
            Target::Repo(repo) => {
                Ok(entomologist::IssuesMut::new_from_git_in(&repo.path, &repo.branch)?)
            }
        }
    }

    /// Run `entomologist::git::sync()` against this repo, returning the
    /// (remote, branch) pair it synced.  A discovered repo syncs with its
    /// default remote; the cwd repo takes the remote from the command line, as
    /// it always has.
    fn sync(&self, args: &Args, cwd_remote: &str) -> anyhow::Result<(String, String)> {
        let (remote, branch): (&str, &str) = match self {
            Target::Cwd => (cwd_remote, &args.issues_branch),
            Target::Repo(repo) => (&repo.remote, &repo.branch),
        };
        let issues = self.open_mut(args)?;
        entomologist::git::sync(issues.path(), remote, branch)?;
        Ok((remote.to_string(), branch.to_string()))
    }

    /// A prefix that identifies this repo on stdout, empty when only one repo
    /// is in play (so single-repo output is unchanged).
    fn prefix(&self) -> String {
        match self {
            Target::Cwd => String::new(),
            Target::Repo(repo) => format!("{}: ", repo.name),
        }
    }
}

fn run_command(args: &Args, target: &Target) -> anyhow::Result<()> {
    let prefix = target.prefix();
    match &args.command {
        Commands::List { filter } => {
            if let Target::Repo(repo) = target {
                // Several repos are listed back to back, so label them.
                println!("== {} ==", repo.name);
            }
            let issues = target.open(args)?;
            let filter = {
                let mut f = entomologist::Filter::new();
                for filter_str in filter {
                    f.parse(filter_str)?;
                }
                f
            };

            let mut uuids_by_state = std::collections::HashMap::<
                entomologist::issue::State,
                Vec<&entomologist::issue::IssueHandle>,
            >::new();
            for (uuid, issue) in issues.iter() {
                if !filter.include_states.contains(&issue.state) {
                    continue;
                }
                if !filter.include_assignees.is_empty() {
                    let assignee = match &issue.assignee {
                        Some(assignee) => assignee,
                        None => "",
                    };
                    if !filter.include_assignees.contains(assignee) {
                        continue;
                    }
                }

                if !filter.include_tags.is_empty() && !issue.has_any_tag(&filter.include_tags) {
                    continue;
                }
                if !filter.exclude_tags.is_empty() && issue.has_any_tag(&filter.exclude_tags) {
                    continue;
                }

                if let Some(issue_done_time) = issue.done_time {
                    if let Some(start_done_time) = filter.start_done_time
                        && start_done_time > issue_done_time
                    {
                        continue;
                    }
                    if let Some(end_done_time) = filter.end_done_time
                        && end_done_time < issue_done_time
                    {
                        continue;
                    }
                }

                // This issue passed all the filters, include it in list.
                uuids_by_state.entry(issue.state).or_default().push(uuid);
            }

            use entomologist::issue::State;
            for state in [
                State::InProgress,
                State::Blocked,
                State::Backlog,
                State::New,
                State::Done,
                State::WontDo,
            ] {
                let these_uuids = uuids_by_state.entry(state).or_default();
                if these_uuids.is_empty() {
                    continue;
                }
                these_uuids.sort_by(|a_id, b_id| {
                    let a = issues.get_issue(a_id).unwrap();
                    let b = issues.get_issue(b_id).unwrap();
                    a.creation_time.cmp(&b.creation_time)
                });
                println!("{state:?}:");
                for uuid in these_uuids {
                    let issue = issues.get_issue(uuid).unwrap();
                    let comments = match issue.comments.len() {
                        0 => String::from("   "),
                        n => format!("🗨️ {n}"),
                    };
                    let blocking_dependencies = match &issue.dependencies {
                        None => String::from("   "),
                        Some(dependencies) => {
                            let mut count: usize = 0;
                            for dep_id in dependencies {
                                if let Some(d) = issues.get_issue(dep_id)
                                    && d.state != entomologist::issue::State::Done
                                    && d.state != entomologist::issue::State::WontDo
                                {
                                    count += 1;
                                }
                            }
                            match count {
                                0 => String::from("   "),
                                _ => format!("⌛{count}"),
                            }
                        }
                    };
                    let assignee = match &issue.assignee {
                        Some(assignee) => format!(" (👉 {assignee})"),
                        None => String::from(""),
                    };
                    let tags = match &issue.tags.len() {
                        0 => String::from(""),
                        _ => {
                            // Could use `format!(" {:?}", issue.tags)`
                            // here, but that results in `["tag1", "TAG2",
                            // "i-am-also-a-tag"]` and i don't want the
                            // double-quotes around each tag.
                            let mut tags = String::from(" [");
                            let mut separator = "";
                            for tag in &issue.tags {
                                tags.push_str(separator);
                                tags.push_str(tag);
                                separator = ", ";
                            }
                            tags.push(']');
                            tags
                        }
                    };
                    println!(
                        "{}  {} {}  {}{}{}",
                        uuid,
                        comments,
                        blocking_dependencies,
                        issue.title(),
                        assignee,
                        tags
                    );
                }
                println!();
            }
        }

        Commands::New { description } => {
            let issues = target.open_mut(args)?;
            match entomologist::issue::Issue::new(issues.path(), description) {
                Err(entomologist::issue::IssueError::EmptyDescription) => {
                    println!("no new issue created");
                    return Ok(());
                }
                Err(e) => {
                    return Err(e.into());
                }
                Ok(issue) => {
                    println!("created new issue '{}'", issue.title());
                    println!("ID: {}", issue.id);
                    return Ok(());
                }
            }
        }

        Commands::Edit { uuid } => {
            let mut issues = target.open_mut(args)?;
            if let Some(issue) = issues.get_issue_mut(uuid) {
                match issue.edit_description() {
                    Err(entomologist::issue::IssueError::EmptyDescription) => {
                        println!("aborted issue edit");
                        return Ok(());
                    }
                    Err(e) => return Err(e.into()),
                    Ok(()) => return Ok(()),
                }
            }
            // No issue by that ID, check all the comments.
            for (_, issue) in issues.iter_mut() {
                for comment in issue.comments.iter_mut() {
                    if comment.uuid == *uuid {
                        match comment.edit_description() {
                            Err(entomologist::comment::CommentError::EmptyDescription) => {
                                println!("aborted comment edit");
                                return Ok(());
                            }
                            Err(e) => return Err(e.into()),
                            Ok(()) => return Ok(()),
                        }
                    }
                }
            }
            return Err(anyhow::anyhow!(
                "no issue or comment with uuid {} found",
                uuid
            ));
        }

        Commands::Show { issue_id, comments } => {
            let issues = target.open(args)?;
            let Some(issue) = issues.get_issue(issue_id) else {
                return Err(anyhow::anyhow!("issue {} not found", issue_id));
            };
            println!("{prefix}issue {issue_id}");
            println!("author: {}", issue.author);
            if !issue.tags.is_empty() {
                print!("tags: ");
                let mut separator = "";
                for tag in &issue.tags {
                    print!("{separator}{tag}");
                    separator = ", ";
                }
                println!();
            }
            println!("creation_time: {}", issue.creation_time);
            if let Some(done_time) = &issue.done_time {
                println!("done_time: {done_time}");
            }
            println!("state: {:?}", issue.state);
            if let Some(dependencies) = &issue.dependencies {
                print!("dependencies: ");
                let mut separator = "";
                for dep_id in dependencies {
                    let emoji = match issues.get_issue(dep_id) {
                        None => "☠️ ",
                        Some(d) => match d.state {
                            entomologist::issue::State::New => "⌛",
                            entomologist::issue::State::Backlog => "⌛",
                            entomologist::issue::State::Blocked => "⌛",
                            entomologist::issue::State::InProgress => "⌛",
                            entomologist::issue::State::Done => "✅",
                            entomologist::issue::State::WontDo => "❌",
                        },
                    };
                    print!("{separator}{emoji} {dep_id}");
                    separator = ", "
                }
                println!();
            }
            if let Some(assignee) = &issue.assignee {
                println!("assignee: {assignee}");
            }
            println!();
            println!("{}", issue.description);
            let total = issue.comments.len();
            let start = match comments {
                Some(n) => total.saturating_sub(*n as usize),
                None => 0,
            };
            if let Some(n) = comments
                && *n > 0
                && *n < total as u32
            {
                println!("\n(showing last {n} of {total} comments)");
            }
            for comment in &issue.comments[start..] {
                println!();
                println!("comment: {}", comment.uuid);
                println!("author: {}", comment.author);
                println!("creation_time: {}", comment.creation_time);
                println!();
                println!("{}", comment.description);
            }
        }

        Commands::State {
            issue_id,
            new_state,
        } => match new_state {
            Some(new_state) => {
                let mut issues = target.open_mut(args)?;
                match issues.get_issue_mut(issue_id) {
                    Some(issue) => {
                        let current_state = issue.state;
                        issue.set_state(*new_state)?;
                        println!("{prefix}issue: {issue_id}");
                        println!("state: {current_state} -> {new_state}");
                    }
                    None => {
                        return Err(anyhow::anyhow!("issue {} not found", issue_id));
                    }
                }
            }
            None => {
                let issues = target.open(args)?;
                match issues.get_issue(issue_id) {
                    Some(issue) => {
                        println!("{prefix}issue: {issue_id}");
                        println!("state: {}", issue.state);
                    }
                    None => {
                        return Err(anyhow::anyhow!("issue {} not found", issue_id));
                    }
                }
            }
        },

        Commands::Comment {
            issue_id,
            description,
        } => {
            let mut issues = target.open_mut(args)?;
            let Some(issue) = issues.get_issue_mut(issue_id) else {
                return Err(anyhow::anyhow!("issue {} not found", issue_id));
            };
            match issue.add_comment(description) {
                Err(entomologist::issue::IssueError::CommentError(
                    entomologist::comment::CommentError::EmptyDescription,
                )) => {
                    println!("aborted new comment");
                    return Ok(());
                }
                Err(e) => {
                    return Err(e.into());
                }
                Ok(comment_id) => {
                    println!("created new comment {} on issue {}", &comment_id, &issue_id);
                }
            }
        }

        Commands::Sync { remote } => {
            let (remote, branch) = target.sync(args, remote)?;
            println!("{prefix}synced {branch:?} with {remote:?}");
        }

        Commands::Assign {
            issue_id,
            new_assignee,
        } => match new_assignee {
            Some(new_assignee) => {
                let mut issues = target.open_mut(args)?;
                let Some(issue) = issues.get_issue_mut(issue_id) else {
                    return Err(anyhow::anyhow!("issue {} not found", issue_id));
                };
                let old_assignee: String = match &issue.assignee {
                    Some(assignee) => assignee.clone(),
                    None => String::from("None"),
                };
                if new_assignee.is_empty() {
                    issue.set_assignee(None)?;
                    println!("{prefix}issue: {issue_id}");
                    println!("assignee: {old_assignee} -> None");
                } else {
                    issue.set_assignee(Some(new_assignee))?;
                    println!("{prefix}issue: {issue_id}");
                    println!("assignee: {old_assignee} -> {new_assignee}");
                }
            }
            None => {
                let issues = target.open(args)?;
                let Some(original_issue) = issues.get_issue(issue_id) else {
                    return Err(anyhow::anyhow!("issue {} not found", issue_id));
                };
                let old_assignee: String = match &original_issue.assignee {
                    Some(assignee) => assignee.clone(),
                    None => String::from("None"),
                };
                println!("{prefix}issue: {issue_id}");
                println!("assignee: {old_assignee}");
            }
        },

        Commands::Tag { issue_id, tag } => match tag {
            Some(tag) => {
                // Add or remove tag.
                if tag.is_empty() {
                    return Err(anyhow::anyhow!("invalid zero-length tag"));
                }
                let mut issues = target.open_mut(args)?;
                let Some(issue) = issues.get_issue_mut(issue_id) else {
                    return Err(anyhow::anyhow!("issue {} not found", issue_id));
                };
                if let Some(tag) = tag.strip_prefix('-') {
                    issue.remove_tag(tag)?;
                } else {
                    issue.add_tag(tag)?;
                }
            }
            None => {
                // Just list the tags.
                let issues = target.open(args)?;
                let Some(issue) = issues.get_issue(issue_id) else {
                    return Err(anyhow::anyhow!("issue {} not found", issue_id));
                };
                match &issue.tags.len() {
                    // Deliberately unprefixed, like the tag list below: this
                    // is ent's existing output and single-repo users must not
                    // see it change.
                    0 => println!("no tags"),
                    _ => {
                        // Could use `format!(" {:?}", issue.tags)`
                        // here, but that results in `["tag1", "TAG2",
                        // "i-am-also-a-tag"]` and i don't want the
                        // double-quotes around each tag.
                        for tag in &issue.tags {
                            println!("{tag}");
                        }
                    }
                }
            }
        },

        Commands::DoneTime {
            issue_id,
            done_time,
        } => match done_time {
            Some(done_time) => {
                // Add or remove tag.
                let mut issues = target.open_mut(args)?;
                let Some(issue) = issues.get_issue_mut(issue_id) else {
                    return Err(anyhow::anyhow!("issue {} not found", issue_id));
                };
                let done_time = match chrono::DateTime::parse_from_rfc3339(done_time) {
                    Ok(done_time) => done_time.with_timezone(&chrono::Local),
                    Err(e) => {
                        eprintln!("failed to parse done-time from {done_time}");
                        return Err(e.into());
                    }
                };
                issue.set_done_time(done_time)?;
            }
            None => {
                let issues = target.open(args)?;
                let Some(issue) = issues.get_issue(issue_id) else {
                    return Err(anyhow::anyhow!("issue {} not found", issue_id));
                };
                match &issue.done_time {
                    Some(done_time) => println!("{prefix}done_time: {done_time}"),
                    None => println!("{prefix}None"),
                };
            }
        },

        Commands::Depend {
            issue_id,
            dependency_id,
        } => match dependency_id {
            Some(dep_id) => {
                let mut issues = target.open_mut(args)?;
                if let Some(_dep_issue) = issues.get_issue(dep_id) {
                    if let Some(issue) = issues.get_issue_mut(issue_id) {
                        issue.add_dependency(dep_id.clone())?;
                    } else {
                        Err(anyhow::anyhow!("issue {} not found", issue_id))?;
                    };
                } else {
                    Err(anyhow::anyhow!("dependency {} not found", dep_id))?;
                };
            }
            None => {
                let issues = target.open(args)?;
                let Some(issue) = issues.get_issue(issue_id) else {
                    Err(anyhow::anyhow!("issue {} not found", issue_id))?
                };
                println!("{prefix}DEPENDENCIES:");
                if let Some(list) = &issue.dependencies {
                    for dependency in list {
                        println!("{dependency}");
                    }
                } else {
                    println!("NONE");
                }
            }
        },
    }

    Ok(())
}

/// The issue id of a command that only *reads* the issue.
///
/// Read-only commands can locate the issue themselves by searching the
/// discovered repos, so they don't need `--repo`.  Every other command writes,
/// and writes are never spread across repos.
fn read_only_issue_id(args: &Args) -> Option<&str> {
    match &args.command {
        Commands::Show { issue_id, .. } => Some(issue_id),
        Commands::State {
            issue_id,
            new_state: None,
        } => Some(issue_id),
        Commands::Assign {
            issue_id,
            new_assignee: None,
        } => Some(issue_id),
        Commands::Tag { issue_id, tag: None } => Some(issue_id),
        Commands::DoneTime {
            issue_id,
            done_time: None,
        } => Some(issue_id),
        Commands::Depend {
            issue_id,
            dependency_id: None,
        } => Some(issue_id),
        _ => None,
    }
}

/// The repos a `--repo` selector picks out of the discovered list: one named
/// repo, or all of them in scan order.
fn selected_repos<'a>(args: &Args, repos: &'a [Repo]) -> anyhow::Result<Vec<&'a Repo>> {
    match &args.repo {
        Some(sel) => Ok(vec![select_repo(repos, sel)?]),
        None => Ok(repos.iter().collect()),
    }
}

/// The one discovered repo `--repo` names, matched by directory basename or by
/// path.
///
/// Two spellings are accepted because the two ways a user reaches for a repo
/// differ: from inside the scan root they name its directory (`--repo alpha`),
/// and from anywhere they can name it by path (`--repo /home/me/src/alpha`,
/// matched after making the argument absolute so a relative path typed under the
/// scan root still resolves).  A selector that names nothing, or that names two
/// repositories - discovery permits two repositories to share a directory name -
/// is refused rather than guessed at.
fn select_repo<'a>(repos: &'a [Repo], sel: &str) -> anyhow::Result<&'a Repo> {
    let sel_abs = std::path::absolute(sel).ok();
    let found: Vec<&Repo> = repos
        .iter()
        .filter(|repo| {
            repo.name == sel || repo.path == Path::new(sel) || sel_abs.as_ref() == Some(&repo.path)
        })
        .collect();
    match found.as_slice() {
        [repo] => Ok(repo),
        [] => Err(anyhow::anyhow!(
            "--repo {sel:?} matches no discovered repository; the scan found: {}",
            repo_names(repos),
        )),
        many => Err(anyhow::anyhow!(
            "--repo {sel:?} matches {} of the discovered repositories ({}); name one by its path",
            many.len(),
            many.iter()
                .map(|repo| repo.name.as_str())
                .collect::<Vec<&str>>()
                .join(", "),
        )),
    }
}

fn repo_names(repos: &[Repo]) -> String {
    repos
        .iter()
        .map(|repo| repo.name.as_str())
        .collect::<Vec<&str>>()
        .join(", ")
}

/// The single repo a read-only command should use, finding the issue by
/// searching the discovered repos in scan order.
fn read_target<'a>(
    args: &Args,
    repos: &'a [Repo],
    issue_id: &str,
) -> anyhow::Result<&'a Repo> {
    let mut found = Vec::<&Repo>::new();
    for repo in selected_repos(args, repos)? {
        let issues = entomologist::Issues::new_from_git_in(&repo.path, &repo.branch).map_err(
            |e| {
                anyhow::Error::new(e).context(format!("failed to read issues from {}", repo.name))
            },
        )?;
        if issues.get_issue(issue_id).is_some() {
            found.push(repo);
        }
    }

    match found.as_slice() {
        [] => Err(anyhow::anyhow!(
            "issue {} not found in the discovered repositories ({}: {})",
            issue_id,
            repos.len(),
            repo_names(repos),
        )),
        // Two repos that share history can legitimately carry the same issue
        // id (ids are just directory names), so a duplicate id is ambiguous
        // rather than something to guess at.
        [repo] => Ok(repo),
        _ => Err(anyhow::anyhow!(
            "issue {} exists in {} of the discovered repositories: {}; specify one with --repo",
            issue_id,
            found.len(),
            found
                .iter()
                .map(|repo| repo.name.as_str())
                .collect::<Vec<&str>>()
                .join(", "),
        )),
    }
}

/// The single repo a write command should use.  Writes are never spread
/// across repos, so `--repo` is required unless exactly one repo was discovered
/// and leaves no choice to make.
fn write_target<'a>(args: &Args, repos: &'a [Repo]) -> anyhow::Result<&'a Repo> {
    match &args.repo {
        Some(_) => selected_repos(args, repos).map(|repos| repos[0]),
        None if repos.len() == 1 => Ok(&repos[0]),
        None => Err(anyhow::anyhow!(
            "writing needs --repo, to name one of the {} discovered repositories: {}",
            repos.len(),
            repo_names(repos),
        )),
    }
}

/// Run a command against every repository the scan finds under the current
/// directory.
fn run_discovered(args: &Args) -> anyhow::Result<()> {
    let cwd = std::env::current_dir()?;
    // The scan runs quietly: unlike the entui launch, `ent --discover` is a
    // command whose output may be piped, so a progress line would be noise.
    let discovery = entomologist::discover::discover(&cwd, &mut |_dir, _found| {});
    let repos = discovery.repos;
    if repos.is_empty() {
        return Err(anyhow::anyhow!(
            "--discover found no repository with an issue database under {}",
            cwd.display(),
        ));
    }

    // Every discovered repo already has an issue database - that is the one
    // thing the scan tested for - so fanning a read or a `sync` out over them
    // can never be the thing that invents a branch in a repo that never had
    // one: the auto-creating `open_mut()` is only reached for a repo the scan
    // vouched for.  (The single-repo `Target::Cwd` path is untouched:
    // auto-creating the branch is still what plain `ent sync` has always done.)
    match &args.command {
        Commands::List { .. } | Commands::Sync { .. } => {
            // These two commands visit several repos; everything else runs
            // against exactly one.
            let mut failed = false;
            for repo in selected_repos(args, &repos)? {
                if let Err(e) = run_command(args, &Target::Repo(repo)) {
                    eprintln!("{}: {e:#}", repo.name);
                    failed = true;
                }
            }
            if failed {
                return Err(anyhow::anyhow!(
                    "some discovered repositories failed; see above"
                ));
            }
            Ok(())
        }
        _ => {
            let repo = match read_only_issue_id(args) {
                Some(issue_id) => read_target(args, &repos, issue_id)?,
                None => write_target(args, &repos)?,
            };
            run_command(args, &Target::Repo(repo))
        }
    }
}

fn log_path() -> String {
    let filename = "ent.log";
    if let Some(cache) = dirs::cache_dir() {
        let dir = cache.join("entomologist");
        let _ = std::fs::create_dir_all(&dir);
        dir.join(filename)
            .into_os_string()
            .into_string()
            .unwrap_or_else(|_| "/tmp/ent.log".into())
    } else {
        "/tmp/ent.log".to_string()
    }
}

fn main() -> anyhow::Result<()> {
    simple_logging::log_to_file(log_path(), log::LevelFilter::Debug).unwrap();

    let args: Args = Args::parse();

    // `--repo` needs `--discover`, and clap enforces that (`--repo`'s
    // `requires`).  Asserted here as well because that enforcement rests on two
    // of clap's rules interacting: a `default_value` does not make an argument
    // count as typed for a conflict check, and a `requires` requirement is
    // dropped when the required argument conflicts with something that *was*
    // typed.  Either rule changing would let `--repo` parse without
    // `--discover`, and below that means silently operating on the current
    // directory while the repository the user named goes unread - so the
    // invariant is stated where breaking it would be noticed, not left implicit.
    debug_assert!(
        args.repo.is_none() || args.discover,
        "clap let --repo through without --discover; it would be ignored below",
    );

    if !args.discover {
        // Without --discover, ent operates on the repo in the current directory
        // and auto-creates its issue branch, as it always has.
        return run_command(&args, &Target::Cwd);
    }

    run_discovered(&args)
}
