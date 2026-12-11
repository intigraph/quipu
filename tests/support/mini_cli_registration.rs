use super::*;

pub(super) fn list_owner(f: &Fixture, owner: &str) -> (i32, Value) {
    let result = Command::new(env!("CARGO_BIN_EXE_quipu"))
        .args(["mini", "list", "--owner", owner])
        .env("QUIPU_MINI_OWNERS", f.root.path().join("owners.json"))
        .current_dir(f.root.path())
        .output()
        .unwrap();
    let stdout = String::from_utf8(result.stdout).unwrap();
    assert_eq!(stdout.lines().count(), 1);
    assert!(!stdout.contains(f.root.path().to_str().unwrap()));
    (
        result.status.code().unwrap(),
        serde_json::from_str(&stdout).unwrap(),
    )
}

#[test]
fn malformed_owner_does_not_poison_other_owner_operations() {
    for bad in [
        json!({"graph":"urn:broken"}),
        json!(null),
        json!(["not-an-owner"]),
        json!({"unexpected-field":true}),
    ] {
        mixed_owner_map(bad);
    }
}

fn mixed_owner_map(bad: Value) {
    let f = Fixture::new("urn:fixture:project");
    let path = f.root.path().join("owners.json");
    let mut owners: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    owners["owners"]["broken"] = bad;
    private_json(&path, &owners);
    f.create("register");
    let (exit, listing) = list_owner(&f, "local");
    assert_eq!(exit, 0, "{listing}");
    let (exit, status) = f.call(&["status"]);
    assert_eq!(exit, 0, "{status}");
    f.write();
    let (exit, merged) = f.call(&["merge", "--timestamp", TIME]);
    assert_eq!(exit, 0, "{merged}");

    let before = f.snapshot();
    let (exit, error) = list_owner(&f, "broken");
    assert_eq!(exit, 64);
    assert_eq!(error["error"]["code"], "invalid-owner-configuration");
    assert_eq!(error["error"]["owner"], "broken");
    assert_eq!(f.snapshot(), before);
}

#[test]
fn invalid_owner_map_envelope_still_refuses_all_owners_without_writes() {
    for value in [
        json!({"version":2,"owners":{}}),
        json!({"version":1,"owners":[]}),
        json!({"version":1,"owners":{},"unknown":true}),
    ] {
        let f = Fixture::new("urn:fixture:project");
        private_json(&f.root.path().join("owners.json"), &value);
        let before = f.snapshot();
        let (exit, error) = list_owner(&f, "local");
        assert_eq!(exit, 64);
        assert_eq!(error["error"]["code"], "invalid-owner-configuration");
        assert_eq!(error["error"]["owner"], "local");
        assert_eq!(f.snapshot(), before);
    }
}

#[test]
fn register_adopted_store_and_name_invalid_input_branches() {
    let f = Fixture::new("urn:fixture:project");
    let (exit, descriptor) = f.call_named(
        &["register", "--writable", &f.graph, "--timestamp", TIME],
        "agent-a",
    );
    assert_eq!(exit, 0, "{descriptor}");
    assert_eq!(descriptor["outcome"], "OK");
    assert_ne!(
        descriptor["home"]["store_id"],
        descriptor["mini"]["store_id"]
    );
    assert_ne!(
        descriptor["home"]["log_epoch"],
        descriptor["mini"]["log_epoch"]
    );

    let duplicate = Fixture::new("urn:fixture:project");
    let value = duplicate.refuses(
        &[
            "register",
            "--writable",
            &duplicate.graph,
            "--reference",
            &duplicate.graph,
            "--timestamp",
            TIME,
        ],
        64,
    );
    assert_eq!(value["error"]["code"], "invalid-mini-input");
    assert_eq!(value["error"]["detail"], "duplicate graph-set member");

    // A catalog declaration alone does not create the member in the home.
    let absent = Fixture::new("urn:fixture:project");
    let conn = Connection::open(absent.root.path().join("home.db")).unwrap();
    conn.execute(
        "UPDATE terms SET iri='urn:other' WHERE iri=?1",
        [&absent.graph],
    )
    .unwrap();
    drop(conn);
    let value = absent.refuses(
        &["register", "--writable", &absent.graph, "--timestamp", TIME],
        64,
    );
    assert_eq!(value["error"]["code"], "invalid-mini-input");
    assert_eq!(
        value["error"]["detail"],
        "member graph is absent from the home owner"
    );
}
