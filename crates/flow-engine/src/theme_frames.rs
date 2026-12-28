//! Frames, marks, tape, corner marks and double rules from path data (ENGINE-08). A placeholder: the compiler calls it at every such effect and decoration layer, and it writes nothing yet.

use crate::theme_compile::{EffectCall, EffectOutput};

/// The rules and generated pictures of one effect of one style block (`call.effect`, and `call.layer` for a decoration).
#[must_use]
pub fn frame_css(_call: &EffectCall<'_>) -> EffectOutput {
    EffectOutput::default()
}
