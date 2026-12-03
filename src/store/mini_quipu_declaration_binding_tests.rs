//! Declaration integrity is admitted before any home write or receipt.
use super::*;

#[test]
fn changed_declarations_refuse_before_touching_home() {
    for change in ["edit", "remove", "add", "orphan", "malformed"] {
        let dir = crate::store::graph_owner::mini_fork::tests::private_dir();
        let (mut p, declared, bare) = fixture(dir.path());
        let conn = &p.mini.store().conn;
        match change {
            "edit" => {
                conn.execute(
                    "UPDATE transaction_declarations SET declarations=?1 WHERE tx=?2",
                    rusqlite::params![
                        r#"{"agent":"another-writer","session":"changed"}"#,
                        declared
                    ],
                )
                .unwrap();
            }
            "remove" => {
                conn.execute(
                    "DELETE FROM transaction_declarations WHERE tx=?1",
                    [declared],
                )
                .unwrap();
            }
            "add" => {
                conn.execute(
                    "INSERT INTO transaction_declarations (tx, declarations) VALUES (?1, '{}')",
                    [bare],
                )
                .unwrap();
            }
            "orphan" => {
                conn.execute_batch("PRAGMA foreign_keys=OFF").unwrap();
                conn.execute(
                    "INSERT INTO transaction_declarations (tx, declarations) VALUES (99999, '{}')",
                    [],
                )
                .unwrap();
            }
            "malformed" => {
                conn.execute(
                    "UPDATE transaction_declarations SET declarations='invalid' WHERE tx=?1",
                    [declared],
                )
                .unwrap();
            }
            _ => unreachable!(),
        }
        assert_no_home_effect(&mut p, "declaration-binding-mismatch");
    }
}

fn assert_no_home_effect(p: &mut Pair, code: &str) {
    let home_path = p.home._dir.path().join("legacy.db");
    let before = std::fs::read(&home_path).unwrap();
    let head = p.home.legacy.latest_tx_id().unwrap();
    let changes = p.home.legacy.conn.total_changes();
    let error =
        merge_on_legacy(&p.home.catalog, &mut p.home.legacy, &p.path, &request()).unwrap_err();
    assert_eq!(
        error
            .mini_quipu_refusal()
            .map(crate::mini_quipu_refusal::Refusal::code),
        Some(code),
        "{error}"
    );
    assert_eq!(std::fs::read(home_path).unwrap(), before);
    assert_eq!(p.home.legacy.latest_tx_id().unwrap(), head);
    assert_eq!(p.home.legacy.conn.total_changes(), changes);
    assert!(!super::super::super::super::has_table(&p.home.legacy, "mini_quipu_merges").unwrap());
}

#[test]
fn missing_bindings_and_old_minis_refuse_without_home_effect() {
    for change in ["old", "missing", "version", "missing-column"] {
        let dir = crate::store::graph_owner::mini_fork::tests::private_dir();
        let (mut p, declared, _) = fixture(dir.path());
        let conn = &p.mini.store().conn;
        match change {
            "old" => conn
                .execute_batch(
                    "ALTER TABLE mini_quipu_identity DROP COLUMN declaration_binding_version; \
                 ALTER TABLE transactions DROP COLUMN mini_declarations_digest",
                )
                .unwrap(),
            "missing" => {
                conn.execute(
                    "UPDATE transactions SET mini_declarations_digest=NULL WHERE id=?1",
                    [declared],
                )
                .unwrap();
            }
            "version" => {
                conn.execute_batch("PRAGMA ignore_check_constraints=ON; UPDATE mini_quipu_identity SET declaration_binding_version=2").unwrap();
            }
            "missing-column" => conn
                .execute_batch("ALTER TABLE transactions DROP COLUMN mini_declarations_digest")
                .unwrap(),
            _ => unreachable!(),
        }
        assert_no_home_effect(&mut p, "declaration-binding-missing");
    }
}

#[test]
fn canonical_declarations_still_merge_after_reopen() {
    let dir = crate::store::graph_owner::mini_fork::tests::private_dir();
    let (mut p, declared, _) = fixture(dir.path());
    // Canonical contents, not JSON whitespace or input map order, are bound.
    let text = serde_json::to_string_pretty(&writer_map()).unwrap();
    p.mini
        .store()
        .conn
        .execute(
            "UPDATE transaction_declarations SET declarations=?1 WHERE tx=?2",
            rusqlite::params![text, declared],
        )
        .unwrap();
    let entry = p.mini.entry().clone();
    drop(p.mini);
    p.mini = MiniQuipu::open(&p.path, &entry).unwrap();
    let receipt = receipt_of(merge_as_applier(&mut p, forged("session-forged")));
    assert_eq!(
        receipt.carried.unwrap().transactions[&declared.to_string()].declarations,
        Some(writer_map())
    );
}
