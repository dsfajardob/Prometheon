//! The branches a session's start makes for the person (`folder_new_branches`): checked with the
//! other launch checks, made right before the session is written, and taken back when it could
//! not be written. No checkout is ever switched; the session only targets the branch.

use std::{
    collections::{BTreeMap, BTreeSet},
    path::PathBuf,
};

use flow_contracts::{
    FieldValidationError, FolderAccessMode, FolderLinkStatus, LinkedFolder, NewTargetBranch,
    SessionFolderBinding,
};
use flow_git_cas::{
    NewBranchRefusal, PlannedBranch, create_planned_branch, plan_new_branch, remove_created_branch,
};

use super::field_err;
use crate::error::Spec002ApiError;

/// A branch to make in one folder's repository when the session starts.
pub(super) struct BranchToMake {
    folder_id: String,
    label: String,
    repo: PathBuf,
    plan: PlannedBranch,
}

fn field(folder_id: &str) -> String {
    format!("folder_new_branches.{folder_id}")
}

/// A 422 whose detail says every problem, so the one line the dialog shows is enough.
fn refused(fields: Vec<FieldValidationError>) -> Spec002ApiError {
    let detail = fields
        .iter()
        .map(|f| f.message.as_str())
        .collect::<Vec<_>>()
        .join(" ");
    Spec002ApiError::unprocessable(detail, fields)
}

fn refusal_error(
    folder_id: &str,
    label: &str,
    asked: (&str, &str),
    refusal: &NewBranchRefusal,
) -> FieldValidationError {
    let (name, start_from) = asked;
    field_err(
        field(folder_id),
        refusal.code(),
        refusal.message(label, name.trim(), start_from.trim()),
    )
}

/// Checks each new branch against its folder's repository and points that folder's binding at
/// it. Writes nothing. A folder whose target is also chosen in `chosen_elsewhere`
/// (`folder_target_branches`) is refused: one target per folder.
pub(super) async fn plan_new_target_branches(
    bindings: &mut [SessionFolderBinding],
    asked: Option<BTreeMap<String, NewTargetBranch>>,
    chosen_elsewhere: &BTreeSet<String>,
    folders: &[LinkedFolder],
) -> Result<Vec<BranchToMake>, Spec002ApiError> {
    let mut errors = Vec::new();
    let mut planned = Vec::new();
    for (folder_id, asked) in asked.unwrap_or_default() {
        let folder = folders.iter().find(|f| f.id == folder_id);
        let Some((binding, folder)) = bindings
            .iter_mut()
            .find(|b| b.folder_id == folder_id)
            .zip(folder)
        else {
            errors.push(field_err(
                field(&folder_id),
                "folder_not_in_session",
                format!("Folder '{folder_id}' is not one of this session's folders."),
            ));
            continue;
        };
        let label = folder.label.as_str();
        let problem = if chosen_elsewhere.contains(&folder_id) {
            Some((
                "target_chosen_twice",
                format!("'{label}' has an existing target branch and a new one; keep one."),
            ))
        } else if folder.is_git_repo != Some(true)
            || folder.link_status == Some(FolderLinkStatus::NonGit)
        {
            Some((
                "not_git",
                format!("'{label}' is not a Git repository, so it has no branch to make."),
            ))
        } else if folder.access != FolderAccessMode::ReadWrite {
            Some((
                "folder_read_only",
                format!("'{label}' is read-only for sessions, so no branch is made in it."),
            ))
        } else {
            None
        };
        if let Some((code, message)) = problem {
            errors.push(field_err(field(&folder_id), code, message));
            continue;
        }
        match plan_new_branch(&folder.path, &asked.name, &asked.start_from).await {
            Ok(plan) => {
                binding.target_branch = Some(plan.name.clone());
                planned.push(BranchToMake {
                    label: label.to_owned(),
                    repo: folder.path.clone(),
                    folder_id,
                    plan,
                });
            }
            Err(refusal) => errors.push(refusal_error(
                &folder_id,
                label,
                (&asked.name, &asked.start_from),
                &refusal,
            )),
        }
    }
    if errors.is_empty() {
        Ok(planned)
    } else {
        Err(refused(errors))
    }
}

/// Makes the planned branches; when one cannot be made (it appeared meanwhile), takes back the
/// ones made before it and refuses the start.
pub(super) async fn make_branches(planned: &[BranchToMake]) -> Result<(), Spec002ApiError> {
    for (done, item) in planned.iter().enumerate() {
        if let Err(refusal) = create_planned_branch(&item.repo, &item.plan).await {
            take_back(planned.get(..done).unwrap_or_default()).await;
            let asked = (item.plan.name.as_str(), item.plan.start_from.as_str());
            let error = refusal_error(&item.folder_id, &item.label, asked, &refusal);
            return Err(refused(vec![error]));
        }
    }
    Ok(())
}

/// Takes back the branches [`make_branches`] made for a session that was then not written; a
/// branch that moved since is left alone.
pub(super) async fn take_back(made: &[BranchToMake]) {
    for item in made {
        if let Err(err) = remove_created_branch(&item.repo, &item.plan).await {
            tracing::warn!(branch = %item.plan.name, error = %err, "could not take back a new branch");
        }
    }
}
