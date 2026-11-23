use super::*;
use crate::session::{SessionStatus, WorktreeEntry, load_session_from};
use tempfile::TempDir;

const NAME: &str = "paw-store";

fn session() -> Session {
    crate::session::wire::decode_value(serde_json::json!({
        "session_name": NAME,
        "repo_path": "/tmp/store-repo",
        "project_name": "store-repo",
        "created_at": "2024-03-23T13:20:00Z",
        "status": "active",
        "worktrees": [],
    }))
    .expect("a minimal session parses")
}

fn worktree(branch: &str) -> WorktreeEntry {
    WorktreeEntry {
        branch: branch.to_string(),
        worktree_path: crate::domain::WorktreePath::new(PathBuf::from(format!("/tmp/{branch}"))),
        cli: "claude".to_string(),
        branch_created: false,
        base_branch: None,
        pending_boot_prompt: None,
        pending_entry_point: None,
        runtime_slot: None,
        profile: None,
        cli_session_id: None,
        conversation_started: None,
        spec_id: None,
    }
}

fn leftover_temp_files(dir: &Path) -> Vec<PathBuf> {
    fs::read_dir(dir)
        .unwrap()
        .map(|e| e.unwrap().path())
        .filter(|p| p.extension().is_some_and(|ext| ext == "tmp"))
        .collect()
}

#[test]
fn concurrent_updates_from_many_threads_lose_none() {
    let dir = TempDir::new().unwrap();
    let store = SessionStore::in_dir(dir.path());
    store.create(&session(), |_| {}).unwrap();

    std::thread::scope(|scope| {
        for i in 0..8 {
            let store = store.clone();
            scope.spawn(move || {
                store
                    .update(
                        &crate::domain::SessionName::from_recorded(NAME.to_string()),
                        |s| {
                            s.worktrees.push(worktree(&format!("feat/{i}")));
                            Ok(())
                        },
                    )
                    .unwrap();
            });
        }
    });

    let saved = load_session_from(
        &crate::domain::SessionName::from_recorded(NAME.to_string()),
        dir.path(),
    )
    .unwrap()
    .unwrap();
    assert_eq!(saved.worktrees.len(), 8, "every update must survive");
    assert!(leftover_temp_files(dir.path()).is_empty());
}

#[test]
fn a_held_lock_times_out_naming_the_session_and_lock_file_and_changes_nothing() {
    let dir = TempDir::new().unwrap();
    let store = SessionStore::in_dir(dir.path()).with_lock_timeout(Duration::from_millis(200));
    store.create(&session(), |_| {}).unwrap();
    let before = fs::read(dir.path().join(format!("{NAME}.json"))).unwrap();

    let _held = store
        .lock(&crate::domain::SessionName::from_recorded(NAME.to_string()))
        .unwrap();
    let err = store
        .update(
            &crate::domain::SessionName::from_recorded(NAME.to_string()),
            |s| {
                s.status = SessionStatus::Paused;
                Ok(())
            },
        )
        .expect_err("a held lock must time out");

    let msg = err.to_string();
    assert!(msg.contains(NAME), "names the session: {msg}");
    assert!(
        msg.contains(
            &store
                .lock_path(&crate::domain::SessionName::from_recorded(NAME.to_string()))
                .display()
                .to_string()
        ),
        "names the lock file: {msg}"
    );
    assert_eq!(
        fs::read(dir.path().join(format!("{NAME}.json"))).unwrap(),
        before
    );
}

#[test]
fn a_released_lock_can_be_taken_again() {
    let dir = TempDir::new().unwrap();
    let store = SessionStore::in_dir(dir.path()).with_lock_timeout(Duration::from_millis(200));
    drop(
        store
            .lock(&crate::domain::SessionName::from_recorded(NAME.to_string()))
            .unwrap(),
    );
    store
        .lock(&crate::domain::SessionName::from_recorded(NAME.to_string()))
        .expect("reacquire after release");
}

