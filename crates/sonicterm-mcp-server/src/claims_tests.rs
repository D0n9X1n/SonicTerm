//! Pins the resume registry's rules: a session cannot claim its own token, a closed session with a
//! call still running refuses until its slot clears, and one token has one winner.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

use super::*;

/// A session cannot claim its own token: it names no other session, so it is `not_found`.
#[test]
fn a_session_cannot_claim_its_own_token() {
    let registry = ResumeRegistry::default();
    let caller = AgentSessionId::next();
    registry.connect(caller, None);
    let own = registry.token_of(caller).unwrap();
    assert_eq!(registry.take(caller, &own, &own), Err(ClaimRefusal::NotFound));
    assert_eq!(registry.token_of(caller), Some(own), "and keeps it");
}

/// A closed session with a call still running is not drained: the claim is refused until its
/// call slot clears.
#[test]
fn an_undrained_session_refuses() {
    let registry = ResumeRegistry::default();
    let slot = Arc::new(AtomicBool::new(true));
    let source = AgentSessionId::next();
    let caller = AgentSessionId::next();
    registry.connect(source, Some(Arc::clone(&slot)));
    registry.connect(caller, None);
    registry.disconnect(source);
    let (resume, own) = (registry.token_of(source).unwrap(), registry.token_of(caller).unwrap());
    assert_eq!(registry.take(caller, &resume, &own), Err(ClaimRefusal::SessionLive));
    slot.store(false, Ordering::Release);
    assert_eq!(registry.take(caller, &resume, &own), Ok(source));
}

/// Two claims with one token: exactly one wins, the other finds it spent.
#[test]
fn two_claims_with_one_token_have_one_winner() {
    let registry = ResumeRegistry::default();
    let source = AgentSessionId::next();
    let (left, right) = (AgentSessionId::next(), AgentSessionId::next());
    for session in [source, left, right] {
        registry.connect(session, None);
    }
    registry.disconnect(source);
    let resume = registry.token_of(source).unwrap();
    let outcomes = [left, right].map(|caller| {
        let own = registry.token_of(caller).unwrap();
        registry.take(caller, &resume, &own)
    });
    assert_eq!(outcomes.iter().filter(|outcome| outcome.is_ok()).count(), 1);
    assert!(outcomes.contains(&Err(ClaimRefusal::NotFound)));
}
