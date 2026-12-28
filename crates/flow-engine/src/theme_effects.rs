//! Effects that are plain CSS (ENGINE-05): pattern fills, glass, glow, bevels, markers, lift, tilt, leaders and animations. A placeholder: the compiler calls it at every such effect and it writes nothing yet.

use crate::theme_compile::{EffectCall, EffectOutput};

/// The rules of one effect of one style block (`call.effect`), on the selectors the compiler built.
#[must_use]
pub fn effect_css(_call: &EffectCall<'_>) -> EffectOutput {
    EffectOutput::default()
}
