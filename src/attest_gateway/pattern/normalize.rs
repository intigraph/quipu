//! Match declared positions only. The signed proposal is never modified.
use super::{Action, MARKER_ID, Pattern, Shape};
use crate::store::attested_write::{Proposal, TypedValue};
use crate::{Result, writer_scope::denied};
use std::collections::BTreeSet;

fn hex_id(value: &str) -> bool {
    value.len() == 64
        && value
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

fn js_space(c: char) -> bool {
    matches!(c,'\u{0009}'..='\u{000d}'|'\u{0020}'|'\u{00a0}'|'\u{1680}'|
        '\u{2000}'..='\u{200a}'|'\u{2028}'|'\u{2029}'|'\u{202f}'|'\u{205f}'|'\u{3000}'|'\u{feff}')
}

fn comment(value: &TypedValue, required: bool) -> bool {
    let TypedValue::Str(value) = value else {
        return false;
    };
    !value.is_empty()
        && value.len() <= 4096
        && !value.chars().any(
            |c| matches!(c,'\u{0000}'..='\u{0008}'|'\u{000b}'..='\u{000c}'|'\u{000e}'..='\u{001f}'),
        )
        && (!required || !value.chars().all(js_space))
}

fn fixed_value_collision(value: &TypedValue, id: &str, operation: &str) -> bool {
    match value {
        TypedValue::Str(s) => s == id || s == operation,
        TypedValue::Iri(s) => s == operation,
        TypedValue::Int(_) => false,
    }
}

pub(super) fn normalize(
    pattern: &Pattern,
    shape: &Shape,
    proposal: &Proposal,
    prototype: bool,
) -> Result<(Proposal, String)> {
    let slots = &pattern.slots;
    if proposal.datums.is_empty()
        || proposal.datums.len() > 64
        || proposal.expect.len() > 16
        || serde_json::to_vec(proposal).map_err(|_| denied())?.len() > 32768
    {
        return Err(denied());
    }
    let ids: Vec<_> = proposal
        .datums
        .iter()
        .filter(|d| d.p == slots.operation_id)
        .collect();
    if ids.len() != 1 {
        return Err(denied());
    }
    let TypedValue::Str(id) = &ids[0].o else {
        return Err(denied());
    };
    if !hex_id(id) || prototype && id != MARKER_ID || !prototype && id == MARKER_ID {
        return Err(denied());
    }
    let operation = format!("{}{id}", slots.operation_prefix);
    let marker = format!("{}{MARKER_ID}", slots.operation_prefix);
    if ids[0].s != operation {
        return Err(denied());
    }
    let mut value = proposal.clone();
    let comments: Vec<_> = value
        .datums
        .iter()
        .enumerate()
        .filter(|(_, d)| d.p == slots.comment)
        .map(|(i, _)| i)
        .collect();
    match comments.as_slice() {
        [] if shape.action != Action::Comment => (),
        [index] if *index == shape.comment_index => {
            let datum = &value.datums[*index];
            if datum.s != operation || !comment(&datum.o, shape.action == Action::Comment) {
                return Err(denied());
            }
            value.datums.remove(*index);
        }
        _ => return Err(denied()),
    }
    if shape.comment_index > value.datums.len()
        || shape.id_datum >= shape.comment_index
        || shape.operation_subjects.is_empty()
        || shape.operation_subjects.len() > 64
        || shape.operation_subjects.windows(2).any(|p| p[0] >= p[1])
        || !shape.operation_subjects.contains(&shape.id_datum)
    {
        return Err(denied());
    }
    let id_datum = value.datums.get(shape.id_datum).ok_or_else(denied)?;
    if id_datum.p != slots.operation_id
        || id_datum.s != operation
        || id_datum.o != TypedValue::Str(id.clone())
    {
        return Err(denied());
    }
    let subjects: Vec<_> = value
        .datums
        .iter()
        .enumerate()
        .filter(|(_, d)| d.s == operation)
        .map(|(i, _)| i)
        .collect();
    if subjects != shape.operation_subjects {
        return Err(denied());
    }
    let actions: Vec<_> = value
        .datums
        .iter()
        .filter(|d| d.p == slots.action)
        .collect();
    if actions.len() != 1
        || actions[0].s != operation
        || actions[0].o != TypedValue::Str(shape.action.name().into())
    {
        return Err(denied());
    }
    let expected_type = if shape.action == Action::Comment {
        &slots.comment_type
    } else {
        &slots.decision_type
    };
    for (predicate, expected) in [
        (
            &slots.type_predicate,
            TypedValue::Iri(expected_type.clone()),
        ),
        (
            &slots.request,
            TypedValue::Iri(pattern.request.head.s.clone()),
        ),
        (
            &slots.revision,
            pattern.request.head.o.clone().ok_or_else(denied)?,
        ),
    ] {
        let rows: Vec<_> = value.datums.iter().filter(|d| &d.p == predicate).collect();
        if rows.len() != 1 || rows[0].s != operation || rows[0].o != expected {
            return Err(denied());
        }
    }
    let choices: Vec<_> = value
        .datums
        .iter()
        .filter(|d| d.p == slots.choice)
        .collect();
    match (shape.action, shape.choice.as_ref(), choices.as_slice()) {
        (Action::Choose, Some(choice), [datum])
            if datum.s == operation && datum.o == TypedValue::Str(choice.clone()) => {}
        (Action::Later | Action::Comment, None, []) => (),
        _ => return Err(denied()),
    }
    let decided: Vec<_> = value
        .datums
        .iter()
        .enumerate()
        .filter(|(_, d)| d.p == slots.decided)
        .map(|(i, _)| i)
        .collect();
    match (shape.action, shape.decided_object, decided.as_slice()) {
        (Action::Choose | Action::Later, Some(index), [actual]) if index == *actual => {
            let d = value.datums.get(index).ok_or_else(denied)?;
            if d.s != pattern.request.manifest.s || d.o != TypedValue::Iri(operation.clone()) {
                return Err(denied());
            }
        }
        (Action::Comment, None, []) => (),
        _ => return Err(denied()),
    }
    let absence = value.expect.get(shape.absence_expect).ok_or_else(denied)?;
    if absence.graph != proposal.graph
        || absence.s != operation
        || absence.p != slots.type_predicate
        || absence.o.is_some()
        || value
            .expect
            .iter()
            .filter(|e| *e == &pattern.request.head)
            .count()
            != 1
        || value
            .expect
            .iter()
            .filter(|e| {
                e.graph == proposal.graph
                    && e.s == pattern.request.manifest.s
                    && e.p == slots.decided
                    && e.o.is_none()
            })
            .count()
            != 1
    {
        return Err(denied());
    }
    let expected_slots: BTreeSet<_> = value
        .expect
        .iter()
        .map(|e| (&e.graph, &e.s, &e.p))
        .collect();
    let datums: BTreeSet<_> = value
        .datums
        .iter()
        .map(serde_json::to_string)
        .collect::<std::result::Result<_, _>>()
        .map_err(|_| denied())?;
    if expected_slots.len() != value.expect.len()
        || datums.len() != value.datums.len()
        || proposal.graph == operation
        || proposal.graph == marker
        || proposal.signer == id.as_str()
    {
        return Err(denied());
    }
    // Reject collisions instead of rewriting an unrelated same-looking term.
    for (index, datum) in value.datums.iter_mut().enumerate() {
        let subject = shape.operation_subjects.contains(&index);
        let decided = shape.decided_object == Some(index);
        if datum.p == operation
            || datum.p == marker
            || (!subject && (datum.s == operation || datum.s == marker))
            || index != shape.id_datum
                && !decided
                && fixed_value_collision(&datum.o, id, &operation)
            || !subject && datum.s == MARKER_ID
        {
            return Err(denied());
        }
        if subject {
            datum.s = marker.clone();
        }
        if decided {
            datum.o = TypedValue::Iri(marker.clone());
        }
        if index == shape.id_datum {
            datum.o = TypedValue::Str(MARKER_ID.into());
        }
    }
    for (index, expected) in value.expect.iter_mut().enumerate() {
        if expected.graph == operation
            || expected.graph == marker
            || expected.p == operation
            || expected.p == marker
            || index != shape.absence_expect && (expected.s == operation || expected.s == marker)
            || expected
                .o
                .as_ref()
                .is_some_and(|v| fixed_value_collision(v, id, &operation))
        {
            return Err(denied());
        }
        if index == shape.absence_expect {
            expected.s = marker.clone();
        }
    }
    Ok((value, operation))
}
