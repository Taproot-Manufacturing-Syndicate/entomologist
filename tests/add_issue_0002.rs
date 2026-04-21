mod common;

#[test]
fn add_issue_0002() {
    let description = String::from("the words of my issue\n\nAre many..\nAnd more!");
    let name = String::from("Another Person");
    let email = String::from("different@place.net");
    let assignee = "You're an Assignee";

    let repo = common::make_test_repo();
    std::env::set_current_dir(&repo).unwrap();

    unsafe {
        std::env::set_var("GIT_CONFIG_COUNT", "2");
        std::env::set_var("GIT_CONFIG_KEY_0", "user.name");
        std::env::set_var("GIT_CONFIG_VALUE_0", &name);
        std::env::set_var("GIT_CONFIG_KEY_1", "user.email");
        std::env::set_var("GIT_CONFIG_VALUE_1", &email);
    }

    let issues_mut = entomologist::IssuesMut::new_from_git("entomologist-data").unwrap();

    // Create the issue.
    let issue =
        entomologist::Issue::new(&issues_mut.path(), &Some(description.clone())).unwrap();

    let issue_id = issue.id.clone();

    println!("added issue: {issue:#?}");

    // Verify no assignee file exists initially.
    drop(issues_mut);

    let git_db = entomologist::gitdb::GitDb::get("entomologist-data").unwrap();
    let files_in_git = git_db.read_contents().unwrap();

    let entomologist::gitdb::DirEntry::Directory(issue_files_in_git) =
        files_in_git.get(&issue_id).unwrap()
    else {
        panic!("read issue is not a directory");
    };

    assert!(
        !issue_files_in_git.contains_key("assignee"),
        "assignee file should not exist on a new unassigned issue"
    );

    // Set an assignee and verify the file exists with correct contents.
    let mut issues_mut = entomologist::IssuesMut::new_from_git("entomologist-data").unwrap();
    let issue = issues_mut.get_issue_mut(&issue_id).unwrap();
    issue.set_assignee(Some(assignee)).unwrap();

    drop(issues_mut);

    let git_db = entomologist::gitdb::GitDb::get("entomologist-data").unwrap();
    let files_in_git = git_db.read_contents().unwrap();

    let entomologist::gitdb::DirEntry::Directory(issue_files_in_git) =
        files_in_git.get(&issue_id).unwrap()
    else {
        panic!("read issue is not a directory");
    };

    assert!(
        issue_files_in_git.contains_key("assignee"),
        "assignee file should exist after setting assignee"
    );

    let entomologist::gitdb::DirEntry::File(contents) =
        issue_files_in_git.get("assignee").unwrap()
    else {
        panic!("assignee is not a file");
    };
    assert_eq!(contents, &assignee.as_bytes());

    // Un-assign the issue by passing an empty string.
    // This should remove the assignee file from the filesystem.
    let mut issues_mut = entomologist::IssuesMut::new_from_git("entomologist-data").unwrap();
    let issue = issues_mut.get_issue_mut(&issue_id).unwrap();
    issue.set_assignee(None).unwrap();

    drop(issues_mut);

    let issues = entomologist::Issues::new_from_git("entomologist-data").unwrap();
    let issue = issues.get_issue(&issue_id).unwrap();
    assert!(
        issue.assignee.is_none(),
        "assignee should be None after un-assigning"
    );

    let git_db = entomologist::gitdb::GitDb::get("entomologist-data").unwrap();
    let files_in_git = git_db.read_contents().unwrap();

    let entomologist::gitdb::DirEntry::Directory(issue_files_in_git) =
        files_in_git.get(&issue_id).unwrap()
    else {
        panic!("read issue is not a directory");
    };

    assert!(
        !issue_files_in_git.contains_key("assignee"),
        "assignee file should not exist after un-assigning"
    );
}
