//! The contrast and distinctness floors (ENGINE-06). A placeholder: the compiler calls it once per compile and it measures nothing yet.

use flow_contracts::ThemeContrastResult;

use crate::theme_compile::ContrastView;

/// The result of every contrast pair of the contract, in every mode of the pack.
#[must_use]
pub fn contrast(_view: &ContrastView<'_>) -> Vec<ThemeContrastResult> {
    Vec::new()
}
