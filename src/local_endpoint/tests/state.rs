use super::*;
use std::fs;
use std::os::unix::fs::{PermissionsExt, symlink};

#[test]
fn state_directory_must_stay_private() {
    let f = fixture();
    let state = f.root.join("state");
    let e = endpoint(&f.manifest);
    e.composed_reader("lead-a", || {}).unwrap();
    fs::set_permissions(&state, fs::Permissions::from_mode(0o777)).unwrap();
    assert!(e.composed_reader("lead-a", || {}).is_err());
    drop(e);
    assert!(refusal(&f.manifest).contains("state_dir"));
    let moved = f.root.join("moved");
    fs::rename(&state, &moved).unwrap();
    fs::set_permissions(&moved, fs::Permissions::from_mode(0o700)).unwrap();
    symlink(moved, state).unwrap();
    assert!(refusal(&f.manifest).contains("state_dir"));
}

#[test]
fn composition_rejects_links_and_shared_files_before_open_and_on_reuse() {
    let f = fixture();
    let e = endpoint(&f.manifest);
    let path = e.composition_path("lead-a");
    let target = f.root.join("target.db");
    Store::create_in_space(target.to_str().unwrap(), 99).unwrap();
    let original = fs::read(&target).unwrap();
    symlink(&target, &path).unwrap();
    assert!(e.composed_reader("lead-a", || {}).is_err());
    fs::remove_file(&path).unwrap();
    fs::hard_link(&target, &path).unwrap();
    assert!(e.composed_reader("lead-a", || {}).is_err());
    fs::remove_file(&path).unwrap();
    assert_eq!(fs::read(&target).unwrap(), original);

    e.composed_reader("lead-a", || {}).unwrap();
    let journal = path.with_extension("db-journal");
    symlink(&target, &journal).unwrap();
    assert!(e.composed_reader("lead-a", || {}).is_err());
    fs::remove_file(&journal).unwrap();
    assert!(
        e.composed_reader("lead-a", || symlink(&target, &journal).unwrap())
            .is_err()
    );
    fs::remove_file(&journal).unwrap();
    drop(e);

    let e = endpoint(&f.manifest);
    for suffix in [
        "-wal",
        "-shm",
        "-journal",
        ".writer-lease",
        ".ownership.json",
    ] {
        let sibling = path.with_extension(format!("db{suffix}"));
        if sibling.exists() {
            fs::remove_file(&sibling).unwrap();
        }
        symlink(&target, &sibling).unwrap();
        assert!(e.composed_reader("lead-a", || {}).is_err(), "{suffix}");
        fs::remove_file(sibling).unwrap();
    }
    assert_eq!(fs::read(target).unwrap(), original);
    fs::set_permissions(&path, fs::Permissions::from_mode(0o666)).unwrap();
    assert!(e.composed_reader("lead-a", || {}).is_err());
    fs::set_permissions(&path, fs::Permissions::from_mode(0o600)).unwrap();
    e.composed_reader("lead-a", || {}).unwrap();
}
