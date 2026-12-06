use super::*;
use crate::schema::ROOT_GRAPH_IRI;
use crate::store::graph_owner::mini_fork::{
    MemberRole, MiniForkMember,
    local::{MaterializeSpec, materialize_on_legacy},
    retire::{RetireReason, RetireRequest, retire_cold_on_legacy, retirement},
    tests::{FROM, home, private_dir},
};
use std::collections::BTreeMap;

fn snapshot(root: &Path) -> BTreeMap<std::ffi::OsString, Vec<u8>> {
    std::fs::read_dir(root)
        .unwrap()
        .map(|e| {
            let e = e.unwrap();
            let bytes = if e.file_type().unwrap().is_symlink() {
                std::fs::read_link(e.path())
                    .unwrap()
                    .as_os_str()
                    .as_encoded_bytes()
                    .to_vec()
            } else {
                std::fs::read(e.path()).unwrap()
            };
            (e.file_name(), bytes)
        })
        .collect()
}

#[test]
fn replacement_at_retirement_open_never_initializes_or_follows_the_replacement() {
    for replacement in ["missing", "symlink", "database", "sidecar"] {
        let dir = private_dir();
        let mut home = home();
        let path = dir.path().join("mini.db");
        let mini = materialize_on_legacy(
            &home.catalog,
            &mut home.legacy,
            &MaterializeSpec {
                base_row_budget: 10_000,
                name: "cold-seat".into(),
                members: vec![MiniForkMember {
                    iri: ROOT_GRAPH_IRI.into(),
                    role: MemberRole::Writable,
                }],
                created_at: FROM.into(),
            },
            &path,
        )
        .unwrap();
        drop(mini);
        let external = private_dir();
        let victim = external.path().join("victim.db");
        let conn = Connection::open(&victim).unwrap();
        conn.execute_batch("PRAGMA user_version=17;").unwrap();
        drop(conn);
        let victim_before = snapshot(external.path());
        let mut at_open = None;
        let error = crate::store::graph_owner::mini_fork::retire::retire_with_open(
            &mut home.legacy,
            &path,
            &RetireRequest {
                name: "cold-seat",
                reason: RetireReason::Abandoned,
                timestamp: FROM,
            },
            |_, _| panic!("a replaced file reached the fence"),
            |path, entry| {
                open_after_admission(path, entry, || {
                    if replacement == "sidecar" {
                        std::os::unix::fs::symlink(&victim, dir.path().join("mini.db-journal"))
                            .unwrap();
                    } else {
                        std::fs::rename(path, dir.path().join("original.db")).unwrap();
                        match replacement {
                            "missing" => {}
                            "symlink" => std::os::unix::fs::symlink(&victim, path).unwrap(),
                            "database" => {
                                std::fs::copy(&victim, path).unwrap();
                            }
                            _ => unreachable!(),
                        }
                    }
                    at_open = Some(snapshot(dir.path()));
                })
            },
        )
        .unwrap_err();
        assert_eq!(error.mini_quipu_refusal(), Some(Refusal::ConfinedPath));
        assert_eq!(snapshot(dir.path()), at_open.unwrap(), "{replacement}");
        assert_eq!(snapshot(external.path()), victim_before, "{replacement}");
        assert!(retirement(&home.legacy, "cold-seat").unwrap().is_none());
    }
}

#[test]
fn cold_retirement_fences_the_valid_existing_mini() {
    let dir = private_dir();
    let mut home = home();
    let path = dir.path().join("mini.db");
    let mini = materialize_on_legacy(
        &home.catalog,
        &mut home.legacy,
        &MaterializeSpec {
            base_row_budget: 10_000,
            name: "cold-seat".into(),
            members: vec![MiniForkMember {
                iri: ROOT_GRAPH_IRI.into(),
                role: MemberRole::Writable,
            }],
            created_at: FROM.into(),
        },
        &path,
    )
    .unwrap();
    let entry = mini.entry().clone();
    drop(mini);
    retire_cold_on_legacy(
        &mut home.legacy,
        &path,
        &RetireRequest {
            name: "cold-seat",
            reason: RetireReason::Abandoned,
            timestamp: FROM,
        },
    )
    .unwrap();
    let mini = MiniQuipu::open_read_only(&path, &entry).unwrap();
    assert!(
        crate::store::graph_owner::mini_fork::retire::fenced(mini.store())
            .unwrap()
            .is_some()
    );
    assert!(retirement(&home.legacy, "cold-seat").unwrap().is_some());
}
