use super::*;

#[test]
fn owner_listing_and_recovery_lease_round_trip() {
    let f = Fixture::new("urn:mini-data");
    f.create("register");
    let output = Command::new(env!("CARGO_BIN_EXE_quipu"))
        .args(["mini", "list", "--owner", "local"])
        .env("QUIPU_MINI_OWNERS", f.root.path().join("owners.json"))
        .current_dir(f.root.path())
        .output()
        .unwrap();
    assert!(output.status.success(), "{:?}", output.stderr);
    let listing: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(listing["listing"]["total"], 1);
    assert_eq!(
        listing["listing"]["registrations"][0]["entry"]["name"],
        "seat"
    );
    assert_eq!(
        listing["listing"]["registrations"][0]["state"],
        "materialized"
    );
    let (status, lease) = f.call(&["recover", "--lease-seconds", "300"]);
    assert_eq!(status, 0, "{lease}");
    let (status, refused) = f.call(&["recover"]);
    assert_eq!(status, 44, "{refused}");
    f.write();
    let (status, refused) = f.call(&["merge", "--timestamp", TIME]);
    assert_eq!(status, 44, "{refused}");
    assert_eq!(refused["error"]["code"], "recovery-fenced");
    let token = lease["recovery"]["token"].as_str().unwrap();
    let (status, held) = f.call(&["hold", "--lease-token", token]);
    assert_eq!(status, 0, "{held}");
    let (status, merged) = f.call(&["merge", "--timestamp", TIME]);
    assert_eq!(status, 0, "{merged}");
}
