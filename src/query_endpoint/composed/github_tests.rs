//! One named GitHub graph in the application owner, with policy in legacy ROOT.
use super::*;
use crate::tools::episode_handler::{episode_owner, routed_episode};
use quipu::schema::ROOT_GRAPH_IRI;

fn delivery(activity: &str, attempt: u32, conclusion: Option<&str>) -> JsonValue {
    let mut facts =
        json!({"githubRunAttempt": attempt, "githubEventKind":"workflow_run.requested"});
    if let Some(result) = conclusion {
        facts["githubEventKind"] = json!("workflow_run.completed");
        facts["githubConclusion"] = json!(result);
    }
    json!({
        "name":activity, "group_id":"github", "graph":GRAPH,
        "nodes":[
            {"name":"PR_42","type":"GitHubPullRequest","properties":{"githubState":"open"}},
            {"name":"WFR_7","type":"GitHubWorkflowRun"},
            {"name":activity,"type":"GitHubActivity","properties":facts}
        ],
        "edges":[
            {"source":activity,"relation":"aboutGitHubEntity","target":"WFR_7"},
            {"source":"WFR_7","relation":"checksPullRequest","target":"PR_42"}
        ]
    })
}

#[tokio::test]
async fn github_attempts_survive_owner_routing_and_replay() {
    let f = fx(false);
    let ns = f.legacy.lock().base_ns().to_owned();
    for store in [&f.legacy, &f.state] {
        write_data(
            &mut store.lock(),
            ROOT_GRAPH_IRI,
            &format!("<{ns}PR_42> <urn:policy> \"required\" ."),
        );
    }
    let head = |file: &str| {
        Store::open_read_only(f._dir.path().join(file).to_str().unwrap())
            .unwrap()
            .latest_tx_id()
            .unwrap()
    };
    let legacy = head("legacy.db");
    let other = head("other.db");
    let deliveries = [
        delivery("red", 1, Some("failure")),
        delivery("green", 2, Some("success")),
        delivery("queued", 3, None),
    ];
    for input in &deliveries {
        let owner = episode_owner(Some(&f.router), input).unwrap().unwrap();
        let expected = quipu::tool_episode(&mut f.legacy.lock(), input).unwrap();
        assert_eq!(expected["outcome"], "created");
        assert_eq!(
            routed_episode(owner, &f.state, input).unwrap()["outcome"],
            expected["outcome"]
        );
    }
    let committed = head("application.db");
    let first = &deliveries[0];
    let owner = episode_owner(Some(&f.router), first).unwrap().unwrap();
    assert_eq!(
        routed_episode(owner, &f.state, first).unwrap()["outcome"],
        "unchanged"
    );
    let wrong = f.router.owner("urn:other").unwrap();
    assert!(routed_episode(wrong, &f.state, &delivery("drift", 4, None)).is_err());
    assert_eq!(head("application.db"), committed);
    assert_eq!(head("legacy.db"), legacy);
    assert_eq!(head("other.db"), other);

    let pattern = format!("GRAPH <{GRAPH}> {{
        ?activity gh:aboutGitHubEntity ?run ; gh:githubRunAttempt ?attempt ; gh:githubEventKind ?event .
        ?run gh:checksPullRequest ?pr . ?pr gh:githubState ?state .
        OPTIONAL {{ ?activity gh:githubConclusion ?result }}
    }}");
    for (dataset, join) in [
        (String::new(), ""),
        (
            format!("FROM <{ROOT_GRAPH_IRI}>"),
            "?pr <urn:policy> ?policy .",
        ),
    ] {
        let input = json!({"query":format!("PREFIX gh: <{ns}>
            SELECT * {dataset} FROM NAMED <{GRAPH}> WHERE {{ {pattern} {join} }} ORDER BY ?attempt"),
            "verbose":true});
        let expected = request(f.legacy.clone(), input.clone(), "", Some("named_bearer")).await;
        assert_eq!(expected.0, StatusCode::OK);
        let rows: JsonValue = serde_json::from_slice(&expected.1).unwrap();
        assert_eq!(rows["count"], 3, "{rows}");
        let actual = request(f.state.clone(), input, "", Some("named_bearer")).await;
        assert_eq!(actual, expected);
    }
}
