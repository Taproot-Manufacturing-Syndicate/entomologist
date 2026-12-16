//! Entomologist is a distributed, collaborative, offline-first issue tracker, backed by git.
//!
//! *Entomologist: A scientist who studies bugs.*

use std::str::FromStr;

pub mod discover;
pub mod git;
pub mod gitdb;
pub mod repo;

pub mod comment;
pub use comment::Comment;

pub mod issue;
pub use issue::Issue;
pub use issue::IssueError;
pub use issue::State;

pub mod issues;
pub use issues::Issues;

pub mod issues_mut;
pub use issues_mut::IssuesMut;

#[derive(Debug, thiserror::Error)]
pub enum ParseFilterError {
    #[error("Failed to parse filter")]
    ParseError,
    #[error(transparent)]
    IssueParseError(#[from] crate::issue::IssueError),
    #[error(transparent)]
    ChronoParseError(#[from] chrono::format::ParseError),
}

// FIXME: It's easy to imagine a full dsl for filtering issues, for now
// i'm starting with obvious easy things.  Chumsky looks appealing but
// more research is needed.
#[derive(Debug)]
pub struct Filter<'a> {
    pub include_states: std::collections::HashSet<crate::issue::State>,
    pub include_assignees: std::collections::HashSet<&'a str>,
    pub include_tags: std::collections::HashSet<&'a str>,
    pub exclude_tags: std::collections::HashSet<&'a str>,
    pub start_done_time: Option<chrono::DateTime<chrono::Local>>,
    pub end_done_time: Option<chrono::DateTime<chrono::Local>>,
}

impl<'a> Default for Filter<'a> {
    fn default() -> Self {
        Self::new()
    }
}

impl<'a> Filter<'a> {
    pub fn new() -> Filter<'a> {
        Self {
            include_states: std::collections::HashSet::<crate::issue::State>::from([
                State::InProgress,
                State::Blocked,
                State::Backlog,
                State::New,
            ]),
            include_assignees: std::collections::HashSet::<&'a str>::new(),
            include_tags: std::collections::HashSet::<&'a str>::new(),
            exclude_tags: std::collections::HashSet::<&'a str>::new(),
            start_done_time: None,
            end_done_time: None,
        }
    }

    pub fn parse(&mut self, filter_str: &'a str) -> Result<(), ParseFilterError> {
        let tokens: Vec<&str> = filter_str.split("=").collect();
        if tokens.len() != 2 {
            return Err(ParseFilterError::ParseError);
        }

        match tokens[0] {
            "state" => {
                self.include_states.clear();
                for s in tokens[1].split(",") {
                    self.include_states
                        .insert(crate::issue::State::from_str(s)?);
                }
            }

            "assignee" => {
                self.include_assignees.clear();
                for s in tokens[1].split(",") {
                    self.include_assignees.insert(s);
                }
            }

            "tag" => {
                self.include_tags.clear();
                self.exclude_tags.clear();
                for s in tokens[1].split(",") {
                    if s.is_empty() {
                        return Err(ParseFilterError::ParseError);
                    }
                    if s.chars().nth(0).unwrap() == '-' {
                        self.exclude_tags.insert(&s[1..]);
                    } else {
                        self.include_tags.insert(s);
                    }
                }
            }

            "done-time" => {
                self.start_done_time = None;
                self.end_done_time = None;
                let times: Vec<&str> = tokens[1].split("..").collect();
                if times.len() > 2 {
                    return Err(ParseFilterError::ParseError);
                }
                if !times[0].is_empty() {
                    self.start_done_time = Some(
                        chrono::DateTime::parse_from_rfc3339(times[0])?
                            .with_timezone(&chrono::Local),
                    );
                }
                if !times[1].is_empty() {
                    self.end_done_time = Some(
                        chrono::DateTime::parse_from_rfc3339(times[1])?
                            .with_timezone(&chrono::Local),
                    );
                }
            }

            _ => {
                println!("unknown filter string {filter_str:?}");
                return Err(ParseFilterError::ParseError);
            }
        }

        Ok(())
    }
}
