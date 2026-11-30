//! Store-free controls: parser boundaries and stable typed transport.
use super::*;

fn argv(s: &str) -> Vec<String> {
    s.split_whitespace().map(str::to_owned).collect()
}

#[test]
fn name_and_filename_length_boundaries() {
    for (verb, tail) in [
        (
            "register",
            "--writable urn:g --timestamp 2026-01-01T00:00:00Z",
        ),
        (
            "materialize",
            "--writable urn:g --timestamp 2026-01-01T00:00:00Z",
        ),
        ("status", ""),
        ("plan", "--timestamp 2026-01-01T00:00:00Z"),
        ("merge", "--timestamp 2026-01-01T00:00:00Z"),
        ("receipt", "--merge-id known"),
        (
            "retire",
            "--reason abandoned --timestamp 2026-01-01T00:00:00Z",
        ),
    ] {
        for len in [125, 126, 128, 129] {
            let name = "n".repeat(len);
            let line = format!("{verb} --owner local --name {name} {tail}");
            let parsed = args::Args::parse(&argv(&line));
            assert_eq!(parsed.is_ok(), len <= 128, "{verb}: {len}");
            if let Ok(parsed) = parsed {
                assert_eq!(parsed.file, format!("{name}.db"));
            }
            for file_len in [128, 129] {
                let explicit = format!("{line} --mini {}", "f".repeat(file_len));
                assert_eq!(
                    args::Args::parse(&argv(&explicit)).is_ok(),
                    verb != "receipt" && len <= 128 && file_len <= 128,
                    "{verb}: NAME {len}, FILE {file_len}"
                );
            }
        }
    }
}

#[test]
fn unsupported_paths_do_not_load_owner_configuration() {
    for (line, reason) in [
        (
            "plan --owner local --name seat --timestamp 2026-01-01T00:00:00Z",
            "unsupported-plan",
        ),
        (
            "merge --owner local --name seat --timestamp 2026-01-01T00:00:00Z --decisions private.json",
            "unsupported-decisions",
        ),
    ] {
        let (value, code) = execute(&argv(line));
        assert_eq!(code, 65);
        assert_eq!(value["error"]["code"], reason);
        assert_eq!(value["error"]["writes"], "NONE");
        assert!(value["descriptor"].is_null());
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
        assert!(!failure.error().to_string().contains("private"));
    }
    assert_eq!(
        Failure::native(quipu::Error::InvalidValue("X1 routed-writer-claim".into())).exit,
        75
    );
}
