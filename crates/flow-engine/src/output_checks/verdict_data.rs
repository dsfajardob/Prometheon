//! Answers to consultations: an agent that was consulted must say something.

use flow_contracts::OutputCheckResult;

use super::one;

/// Checks the answer a consulted agent gave. A blank answer is an error.
#[must_use]
pub fn check_consult_answer(answer: &str) -> OutputCheckResult {
    if answer.trim().is_empty() {
        one("The consulted agent gave an empty answer.", None)
    } else {
        OutputCheckResult::default()
    }
}
