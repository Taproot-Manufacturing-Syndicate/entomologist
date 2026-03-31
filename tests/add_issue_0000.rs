mod common;

#[test]
fn add_issue_0000() {
    let description = String::from("the words of my issue");
    let name = String::from("A. Person");
    let email = String::from("person@place.net");

    // Make a temporary repo.
    let repo = common::make_test_repo();
    std::env::set_current_dir(&repo).unwrap();

    let issues_mut = entomologist::IssuesMut::new_from_git("entomologist-data").unwrap();

    // Add a new (first & only) issue to the entomologist data in the
    // temporary repo.
    //
    // Override the user name and email in the new git repo to something
    // known & predictable.
    //
    // FIXME: I don't know how to override creation_time.
    //
    // std::env::set_var is unsafe because the underlying libc code is
    // not threadsafe.
    //
    // See:
    // <https://doc.rust-lang.org/stable/std/env/fn.set_var.html#safety>
    //
    // It is safe to use in this test because each test in the `tests/`
    // dir runs as a separate process, and this test executable is
    // single-threaded.
    //
    // See:
    // <https://doc.rust-lang.org/book/ch11-03-test-organization.html#integration-tests>
    unsafe {
        std::env::set_var("GIT_CONFIG_COUNT", "2");
        std::env::set_var("GIT_CONFIG_KEY_0", "user.name");
        std::env::set_var("GIT_CONFIG_VALUE_0", &name);
        std::env::set_var("GIT_CONFIG_KEY_1", "user.email");
        std::env::set_var("GIT_CONFIG_VALUE_1", &email);
    }

    // Create the issue, this commits into the issues_mut gitdb_mut.
    let issue = entomologist::Issue::new(&issues_mut.path(), &Some(description.clone())).unwrap();
    println!("added issue: {issue:#?}");

    drop(issues_mut);

    // Read what entomologist put in the gitdb.
    let git_db = entomologist::gitdb::GitDb::get("entomologist-data").unwrap();
    let files_in_git = git_db.read_contents().unwrap();

    pretty_assertions::assert_eq!(files_in_git.len(), 1);

    let entomologist::gitdb::DirEntry::Directory(issue_files_in_git) =
        files_in_git.get(&issue.id).unwrap()
    else {
        panic!("read issue is not a directory");
    };

    let expected_files = entomologist::gitdb::Directory::from([
        (
            String::from("description"),
            entomologist::gitdb::DirEntry::File(description.into_bytes()),
        ),
        (
            String::from("author"),
            entomologist::gitdb::DirEntry::File(format!("{name} <{email}>").into_bytes()),
        ),
        (
            String::from("creation_time"),
            // Kinda bogus, we're just copying the chrono timestamp that
            // Issue::new() got.
            entomologist::gitdb::DirEntry::File(issue.creation_time.to_rfc3339().into_bytes()),
        ),
    ]);

    pretty_assertions::assert_eq!(issue_files_in_git, &expected_files);

    // Read the issue back with entomologist, make sure we got the same one.
    let issues = entomologist::Issues::new_from_git("entomologist-data").unwrap();
    let read_issue = issues.get_issue(&issue.id).unwrap();
    pretty_assertions::assert_eq!(&issue, read_issue);
}
