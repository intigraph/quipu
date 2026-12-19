//! `POST /shapes`: pinned shapes of granted sets only; administration goes home.
use super::*;

const NOTE_SHAPE: &str = "@prefix sh: <http://www.w3.org/ns/shacl#> .\n\
    @prefix ex: <urn:example:> .\n\
    ex:NoteShape a sh:NodeShape ; sh:targetClass ex:Note .";
const B_SHAPE: &str = "@prefix sh: <http://www.w3.org/ns/shacl#> .\n\
    @prefix ex: <urn:example:> .\n\
    ex:SecretShape a sh:NodeShape ; sh:targetClass ex:LeadBSecret .";

fn load(path: &Path, name: &str, turtle: &str) {
    let mut store = Store::open(path.to_str().unwrap()).unwrap();
    store
        .load_shapes(name, turtle, "2026-12-19T00:00:00Z")
        .unwrap();
}

fn with_shapes() -> (Fixture, LocalEndpoint) {
    let f = fixture();
    load(&f.root.join("a.db"), "lead-notes", NOTE_SHAPE);
    load(&f.root.join("b.db"), "lead-b-secret", B_SHAPE);
    let e = endpoint(&f.manifest);
    (f, e)
}

fn names(body: &Value) -> Vec<String> {
    body["shapes"]
        .as_array()
        .unwrap()
        .iter()
        .map(|s| s["name"].as_str().unwrap().to_owned())
        .collect()
}

#[test]
fn shapes_list_only_granted_sets_with_pins_and_never_another_tenants() {
    let (f, e) = with_shapes();
    let before = head(&f.root.join("a.db"));
    let listed = e.shapes(Some("lead-a"), &json!({}));
    assert_eq!(listed.status, 200, "{:?}", listed.body);
    assert_eq!(names(&listed.body), vec!["lead-notes"]);
    let entry = &listed.body["shapes"][0];
    assert_eq!(entry["graphs"], json!([A_WORK, A_DRAFT]));
    assert_eq!(
        entry["sha256"],
        hex::encode(<sha2::Sha256 as sha2::Digest>::digest(NOTE_SHAPE))
    );
    assert!(entry.get("turtle").is_none(), "{entry}");

    let got = e.shapes(
        Some("lead-a"),
        &json!({"action": "get", "name": "lead-notes"}),
    );
    assert_eq!(got.body["versions"][0]["turtle"], NOTE_SHAPE);

    // B's shape set is as invisible to A as a name that does not exist.
    let hidden = e.shapes(
        Some("lead-a"),
        &json!({"action": "get", "name": "lead-b-secret"}),
    );
    let missing = e.shapes(Some("lead-a"), &json!({"action": "get", "name": "nothing"}));
    assert_eq!(
        (hidden.status, hidden.body.clone()),
        (missing.status, missing.body)
    );
    assert_eq!(hidden.reason(), Some("shape_not_found"));

    let vocabulary = e.shapes(Some("lead-a"), &json!({"action": "vocabulary"}));
    assert_eq!(vocabulary.body["classes"], json!(["urn:example:Note"]));
    let b_vocabulary = e.shapes(Some("lead-b"), &json!({"action": "vocabulary"}));
    assert_eq!(
        b_vocabulary.body["classes"],
        json!(["urn:example:LeadBSecret"])
    );

    // Reads never write.
    assert_eq!(head(&f.root.join("a.db")), before);
}

#[test]
fn shape_administration_goes_home_and_identity_and_revocation_hold() {
    let (f, e) = with_shapes();
    let before = head(&f.root.join("a.db"));
    for action in ["load", "remove"] {
        let refused = e.shapes(
            Some("lead-a"),
            &json!({"action": action, "name": "lead-notes", "turtle": NOTE_SHAPE}),
        );
        assert_eq!(refused.status, 403, "{:?}", refused.body);
        assert_eq!(refused.reason(), Some("home_required"));
        assert_eq!(refused.body["target"], "main");
    }
    assert_eq!(head(&f.root.join("a.db")), before);
    let typo = e.shapes(Some("lead-a"), &json!({"action": "laod"}));
    assert_eq!(typo.reason(), Some("unsupported_action"));
    assert_eq!(e.shapes(None, &json!({})).status, 401);
    assert_eq!(e.shapes(Some("lead-z"), &json!({})).status, 401);

    assert!(e.revoke_binding("lead_a"));
    let after = e.shapes(Some("lead-a"), &json!({}));
    assert_eq!(after.status, 200);
    assert!(names(&after.body).is_empty(), "{:?}", after.body);
}
