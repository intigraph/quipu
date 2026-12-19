//! Store-free controls: parser boundaries and stable typed transport.
use super::*;

fn argv(s: &str) -> Vec<String> {
    s.split_whitespace().map(str::to_owned).collect()
}

#[test]
fn recovery_arguments_require_exact_owner_scope_and_finite_lease() {
    for command in [
        "list --owner local",
        "recover --owner local --name seat --lease-seconds 1",
        "hold --owner local --name seat --lease-token opaque",
    ] {
        assert!(args::Args::parse(&argv(command)).is_ok(), "{command}");
    }
    for command in [
        "list",
        "list --owner local --name seat",
        "hold --owner local --name seat",
        "recover --owner local --name seat --lease-seconds 0",
        "recover --owner local --name seat --lease-seconds 3601",
        "recover --owner local --name seat --lease-seconds +30",
    ] {
        assert!(args::Args::parse(&argv(command)).is_err(), "{command}");
    }
}

#[test]
fn name_boundaries_preserve_default_filenames_and_receipts() {
    for length in [125, 126, 128, 129] {
        let name = "n".repeat(length);
        for command in [
            "status",
            "register --writable urn:test --timestamp 2026-01-01T00:00:00Z",
            "materialize --writable urn:test --timestamp 2026-01-01T00:00:00Z",
            "merge --timestamp 2026-01-01T00:00:00Z",
            "retire --reason abandoned --timestamp 2026-01-01T00:00:00Z",
            "receipt --merge-id exact-receipt",
            "receipt --incoming store@epoch#1",
        ] {
            let parsed =
                args::Args::parse(&argv(&format!("{command} --owner local --name {name}")));
            assert_eq!(parsed.is_ok(), length <= 128, "{command}, {length}");
            if let Ok(parsed) = parsed {
                assert_eq!(parsed.file, format!("{name}.db"));
            }
        }
    }
    for length in [128, 129] {
        let file = "f".repeat(length);
        assert_eq!(
            args::Args::parse(&argv(&format!(
                "status --owner local --name seat --mini {file}"
            )))
            .is_ok(),
            length == 128
        );
    }
    assert!(
        args::Args::parse(&argv(
            "receipt --owner local --name seat --merge-id exact-receipt --mini seat.db"
        ))
        .is_err()
    );
}

#[test]
fn portable_decisions_are_accepted_only_on_merge_or_exact_incoming_lookup() {
    for line in [
        "merge --timestamp 2026-01-01T00:00:00Z --decisions choice.json",
        "receipt --incoming store@epoch#1 --decisions choice.json",
    ] {
        assert!(args::Args::parse(&argv(&format!("{line} --owner local --name seat"))).is_ok());
    }
    for line in [
        "plan --timestamp 2026-01-01T00:00:00Z --decisions choice.json",
        "receipt --merge-id exact --decisions choice.json",
    ] {
        assert!(args::Args::parse(&argv(&format!("{line} --owner local --name seat"))).is_err());
    }
}

#[test]
fn invalid_argv_has_no_secret_echo_or_config_access() {
    for tail in [
        "--url https://secret.invalid",
        "--db /private/home.db",
        "--token private-secret",
        "--actor foreign",
        "--mini ../escape.db",
        "--mini /absolute.db",
        "--mini https:secret",
        "--name duplicate",
        "--writable urn:unaccepted",
        "--mini",
    ] {
        let (value, exit) = execute(&argv(&format!("status --owner local --name seat {tail}")));
        assert_eq!(exit, 64, "{tail}");
        assert!(!value.to_string().contains("private-secret"));
        assert!(!value.to_string().contains("https:"));
        assert!(!value.to_string().contains("/private/"));
    }
}

#[test]
fn timestamps_and_duplicate_flags_are_checked_before_open() {
    assert!(wants_help(&argv("status --help")));
    assert!(!wants_help(&argv("status --owner --help")));
    assert_eq!(execute(&argv("status --owner --help --name seat")).1, 64);
    for date in [
        "2026-02-30T00:00:00Z",
        "2026-01-01",
        "2026-01-01T00:00:00",
        "yesterday",
    ] {
        assert!(
            args::Args::parse(&argv(&format!(
                "merge --owner local --name seat --timestamp {date}"
            )))
            .is_err()
        );
    }
    assert!(args::Args::parse(&argv("merge --owner local --name seat --timestamp 2026-01-01T00:00:00+01:00 --mode partial-slot")).is_ok());
}

