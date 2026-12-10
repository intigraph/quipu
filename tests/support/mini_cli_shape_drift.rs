//! Process-level carried-shape integrity and atomic refusal controls.
use super::{Connection, Fixture, Store, TIME};

const SHAPES: &str = "@prefix sh: <http://www.w3.org/ns/shacl#> .
<urn:value-shape> a sh:NodeShape ; sh:targetSubjectsOf <urn:value> ;
sh:property [ sh:path <urn:value> ; sh:maxCount 2 ] .";

#[test]
fn merge_refuses_changed_carried_shapes_without_home_or_receipt_effect() {
    for graph in [quipu::schema::ROOT_GRAPH_IRI, "urn:mini-data"] {
        for mutation in ["edit", "close", "future", "load", "remove"] {
            let f = Fixture::with_shapes(graph, Some(SHAPES));
            f.create("materialize");
            f.write();
            let path = f.root.path().join("minis/seat.db");
            let name = Store::open_cold_read_only(&path)
                .unwrap()
                .list_shapes()
                .unwrap()[0]
                .0
                .clone();
            match mutation {
                "load" => Store::open(path.to_str().unwrap())
                    .unwrap()
                    .load_shapes(&name, &SHAPES.replace("maxCount 2", "maxCount 3"), TIME)
                    .unwrap(),
                "remove" => {
                    assert!(
                        Store::open(path.to_str().unwrap())
                            .unwrap()
                            .remove_shapes(&name)
                            .unwrap()
                    );
                }
                _ => {
                    let mini = Connection::open(&path).unwrap();
                    let count = match mutation {
                        "edit" => mini.execute(
                            "UPDATE shapes SET turtle=replace(turtle,'maxCount 2','maxCount 3')",
                            [],
                        ),
                        "close" => {
                            mini.execute("UPDATE shapes SET valid_to='2026-01-02T00:00:00Z'", [])
                        }
                        "future" => mini.execute(
                            "INSERT INTO shapes (name,turtle,loaded_at,valid_from,tx,digest) \
                             SELECT 'extra',turtle,loaded_at,valid_from, \
                             (SELECT max(id)+1000 FROM transactions),digest FROM shapes",
                            [],
                        ),
                        _ => unreachable!(),
                    }
                    .unwrap();
                    assert_eq!(count, 1);
                }
            }
            let before = f.snapshot();
            for verb in ["merge", "plan"] {
                let (exit, result) = f.call(&[verb, "--timestamp", TIME]);
                assert_eq!(
                    result["error"]["code"], "shape-pin-drift",
                    "{mutation} {verb}: {result}"
                );
                assert_ne!(exit, 0, "{mutation} {verb}: {result}");
                assert!(result["receipt"].is_null());
                assert_eq!(f.snapshot(), before, "{mutation} {verb}");
            }
        }
    }
}
