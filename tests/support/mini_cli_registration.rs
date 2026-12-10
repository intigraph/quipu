use super::*;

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
