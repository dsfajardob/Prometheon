//! Which CLI the Builder and a flow without its own choice run on (D-064, D-065).
//!
//! Pure: the caller passes the descriptors in registry order and the ids the detection found.

use flow_contracts::{
    DefaultCli, DefaultCliResolution, DefaultCliStatus, HarnessDescriptor, HarnessId, SettingSource,
};

/// Resolves the chosen default CLI against what is installed. A choice that cannot run is kept
/// as `chosen` and reported by its status; `effective` is what runs instead, if anything can.
#[must_use]
pub fn resolve_default_cli(
    chosen: Option<&DefaultCli>,
    source: SettingSource,
    descriptors: &[HarnessDescriptor],
    installed: &[HarnessId],
) -> DefaultCliResolution {
    let installed_descriptor = |id: &HarnessId| {
        descriptors
            .iter()
            .find(|d| &d.harness_id == id && installed.contains(id))
    };
    let first_installed = descriptors
        .iter()
        .find(|d| installed.contains(&d.harness_id))
        .map(|d| DefaultCli {
            harness_id: d.harness_id.clone(),
            model: d.default_model.clone(),
            effort: None,
        });
    let (status, effective) = match (chosen, &first_installed) {
        (_, None) => (DefaultCliStatus::NoneInstalled, None),
        (None, Some(first)) => (DefaultCliStatus::NotSet, Some(first.clone())),
        (Some(choice), Some(first)) => match installed_descriptor(&choice.harness_id) {
            None => (DefaultCliStatus::NotInstalled, Some(first.clone())),
            Some(descriptor) => resolve_model(choice, descriptor),
        },
    };
    let can_run_builder = matches!(status, DefaultCliStatus::Ready | DefaultCliStatus::NotSet)
        && effective
            .as_ref()
            .and_then(|cli| installed_descriptor(&cli.harness_id))
            .is_some_and(|d| d.capabilities.mcp);
    DefaultCliResolution {
        chosen: chosen.cloned(),
        effective,
        status,
        source,
        can_run_builder,
    }
}

/// Ready when the descriptor lists the chosen model (a missing model becomes its default);
/// otherwise the harness's default model runs, with the chosen effort only if that model
/// accepts it.
fn resolve_model(
    choice: &DefaultCli,
    descriptor: &HarnessDescriptor,
) -> (DefaultCliStatus, Option<DefaultCli>) {
    match &choice.model {
        Some(model) if descriptor.models.iter().any(|m| &m.id == model) => {
            (DefaultCliStatus::Ready, Some(choice.clone()))
        }
        None => (
            DefaultCliStatus::Ready,
            Some(DefaultCli {
                model: descriptor.default_model.clone(),
                ..choice.clone()
            }),
        ),
        Some(_) => {
            let default_model = descriptor
                .models
                .iter()
                .find(|m| Some(&m.id) == descriptor.default_model.as_ref());
            let effort = choice
                .effort
                .clone()
                .filter(|e| default_model.is_some_and(|m| m.efforts.contains(e)));
            (
                DefaultCliStatus::ModelUnavailable,
                Some(DefaultCli {
                    harness_id: choice.harness_id.clone(),
                    model: descriptor.default_model.clone(),
                    effort,
                }),
            )
        }
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use flow_contracts::{HarnessCapabilities, HarnessModelDef};

    pub(crate) fn descriptor(id: &str, mcp: bool) -> HarnessDescriptor {
        HarnessDescriptor {
            harness_id: HarnessId::from(id),
            harness_class: format!("{id}Harness"),
            display_name: id.to_owned(),
            binary_name: id.to_owned(),
            capabilities: HarnessCapabilities {
                mcp,
                ..HarnessCapabilities::default()
            },
            commands: Vec::new(),
            models: ["m-default", "m-other"]
                .into_iter()
                .map(|m| HarnessModelDef {
                    id: m.to_owned(),
                    label: m.to_owned(),
                    efforts: vec!["high".into()],
                    default_effort: None,
                    price_per_mtok: None,
                })
                .collect(),
            default_model: Some("m-default".to_owned()),
            install_hint: None,
            checked_versions: None,
            polling_tools: Vec::new(),
        }
    }

    fn cli(harness: &str, model: Option<&str>) -> DefaultCli {
        DefaultCli {
            harness_id: HarnessId::from(harness),
            model: model.map(str::to_owned),
            effort: Some("high".into()),
        }
    }

    #[test]
    fn statuses_effective_value_and_builder_rule() {
        let descriptors = [descriptor("a", true), descriptor("b", false)];
        let ids = |ids: &[&str]| ids.iter().map(|i| HarnessId::from(*i)).collect::<Vec<_>>();
        let first = |h: &str| {
            Some(DefaultCli {
                harness_id: h.into(),
                model: Some("m-default".into()),
                effort: None,
            })
        };
        let cases = [
            (
                Some(cli("a", Some("m-other"))),
                ids(&["a", "b"]),
                DefaultCliStatus::Ready,
                Some(cli("a", Some("m-other"))),
                true,
            ),
            (
                Some(cli("a", None)),
                ids(&["a"]),
                DefaultCliStatus::Ready,
                Some(cli("a", Some("m-default"))),
                true,
            ),
            (
                Some(cli("b", None)),
                ids(&["a", "b"]),
                DefaultCliStatus::Ready,
                Some(cli("b", Some("m-default"))),
                false,
            ),
            (
                None,
                ids(&["b", "a"]),
                DefaultCliStatus::NotSet,
                first("a"),
                true,
            ),
            (
                None,
                ids(&["b"]),
                DefaultCliStatus::NotSet,
                first("b"),
                false,
            ),
            (
                Some(cli("a", None)),
                ids(&["b"]),
                DefaultCliStatus::NotInstalled,
                first("b"),
                false,
            ),
            (
                Some(cli("b", None)),
                ids(&["a"]),
                DefaultCliStatus::NotInstalled,
                first("a"),
                false,
            ),
            (
                Some(cli("a", Some("gone"))),
                ids(&["a"]),
                DefaultCliStatus::ModelUnavailable,
                Some(cli("a", Some("m-default"))),
                false,
            ),
            (
                Some(cli("a", None)),
                ids(&[]),
                DefaultCliStatus::NoneInstalled,
                None,
                false,
            ),
        ];
        for (chosen, installed, status, effective, builder) in cases {
            let got = resolve_default_cli(
                chosen.as_ref(),
                SettingSource::User,
                &descriptors,
                &installed,
            );
            assert_eq!(got.status, status, "{chosen:?} {installed:?}");
            assert_eq!(got.chosen, chosen);
            assert_eq!(got.effective, effective, "{status:?}");
            assert_eq!(got.can_run_builder, builder, "{status:?} {chosen:?}");
        }
    }
}
