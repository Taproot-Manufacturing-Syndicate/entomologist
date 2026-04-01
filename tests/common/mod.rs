/// Create a tempdir with automatic cleanup-on-drop, initialize an empty
/// git repo in it.
#[allow(dead_code)]
pub fn make_empty_repo() -> tempfile::TempDir {
    // Create tempdir.
    let workdir = tempfile::tempdir().unwrap();

    // Make a git repo in it.
    let result = std::process::Command::new("git")
        .args(["init", &workdir.path().to_string_lossy()])
        .output()
        .unwrap();
    if !result.status.success() {
        println!("failed to git init in {}", workdir.path().to_string_lossy());
        println!("stdout:\n{}", &String::from_utf8_lossy(&result.stdout));
        println!("stderr:\n{}", &String::from_utf8_lossy(&result.stderr));
        panic!();
    }

    workdir
}

/// Make a commit, to ensure that there's a valid HEAD commit.
#[allow(dead_code)]
pub fn make_empty_commit(workdir: &tempfile::TempDir) {
    // Make an empty commit so HEAD and `master` are valid.
    let result = std::process::Command::new("git")
        .args(["commit", "--allow-empty", "-m", "I need a HEAD"])
        .current_dir(&workdir.path())
        .output()
        .unwrap();
    if !result.status.success() {
        println!(
            "failed to git commit in {}",
            workdir.path().to_string_lossy()
        );
        println!("stdout:\n{}", &String::from_utf8_lossy(&result.stdout));
        println!("stderr:\n{}", &String::from_utf8_lossy(&result.stderr));
        panic!();
    }
}

/// Create a tempdir with automatic cleanup-on-drop, initialize a git
/// repo in it, and create a valid `master` branch.
#[allow(dead_code)]
pub fn make_test_repo() -> tempfile::TempDir {
    // Create tempdir.
    let workdir = make_empty_repo();
    make_empty_commit(&workdir);
    workdir
}

/// Create an `entomologist-data` branch in the repo that we're
/// currently in.
#[allow(dead_code)]
pub fn make_entomologist_branch() {
    let issues = entomologist::IssuesMut::new_from_git("entomologist-data").unwrap();
    entomologist::issue::Issue::new(
        &issues.path(),
        &Some(String::from("issue created on remote")),
    )
    .unwrap();
}

#[allow(dead_code)]
pub fn clone_repo(remote_repo: &std::path::Path) -> tempfile::TempDir {
    let workdir = tempfile::tempdir().unwrap();

    let result = std::process::Command::new("git")
        .args([
            "clone",
            &remote_repo.to_string_lossy(),
            &workdir.path().to_string_lossy(),
        ])
        .output()
        .unwrap();
    if !result.status.success() {
        println!("stdout: {}", &String::from_utf8_lossy(&result.stdout));
        println!("stderr: {}", &String::from_utf8_lossy(&result.stderr));
        panic!(
            "failed to git clone in {}",
            workdir.path().to_string_lossy()
        );
    }

    workdir
}