#[test]
fn typed_reasons_do_not_parse_arbitrary_diagnostics() {
    use quipu::mini_quipu_refusal::Refusal;
    use quipu::store::graph_owner::mini_fork::{
        MiniForkRefusal as F, local::LocalRefusal as L, merge::MergeRefusal as M,
        retire::RetireRefusal as R,
    };
    let cases = [
        (Refusal::Fork(F::X1RoutedWriter), 20),
        (Refusal::Fork(F::X2PartialSet), 21),
        (Refusal::Fork(F::X3PatternMember), 22),
        (Refusal::Fork(F::X4MultiFile), 23),
        (Refusal::Fork(F::X5NestedFork), 24),
        (Refusal::Local(L::X6ReferenceWrite), 25),
        (Refusal::Local(L::X8ForeignCursor), 27),
        (Refusal::MembershipMismatch, 28),
        (Refusal::WrongOwner, 30),
        (Refusal::RetiredFence, 31),
        (Refusal::DigestDrift, 32),
        (Refusal::ShapePinDrift, 33),
        (Refusal::Merge(M::BaseUnavailable), 34),
        (Refusal::Merge(M::RemainderPending), 35),
        (Refusal::Merge(M::SecondMerge), 36),
        (Refusal::InvalidDecision, 37),
        (Refusal::Retire(R::Unmerged), 41),
        (Refusal::DestinationExists, 42),
        (Refusal::ConfinedPath, 64),
        (Refusal::ReadThroughAtHome, 64),
        (Refusal::CleanupUnknown, 75),
    ];
    for (reason, exit) in cases {
        let error = quipu::Error::MiniQuipuRefused {
            reason,
            message: "private path/token".into(),
        };
        let failure = Failure::native(error);
        assert_eq!(failure.exit, exit);
        assert_eq!(failure.code, reason.code());
        assert_eq!(
            failure.error()["writes"],
            if exit == 75 { "UNKNOWN" } else { "NONE" }
        );
        assert!(!failure.error().to_string().contains("private"));
    }
    assert_eq!(
        Failure::native(quipu::Error::InvalidValue("X1 routed-writer-claim".into())).exit,
        75
    );
}

#[test]
fn dotted_components_match_native_filename_confinement() {
    for (name, valid) in [("a.b", true), ("seat.", false), ("a..b", false)] {
        for command in ["status", "receipt --merge-id exact-receipt"] {
            assert_eq!(
                args::Args::parse(&argv(&format!("{command} --owner local --name {name}"))).is_ok(),
                valid,
            );
        }
    }
    for (file, valid) in [("a.b.db", true), ("a..b.db", false)] {
        assert_eq!(
            args::Args::parse(&argv(&format!(
                "status --owner local --name seat --mini {file}"
            )))
            .is_ok(),
            valid,
        );
    }
}

#[test]
fn invalid_input_details_are_typed_bounded_and_ignore_diagnostics() {
    use quipu::mini_quipu_refusal::{InputCause as I, Refusal};
    for cause in [
        I::RequiredFields,
        I::GraphSetBound,
        I::DuplicateMember,
        I::WritableRequired,
        I::HomeMemberAbsent,
        I::BoundedIntervals,
        I::BlankSubject,
        I::WalPresent,
    ] {
        let failure = Failure::native(quipu::Error::MiniQuipuRefused {
            reason: Refusal::InvalidInput(cause),
            message: "/private/path token=private-secret".into(),
        });
        assert_eq!(failure.exit, 64);
        assert_eq!(failure.code, "invalid-mini-input");
        assert_eq!(failure.error()["detail"], cause.detail());
        assert!(cause.detail().len() <= 128);
        assert!(!failure.error().to_string().contains("private"));
    }
}

#[test]
fn cleanup_unknown_reports_the_wrapped_cause_with_paths_redacted() {
    use quipu::mini_quipu_refusal::Refusal;
    let error = quipu::Error::MiniQuipuRollbackUnknown {
        stage: "fill",
        cause: Box::new(quipu::Error::MiniQuipuRefused {
            reason: Refusal::DigestDrift,
            message: "copied members drifted at /private/owner/mini.db".into(),
        }),
        message: "rollback unproved".into(),
    };
    let failure = Failure::native(error);
    assert_eq!(failure.exit, 75);
    assert_eq!(failure.code, "cleanup-unknown");
    let reported = failure.error();
    assert_eq!(reported["writes"], "UNKNOWN");
    assert_eq!(reported["cause"]["stage"], "fill");
    assert_eq!(reported["cause"]["kind"], "mini-quipu-refusal:digest-drift");
    assert_eq!(
        reported["cause"]["message"],
        "copied members drifted at <path>"
    );
    assert!(!reported.to_string().contains("private"));
    // Plain cleanup-unknown without a wrapped cause carries no cause field.
    let plain = Failure::native(quipu::Error::MiniQuipuRefused {
        reason: Refusal::CleanupUnknown,
        message: "x".into(),
    });
    assert!(plain.error().get("cause").is_none());
    assert_eq!(wire::redact(&"a".repeat(600)).chars().count(), 513);
}

#[test]
fn refresh_requires_a_timestamp_and_preserves_typed_refusals() {
    assert!(
        args::Args::parse(&argv(
            "refresh --owner local --name seat --timestamp 2026-01-01T00:00:00Z"
        ))
        .is_ok()
    );
    assert!(args::Args::parse(&argv("refresh --owner local --name seat")).is_err());
    let e = quipu::Error::MiniQuipuRefused {
        reason: quipu::mini_quipu_refusal::Refusal::ReforkRequired,
        message: "gap".into(),
    };
    let f = Failure::native(e);
    assert_eq!(f.exit, 45);
    assert_eq!(f.code, "refork-required");
}
