//! Hardware parts and peripherals as governed nodes (shapes/hardware-inventory.ttl).
//! Every host, part and identifier here is invented.
#![cfg(feature = "shacl")]

use quipu::{store::Store, tool_episode, tool_knot, tool_query, tool_shapes};
use serde_json::{Value, json};

const SHAPES: &str = include_str!("../shapes/hardware-inventory.ttl");
const MANIFEST: &str = include_str!("../shapes/MANIFEST");
const DESIGN: &str = include_str!("../docs/design/hardware-inventory.md");
const NS: &str = "http://aegis.gastown.local/ontology/";
const PREFIXES: &str = r#"
@prefix a: <http://aegis.gastown.local/ontology/> .
@prefix rdfs: <http://www.w3.org/2000/01/rdf-schema#> .
@prefix xsd: <http://www.w3.org/2001/XMLSchema#> .
"#;
const HOST_AXIOM: &str = "a:BareMetalHost rdfs:subClassOf a:Host .";
const HOST: &str = r#"a:example-host a a:BareMetalHost ; rdfs:label "example-host" ."#;
const PERIPHERAL_AXIOM: &str = "aegis:Peripheral rdfs:subClassOf aegis:HardwareComponent .";

/// The name and Turtle of every set the manifest loads by default.
fn default_sets() -> Vec<(String, String)> {
    let manifest: Value = serde_json::from_str(MANIFEST).unwrap();
    let files = manifest["files"].as_array().unwrap();
    let sets: Vec<_> = files
        .iter()
        .filter(|entry| entry["action"] == "load")
        .map(|entry| {
            let file = entry["file"].as_str().unwrap();
            let path = format!("{}/shapes/{file}", env!("CARGO_MANIFEST_DIR"));
            let name = entry["name"].as_str().unwrap().to_owned();
            (name, std::fs::read_to_string(path).unwrap())
        })
        .collect();
    assert!(!sets.is_empty());
    sets
}

/// Focus nodes violated by `body` beside a typed host, a service and a software component.
fn violations(body: &str) -> Vec<String> {
    let data = format!(
        "{PREFIXES}{HOST_AXIOM}\n{HOST}\n\
         a:example-service a a:SystemdService ; rdfs:label \"example-service\" .\n\
         a:example-software a a:Component ; rdfs:label \"example-software\" .\n{body}"
    );
    quipu::validate_shapes(SHAPES, &data)
        .unwrap()
        .results
        .into_iter()
        .map(|r| r.focus_node)
        .collect()
}

fn accepts(body: &str) {
    assert_eq!(violations(body), Vec::<String>::new(), "refused: {body}");
}

fn refuses(subject: &str, body: &str) {
    let found = violations(body);
    assert!(!found.is_empty(), "accepted: {body}");
    assert!(
        found.iter().all(|focus| focus.ends_with(subject)),
        "only {subject} may be the focus, got {found:?}"
    );
}

