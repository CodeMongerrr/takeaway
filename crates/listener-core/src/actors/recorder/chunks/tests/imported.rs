use super::*;

#[test]
fn an_imported_notes_folder_is_still_skipped_while_it_records() {
    let root = tempfile::tempdir().unwrap();
    let id = "meeting-import:abc";
    let dir = crate::actors::recorder::find_session_dir(root.path(), id);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join(DELETE_ON_STOP), b"").unwrap();
    let active = HashSet::from([id.to_string()]);
    let deferred = recover_interrupted_captures_except(
        root.path(),
        &active,
        &HashSet::new(),
        &mut |_, _, _| {},
    );
    assert!(deferred.unwrap());
}
