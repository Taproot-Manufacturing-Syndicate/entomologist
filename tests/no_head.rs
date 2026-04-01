mod common;

#[test]
/// No remote repo exists.
/// No local commits exist at all: no HEAD, no master, no `entomologist-data` branch.
fn no_head() {
    let repo = common::make_empty_repo();
    std::env::set_current_dir(&repo).unwrap();
    match entomologist::issues::Issues::new_from_git("entomologist_data") {
        Ok(_) => panic!("empty repo produced Issues"),
        Err(entomologist::issues::Error::GitDb(entomologist::gitdb::Error::NoHead)) => (), // ok, this is the expected gitdb error
        Err(e) => panic!("unexpected error {e:#?}"),
    }
}
