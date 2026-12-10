//! Version-one wire projection and typed native refusal mapping.
use super::Failure;
use quipu::mini_quipu_refusal::Refusal;
use quipu::store::graph_owner::mini_fork::{
    MiniForkEntry, MiniForkRefusal,
    local::{LocalRefusal, StoreCursor},
    merge::MergeRefusal,
    retire::RetireRefusal,
};
use serde_json::{Value, json};

pub(super) fn cursor(id: &str, epoch: &str, tx: i64) -> Value {
    json!({"store_id": id, "log_epoch": epoch, "tx": tx})
}

pub(super) fn descriptor(owner: &str, entry: &MiniForkEntry, head: Option<&StoreCursor>) -> Value {
    let mut value = super::json::empty_descriptor();
    value["outcome"] = json!(if head.is_some() { "OK" } else { "UNKNOWN" });
    value["fork_name"] = json!(entry.name);
    value["owner"] = json!(owner);
    value["home"] = json!({"store_id": entry.base.store_id, "log_epoch": entry.base.log_epoch});
    value["mini"] = json!({"store_id": entry.store_id, "log_epoch": entry.log_epoch});
    value["base"] = json!({"local_tx": entry.base.local_tx,
        "catalog_revision": entry.base.catalog_revision, "owner_generation": entry.base.owner_generation,
        "policy_revision": entry.base.policy_revision, "digest": entry.base_digest, "shapes_hash": entry.shapes_hash});
    value["writable"] = json!(
        entry
            .writable
            .iter()
            .map(|iri| json!({"iri": iri, "pinned_tx": entry.base.local_tx}))
            .collect::<Vec<_>>()
    );
    value["references"] = json!(entry.references.iter().map(|r|
        json!({"iri": r.iri, "owner_store_id": r.owner_store_id, "pinned_tx": entry.base.local_tx})).collect::<Vec<_>>());
    if let Some(head) = head {
        value["mini_head"] = cursor(&head.store_id, &head.log_epoch, head.tx);
    }
    if let Some(tx) = entry.merged_head {
        value["merged_head"] = cursor(&entry.store_id, &entry.log_epoch, tx);
    }
    value["remainder"] = json!(entry.last_merge);
    value
}

pub(super) fn classify(error: &quipu::Error) -> Failure {
    let Some(reason) = error.mini_quipu_refusal() else {
        return Failure::new(75, "unclassified-native-outcome");
    };
    let exit = match reason {
        Refusal::Fork(r) => match r {
            MiniForkRefusal::X1RoutedWriter => 20,
            MiniForkRefusal::X2PartialSet => 21,
            MiniForkRefusal::X3PatternMember => 22,
            MiniForkRefusal::X4MultiFile => 23,
            MiniForkRefusal::X5NestedFork => 24,
        },
        Refusal::Local(LocalRefusal::X6ReferenceWrite) => 25,
        Refusal::Local(LocalRefusal::X8ForeignCursor) => 27,
        Refusal::MembershipMismatch => 28,
        Refusal::Merge(r) => match r {
            MergeRefusal::RegistryClosed => 31,
            MergeRefusal::ForeignEpoch => 30,
            MergeRefusal::BaseUnavailable => 34,
            MergeRefusal::BaseMismatch => 32,
            MergeRefusal::X4MovedOwner => 23,
            MergeRefusal::RemainderPending => 35,
            MergeRefusal::SecondMerge => 36,
            MergeRefusal::DecisionsHashReused => 37,
            MergeRefusal::DeclarationBindingMissing | MergeRefusal::DeclarationBindingMismatch => {
                43
            }
        },
        Refusal::Retire(r) => match r {
            RetireRefusal::NotRegistered | RetireRefusal::AlreadyRetired => 31,
            RetireRefusal::Unmerged => 41,
            RetireRefusal::HeldRemainder => 35,
            RetireRefusal::ForeignFile => 30,
        },
        Refusal::WrongOwner => 30,
        Refusal::RetiredFence => 31,
        Refusal::ShapePinDrift => 33,
        Refusal::DigestDrift => 32,
        Refusal::InvalidDecision => 37,
        Refusal::CursorRange
        | Refusal::HistoryAtHome
        | Refusal::ReadThroughAtHome
        | Refusal::Invalid
        | Refusal::InvalidInput(_)
        | Refusal::ConfinedPath => 64,
        Refusal::DestinationExists => 42,
        Refusal::CleanupUnknown => 75,
        Refusal::RecoveryFenced | Refusal::RecoveryLease => 44,
        Refusal::ReforkRequired => 45,
        Refusal::RefreshUnmerged => 41,
        Refusal::RefreshPending => 75,
        Refusal::RefreshLimit => 46,
    };
    let mut failure = Failure::new(exit, reason.code());
    failure.detail = reason.detail();
    failure.cause = error.mini_quipu_cause().map(|cause| {
        json!({"stage": cause.stage, "kind": cause.kind(),
               "message": redact(&cause.error.to_string())})
    });
    failure
}

/// Bound a native diagnostic for the wire: absolute paths become `<path>`
/// (a privileged configuration path must not leak) and the text is capped.
pub(super) fn redact(message: &str) -> String {
    const LIMIT: usize = 512;
    let mut out = String::new();
    for (i, word) in message.split(' ').enumerate() {
        if i > 0 {
            out.push(' ');
        }
        let bare = word.trim_start_matches(['\'', '"', '(', '[', '`']);
        if bare.starts_with('/') || bare.starts_with("~/") {
            out.push_str(&word[..word.len() - bare.len()]);
            out.push_str("<path>");
        } else {
            out.push_str(word);
        }
    }
    if out.len() > LIMIT {
        let mut end = LIMIT;
        while !out.is_char_boundary(end) {
            end -= 1;
        }
        out.truncate(end);
        out.push('…');
    }
    out
}