fn part(rest: &str) -> String {
    format!(r#"a:part a a:HardwareComponent ; rdfs:label "part" ; {rest} ."#)
}

fn device(rest: &str) -> String {
    format!(r#"a:device a a:Peripheral ; rdfs:label "device" ; {rest} ."#)
}

#[test]
fn minimal_part_and_peripheral_need_only_a_label() {
    accepts("");
    accepts(r#"a:part a a:HardwareComponent ; rdfs:label "part" ."#);
    accepts(r#"a:device a a:Peripheral ; rdfs:label "device" ."#);
}

#[test]
fn complete_part_and_peripheral_conform() {
    accepts(&part(
        r#"a:componentKind "disk" ; a:manufacturer "Example Corp" ; a:model "EX-1" ;
           a:serialNumber "EXAMPLE-0001" ; a:capacity "1 TB" ; a:firmwareVersion "1.2.3" ;
           a:observedAt "2026-01-02T03:04Z" ; a:installedIn a:example-host"#,
    ));
    accepts(&device(
        r#"a:componentKind "audio-interface" ; a:manufacturer "Example Corp" ;
           a:observedAt "2026-01-02T03:04:05Z"^^xsd:dateTime ; a:usbId "0Abc:12ef" ;
           a:attachedTo a:example-host"#,
    ));
}

#[test]
fn label_is_required_on_both_classes() {
    refuses("part", r#"a:part a a:HardwareComponent ; a:model "EX-1" ."#);
    refuses("device", r#"a:device a a:Peripheral ; a:model "EX-1" ."#);
}

#[test]
fn malformed_fields_are_refused_on_both_classes() {
    for bad in [
        r#"a:componentKind "GPU""#,
        r#"a:componentKind "gpu", "cpu""#,
        r#"a:manufacturer a:example-host"#,
        r#"a:model 42"#,
        r#"a:serialNumber "one", "two""#,
        r#"a:capacity 32"#,
        r#"a:firmwareVersion "1", "2""#,
        r#"a:observedAt "2026-01-02""#,
        r#"a:observedAt "2026-01-02T03:04:05""#,
    ] {
        refuses("part", &part(bad));
        // No Peripheral subclass axiom is in the data, so this also proves the
        // parent's constraints do not depend on it.
        refuses("device", &device(bad));
    }
    for bad in [r#""0abc""#, r#""0abc:12eg""#, r#""0abc:12ef", "0abc:12ee""#] {
        refuses("device", &device(&format!("a:usbId {bad}")));
    }
}

#[test]
fn links_accept_every_host_class_and_an_installed_peripheral() {
    // The default sets decide which classes are hosts; the shape must list them all.
    let sets = default_sets();
    let lines = sets.iter().flat_map(|(_, turtle)| turtle.lines());
    let subclasses = lines.filter_map(|line| {
        line.strip_prefix("aegis:")?
            .strip_suffix(" rdfs:subClassOf aegis:Host .")
    });
    let hosts: Vec<_> = subclasses.chain(["Host"]).collect();
    assert_eq!(hosts.len(), 7, "{hosts:?}");
    for class in hosts {
        accepts(&format!(
            "a:other a a:{class} ; rdfs:label \"other\" .\n{}\n{}",
            part("a:installedIn a:other"),
            device("a:installedIn a:other ; a:attachedTo a:other"),
        ));
    }
}

#[test]
fn links_refuse_literals_blank_nodes_and_targets_that_are_not_hosts() {
    for target in [
        r#""example-host""#,
        r#"[ a a:BareMetalHost ; rdfs:label "anonymous" ]"#,
        "a:nowhere",
        "a:example-service",
        "a:example-software",
        "a:example-host, a:example-service",
    ] {
        refuses("part", &part(&format!("a:installedIn {target}")));
        refuses("device", &device(&format!("a:attachedTo {target}")));
    }
}

#[test]
fn links_refuse_a_subject_of_the_wrong_type() {
    refuses("part", &part("a:attachedTo a:example-host"));
    for relation in ["installedIn", "attachedTo"] {
        refuses(
            "example-software",
            &format!("a:example-software a:{relation} a:example-host ."),
        );
        refuses(
            "untyped",
            &format!(r#"a:untyped rdfs:label "untyped" ; a:{relation} a:example-host ."#),
        );
    }
}

// ── Through a store, with every default set loaded beside the new one ──

/// A store as a deployment has it before activation: the default sets, one host.
fn deployed() -> Store {
    let mut store = Store::open_in_memory().unwrap();
    store.set_base_ns(NS);
    for (name, turtle) in default_sets() {
        store
            .load_shapes(&name, &turtle, "2026-01-01T00:00:00Z")
            .unwrap();
    }
    knot(&mut store, HOST_AXIOM).unwrap();
    knot(&mut store, HOST).unwrap();
    store
}

fn activated() -> Store {
    let mut store = deployed();
    store
        .load_shapes("hardware-inventory", SHAPES, "2026-01-02T00:00:00Z")
        .unwrap();
    store
}

fn knot(store: &mut Store, body: &str) -> Result<Value, String> {
    match tool_knot(store, &json!({"turtle": format!("{PREFIXES}{body}")})) {
        Ok(value) if value["conforms"] == json!(false) => Err(value.to_string()),
        Ok(value) => Ok(value),
        Err(error) => Err(error.to_string()),
    }
}

fn count(store: &Store, pattern: &str) -> usize {
    let query = format!(
        "PREFIX a: <{NS}> PREFIX rdfs: <http://www.w3.org/2000/01/rdf-schema#> \
         SELECT ?s WHERE {{ {pattern} }}"
    );
    tool_query(store, &json!({ "query": query })).unwrap()["rows"]
        .as_array()
        .unwrap()
        .len()
}

fn vocabulary(store: &mut Store) -> Vec<String> {
    tool_shapes(store, &json!({"action": "vocabulary"})).unwrap()["classes"]
        .as_array()
        .unwrap()
        .iter()
        .map(|class| class.as_str().unwrap().replace(NS, ""))
        .collect()
}

#[test]
fn activation_adds_exactly_two_classes_and_removal_takes_them_away() {
    let mut store = deployed();
    let before = vocabulary(&mut store);
    // The manifest must not load the set by default: merging activates nothing.
    assert!(!before.contains(&"HardwareComponent".to_owned()));
    let refused = knot(
        &mut store,
        r#"a:part a a:HardwareComponent ; rdfs:label "part" ."#,
    );
    assert!(refused.unwrap_err().contains("unknown rdf:type"));

    store
        .load_shapes("hardware-inventory", SHAPES, "2026-01-02T00:00:00Z")
        .unwrap();
    let mut added = vocabulary(&mut store);
    added.retain(|class| !before.contains(class));
    added.sort();
    assert_eq!(added, ["HardwareComponent", "Peripheral"]);

    assert!(store.remove_shapes("hardware-inventory").unwrap());
    assert_eq!(vocabulary(&mut store), before);
}

#[test]
fn links_to_a_host_already_in_the_store_are_checked_on_write() {
    let mut store = activated();
    knot(&mut store, &part("a:installedIn a:example-host")).unwrap();
    knot(&mut store, &device("a:attachedTo a:example-host")).unwrap();
    assert_eq!(count(&store, "?s a:installedIn a:example-host"), 1);
    assert_eq!(count(&store, "?s a:attachedTo a:example-host"), 1);

    // A link added later, when neither end's type is in the payload.
    knot(
        &mut store,
        r#"a:spare a a:HardwareComponent ; rdfs:label "spare" ."#,
    )
    .unwrap();
    knot(&mut store, "a:spare a:installedIn a:example-host .").unwrap();
    assert_eq!(count(&store, "?s a:installedIn a:example-host"), 2);
    knot(
        &mut store,
        r#"a:spare-device a a:Peripheral ; rdfs:label "spare device" .
           a:software a a:Component ; rdfs:label "software" ."#,
    )
    .unwrap();
    knot(&mut store, "a:spare-device a:attachedTo a:example-host .").unwrap();
    assert_eq!(count(&store, "?s a:attachedTo a:example-host"), 2);
    // The stored type is read, not assumed: the wrong one is still refused.
    for link in [
        "a:software a:installedIn",
        "a:software a:attachedTo",
        "a:spare a:attachedTo",
    ] {
        let bad = format!("{link} a:example-host .");
        assert!(knot(&mut store, &bad).is_err(), "stored {bad}");
    }

    knot(
        &mut store,
        r#"a:example-service a a:SystemdService ; rdfs:label "example-service" ."#,
    )
    .unwrap();
    for target in [r#""example-host""#, "a:nowhere", "a:example-service"] {
        let bad =
            format!(r#"a:bad a a:HardwareComponent ; rdfs:label "bad" ; a:installedIn {target} ."#);
        assert!(knot(&mut store, &bad).is_err(), "stored {target}");
    }
    assert_eq!(count(&store, "a:bad ?p ?s"), 0, "a refusal wrote facts");
}

#[test]
fn a_parent_query_returns_peripherals_only_once_the_axiom_is_data() {
    let mut store = activated();
    knot(&mut store, &part("a:model \"EX-1\"")).unwrap();
    knot(&mut store, &device("a:model \"EX-2\"")).unwrap();
    assert_eq!(count(&store, "?s a a:HardwareComponent"), 1);

    // The same axiom is in the shapes file and in the activation steps.
    assert!(SHAPES.contains(PERIPHERAL_AXIOM));
    assert!(DESIGN.contains(PERIPHERAL_AXIOM));
    knot(&mut store, &PERIPHERAL_AXIOM.replace("aegis:", "a:")).unwrap();
    assert_eq!(count(&store, "?s a a:HardwareComponent"), 2);
    assert_eq!(count(&store, "?s a a:Peripheral"), 1);
}

#[test]
fn software_components_and_existing_hosts_are_unchanged() {
    let mut store = activated();
    knot(&mut store, &PERIPHERAL_AXIOM.replace("aegis:", "a:")).unwrap();
    knot(
        &mut store,
        r#"a:example-software a a:Component ; rdfs:label "example-software" ; a:model "any", "shape" ."#,
    )
    .unwrap();
    // Literal hardware properties on a host stay valid until they are re-modelled.
    knot(
        &mut store,
        r#"a:legacy-host a a:BareMetalHost ; rdfs:label "legacy-host" ; a:gpu "Example GPU" ;
           a:componentKind "not-a-kind" ; a:observedAt "yesterday" ."#,
    )
    .unwrap();
    assert_eq!(count(&store, "?s a a:HardwareComponent"), 0);
    assert_eq!(count(&store, "?s a a:Component"), 1);
    assert_eq!(count(&store, "?s a a:Host"), 2);
}

#[test]
fn an_episode_writes_typed_parts_linked_to_the_host() {
    let mut store = activated();
    let episode = |name: &str, target: &str| {
        json!({
            "name": name,
            "episode_body": "Invented inventory of an example host.",
            "nodes": [
                {"name": "example-host", "type": "BareMetalHost"},
                {"name": "example-service", "type": "SystemdService"},
                {"name": format!("{name}-gpu"), "type": "HardwareComponent", "properties":
                    {"componentKind": "gpu", "capacity": "8 GB", "observedAt": "2026-01-02T03:04Z"}},
                {"name": format!("{name}-webcam"), "type": "Peripheral", "properties":
                    {"componentKind": "webcam", "usbId": "0abc:12ef"}},
            ],
            "edges": [
                {"source": format!("{name}-gpu"), "target": target, "relation": "installedIn"},
                {"source": format!("{name}-webcam"), "target": target, "relation": "attachedTo"},
            ],
        })
    };
    tool_episode(&mut store, &episode("good", "example-host")).unwrap();
    assert_eq!(count(&store, "?s a:installedIn a:example-host"), 1);
    assert_eq!(count(&store, "?s a:attachedTo a:example-host"), 1);

    let refused = tool_episode(&mut store, &episode("bad", "example-service"));
    assert!(refused.is_err(), "{refused:?}");
    assert_eq!(count(&store, "?s a:installedIn a:example-service"), 0);
}
