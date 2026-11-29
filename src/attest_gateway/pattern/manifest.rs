//! A literal manifest pin is read again under the native writer barrier.
use super::Action;
use crate::store::attested_write::{Expect, TypedValue};
use crate::{Result, writer_scope::denied};
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;

mod unique_json;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Fields {
    pub id: String,
    pub revision: String,
    pub options: String,
    pub actions: String,
    pub expires_at: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RequestPin {
    pub head: Expect,
    pub manifest: Expect,
    pub revision_separator: String,
    pub fields: Fields,
}

pub(super) struct Snapshot {
    pub(super) options: BTreeSet<String>,
    pub(super) actions: BTreeSet<Action>,
    pub(super) expires_at: u64,
}

impl Snapshot {
    pub(super) fn permits(&self, action: Action, choice: Option<&str>) -> bool {
        self.actions.contains(&action)
            && match action {
                Action::Choose => choice.is_some_and(|c| self.options.contains(c)),
                _ => choice.is_none(),
            }
    }
    pub(super) fn alternatives(&self) -> BTreeSet<(Action, Option<String>)> {
        let mut all = BTreeSet::new();
        for action in &self.actions {
            if *action == Action::Choose {
                all.extend(self.options.iter().map(|s| (*action, Some(s.clone()))));
            } else {
                all.insert((*action, None));
            }
        }
        all
    }
}

impl RequestPin {
    pub(super) fn snapshot(&self) -> Result<Snapshot> {
        let keys = [
            &self.fields.id,
            &self.fields.revision,
            &self.fields.options,
            &self.fields.actions,
            &self.fields.expires_at,
        ];
        if keys.iter().collect::<BTreeSet<_>>().len() != 5
            || keys.iter().any(|k| {
                k.is_empty()
                    || k.len() > 64
                    || !k.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
            })
            || self.revision_separator.is_empty()
            || self.revision_separator.len() > 128
            || self.head.graph != self.manifest.graph
        {
            return Err(denied());
        }
        for term in [
            &self.head.graph,
            &self.head.s,
            &self.head.p,
            &self.manifest.s,
            &self.manifest.p,
        ] {
            if term.len() > 2048 || oxrdf::NamedNode::new(term.as_str()).is_err() {
                return Err(denied());
            }
        }
        let Some(TypedValue::Int(revision)) = self.head.o.as_ref() else {
            return Err(denied());
        };
        if !(1..=9_007_199_254_740_991).contains(revision)
            || self.manifest.s != format!("{}{}{revision}", self.head.s, self.revision_separator)
        {
            return Err(denied());
        }
        let Some(TypedValue::Str(raw)) = self.manifest.o.as_ref() else {
            return Err(denied());
        };
        if raw.len() > 16384 {
            return Err(denied());
        }
        let value = unique_json::parse(raw)?;
        let object = value.as_object().ok_or_else(denied)?;
        if object
            .get(&self.fields.id)
            .and_then(serde_json::Value::as_str)
            != Some(self.head.s.as_str())
            || object
                .get(&self.fields.revision)
                .and_then(serde_json::Value::as_i64)
                != Some(*revision)
        {
            return Err(denied());
        }
        let options = object
            .get(&self.fields.options)
            .and_then(serde_json::Value::as_array)
            .ok_or_else(denied)?;
        let mut choices = BTreeSet::new();
        if options.len() > 8 {
            return Err(denied());
        }
        for value in options {
            let text = value.as_str().ok_or_else(denied)?;
            if text.is_empty()
                || text.len() > 256
                || text.chars().any(|c| c < ' ')
                || !choices.insert(text.to_owned())
            {
                return Err(denied());
            }
        }
        let actions = object
            .get(&self.fields.actions)
            .and_then(serde_json::Value::as_array)
            .ok_or_else(denied)?;
        let mut admitted = BTreeSet::new();
        if actions.is_empty() || actions.len() > 3 {
            return Err(denied());
        }
        for action in actions {
            let action = match action.as_str() {
                Some("choose") => Action::Choose,
                Some("later") => Action::Later,
                Some("comment") => Action::Comment,
                _ => return Err(denied()),
            };
            if !admitted.insert(action) {
                return Err(denied());
            }
        }
        let expires = object
            .get(&self.fields.expires_at)
            .and_then(serde_json::Value::as_u64)
            .ok_or_else(denied)?;
        if expires == 0
            || expires > 9_007_199_254_740_991
            || admitted.contains(&Action::Choose) && choices.is_empty()
        {
            return Err(denied());
        }
        Ok(Snapshot {
            options: choices,
            actions: admitted,
            expires_at: expires,
        })
    }
}
