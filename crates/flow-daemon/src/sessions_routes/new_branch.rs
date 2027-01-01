//! The branches a session's start makes for the person (`folder_new_branches`): checked with the
//! other launch checks, made right before the session is written, and taken back when it could
//! not be written. No checkout is ever switched; the session only targets the branch.

use std::{
    collections::{BTreeMap, BTreeSet},
    path::PathBuf,
};

use flow_contracts::{
    FieldValidationError, FolderAccessMode, FolderLinkStatus, LinkedFolder, NewTargetBranch,
    SessionFolderBinding, clashing_branch,
};
use flow_git_cas::{
    NewBranchRefusal, PlannedBranch, create_planned_branch, plan_new_branch, remove_created_branch,
};

use super::field_err;
use crate::{db::WorkspaceDb, error::Spec002ApiError};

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

/// A new branch against one planned earlier for another folder.
enum AgainstEarlier {
    /// Another repository, or names that can sit side by side.
    Apart,
    /// The same branch from the same start in the same repository: made once, both folders
    /// target it.
    Shared,
    /// The same repository cannot make both as asked: why.
    Refused(String),
}

fn against_earlier(item: &BranchToMake, earlier: &BranchToMake) -> AgainstEarlier {
    if item.plan.repository != earlier.plan.repository {
        return AgainstEarlier::Apart;
    }
    let (name, other) = (&item.plan.name, &earlier.plan.name);
    let Some((_, same)) = clashing_branch(name, std::slice::from_ref(other)) else {
        return AgainstEarlier::Apart;
    };
    let (a, b) = (&earlier.label, &item.label);
    if same && name == other && item.plan.start_from == earlier.plan.start_from {
        AgainstEarlier::Shared
    } else if same && name == other {
        AgainstEarlier::Refused(format!(
            "'{a}' and '{b}' are one repository, so the new branch '{name}' starts from one \
             branch: choose the same start for both, or another name for one."
        ))
    } else {
        AgainstEarlier::Refused(format!(
            "'{a}' and '{b}' are one repository, which cannot hold both '{other}' and '{name}'. \
             Type another name for one of them."
        ))
    }
}

/// Checks each new branch against its folder's repository and points that folder's binding at
/// it. Writes nothing. A folder whose target is also chosen in `chosen_elsewhere`
/// (`folder_target_branches`) is refused: one target per folder. Folders of one repository that
/// ask for the same branch from the same start share it; `db` tells whether a branch found
/// already made (a start cut off after making it) is some session's target by now.
pub(super) async fn plan_new_target_branches(
    bindings: &mut [SessionFolderBinding],
    asked: Option<BTreeMap<String, NewTargetBranch>>,
    chosen_elsewhere: &BTreeSet<String>,
    folders: &[LinkedFolder],
    db: &WorkspaceDb,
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
        let mut planning = plan_new_branch(&folder.path, &asked.name, &asked.start_from).await;
        if let Ok(plan) = &planning
            && plan.already_made
            && db.any_session_targets(&plan.name).await?
        {
            planning = Err(NewBranchRefusal::Exists(plan.name.clone()));
        }
        let plan = match planning {
            Ok(plan) => plan,
            Err(refusal) => {
                let asked = (asked.name.as_str(), asked.start_from.as_str());
                errors.push(refusal_error(&folder_id, label, asked, &refusal));
                continue;
            }
        };
        let item = BranchToMake {
            label: label.to_owned(),
            repo: folder.path.clone(),
            folder_id,
            plan,
        };
        let met = (planned.iter())
            .map(|earlier| against_earlier(&item, earlier))
            .find(|met| !matches!(met, AgainstEarlier::Apart));
        match met {
            Some(AgainstEarlier::Refused(message)) => {
                let code = "branch_asked_twice";
                errors.push(field_err(field(&item.folder_id), code, message));
            }
            Some(AgainstEarlier::Shared) => binding.target_branch = Some(item.plan.name),
            Some(AgainstEarlier::Apart) | None => {
                binding.target_branch = Some(item.plan.name.clone());
                planned.push(item);
            }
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