#[test]
fn a_failed_mutation_saves_nothing() {
    let dir = TempDir::new().unwrap();
    let store = SessionStore::in_dir(dir.path());
    store.create(&session(), |_| {}).unwrap();

    let result: Result<(), PawError> = store.update(
        &crate::domain::SessionName::from_recorded(NAME.to_string()),
        |s| {
            s.status = SessionStatus::Stopped;
            Err(PawError::SessionError("refused".into()))
        },
    );

    assert!(result.is_err());
    let saved = load_session_from(
        &crate::domain::SessionName::from_recorded(NAME.to_string()),
        dir.path(),
    )
    .unwrap()
    .unwrap();
    assert_eq!(saved.status, SessionStatus::Active);
}

#[test]
fn updating_a_missing_session_errors() {
    let dir = TempDir::new().unwrap();
    let err = SessionStore::in_dir(dir.path())
        .update(
            &crate::domain::SessionName::from_recorded(NAME.to_string()),
            |_| Ok(()),
        )
        .expect_err("no session file");
    assert!(err.to_string().contains("no longer exists"), "{err}");
}

#[test]
fn after_save_sees_the_saved_state_while_the_lock_is_held() {
    let dir = TempDir::new().unwrap();
    let store = SessionStore::in_dir(dir.path()).with_lock_timeout(Duration::from_millis(100));
    store.create(&session(), |_| {}).unwrap();

    let mut seen = None;
    store
        .update_then(
            &crate::domain::SessionName::from_recorded(NAME.to_string()),
            |s| {
                s.worktrees.push(worktree("feat/a"));
                Ok(())
            },
            |saved| {
                assert!(
                    store
                        .lock(&crate::domain::SessionName::from_recorded(NAME.to_string()))
                        .is_err(),
                    "the lock is still held during after_save"
                );
                seen = Some(saved.worktrees.len());
            },
        )
        .unwrap();
    assert_eq!(seen, Some(1));
}

#[test]
fn delete_removes_the_session_but_keeps_the_lock_file() {
    let dir = TempDir::new().unwrap();
    let store = SessionStore::in_dir(dir.path());
    store.create(&session(), |_| {}).unwrap();

    store
        .delete(&crate::domain::SessionName::from_recorded(NAME.to_string()))
        .unwrap();

    assert!(
        load_session_from(
            &crate::domain::SessionName::from_recorded(NAME.to_string()),
            dir.path()
        )
        .unwrap()
        .is_none()
    );
    assert!(
        store
            .lock_path(&crate::domain::SessionName::from_recorded(NAME.to_string()))
            .exists(),
        "lock files persist"
    );
}

#[test]
fn concurrent_saves_leave_one_complete_file_and_no_temp_file() {
    let dir = TempDir::new().unwrap();
    std::thread::scope(|scope| {
        for i in 0..8 {
            let dir = dir.path();
            scope.spawn(move || {
                let mut s = session();
                s.worktrees = (0..i).map(|n| worktree(&format!("feat/{n}"))).collect();
                for _ in 0..20 {
                    save_session_in(&s, dir).unwrap();
                }
            });
        }
    });

    load_session_from(
        &crate::domain::SessionName::from_recorded(NAME.to_string()),
        dir.path(),
    )
    .expect("the file parses as a complete session")
    .expect("the file exists");
    assert!(leftover_temp_files(dir.path()).is_empty());
}

#[test]
fn a_failed_rename_leaves_no_temp_file() {
    let dir = TempDir::new().unwrap();
    // A non-empty directory where the session file belongs makes the rename fail.
    let blocker = dir.path().join(format!("{NAME}.json"));
    fs::create_dir(&blocker).unwrap();
    fs::write(blocker.join("occupied"), b"x").unwrap();

    save_session_in(&session(), dir.path()).expect_err("the rename must fail");

    assert!(leftover_temp_files(dir.path()).is_empty());
}

#[cfg(unix)]
#[test]
fn saved_session_file_stays_owner_only() {
    use std::os::unix::fs::PermissionsExt;
    let dir = TempDir::new().unwrap();
    save_session_in(&session(), dir.path()).unwrap();
    let mode = fs::metadata(dir.path().join(format!("{NAME}.json")))
        .unwrap()
        .permissions()
        .mode();
    assert_eq!(mode & 0o777, 0o600);
}
