//! An explicit immutable carrier catches lost/reused worker identity context.
use crate::crew_credentials::CrewPrincipal;
use crate::store::attested_write::{Challenge, Proposal, Receipt};
use crate::verdict_schemes::webauthn;
use crate::{Result, writer_scope::denied};
use std::cell::RefCell;

/// Data from verified middleware, not authority by construction. Native methods
/// independently require the SAME authenticated thread identity under the lock.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Context {
    principal: CrewPrincipal,
}
thread_local! {static EXPECTED:RefCell<Option<Context>>=const {RefCell::new(None)};}

impl Context {
    #[must_use]
    pub fn authenticated(principal: CrewPrincipal) -> Self {
        Self { principal }
    }
    pub fn run<T, E: From<crate::Error>>(
        &self,
        work: impl FnOnce() -> std::result::Result<T, E>,
    ) -> std::result::Result<T, E> {
        struct Restore(Option<Context>);
        impl Drop for Restore {
            fn drop(&mut self) {
                EXPECTED.with(|s| {
                    s.replace(self.0.take());
                });
            }
        }
        let _restore = Restore(EXPECTED.with(|s| s.replace(Some(self.clone()))));
        current()
            .map_err(E::from)?
            .ok_or_else(|| E::from(denied()))?;
        work()
    }
}

pub(crate) fn current() -> Result<Option<CrewPrincipal>> {
    let expected = EXPECTED.with(|s| s.borrow().clone());
    let actual = crate::transaction_auth::current_identity();
    match (expected, actual) {
        (None, None) => Ok(None),
        (None, Some(i))
            if i.auth_class != "attest_gateway" && !crate::writer_scope::is_scoped_request() =>
        {
            Ok(None)
        }
        (Some(e), Some(i))
            if i.auth_class == "attest_gateway"
                && i.principal == e.principal.iri
                && i.credential_id.as_deref() == Some(e.principal.credential_id.as_str()) =>
        {
            Ok(Some(e.principal))
        }
        _ => Err(denied()),
    }
}

impl crate::Store {
    pub fn attest_gateway_challenge(
        &mut self,
        context: &Context,
        proposal: &Proposal,
    ) -> Result<Challenge> {
        context.run(|| self.attest_challenge(proposal))
    }
    pub fn attest_gateway_commit(
        &mut self,
        context: &Context,
        nonce: &str,
        assertion: &webauthn::Assertion<'_>,
    ) -> Result<Receipt> {
        context.run(|| self.attest_commit(nonce, assertion))
    }
}
