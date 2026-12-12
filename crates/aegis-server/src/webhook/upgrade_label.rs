//! An upgrade asked for by a tracker label (#815, ADR 0020 follow-up (a)):
//! `<label>-upgrade:<recipe>` on an issue queues an `upgrade` job running
//! that recipe, when the person who put the label on can write to the repo
//! and the repo approved the recipe. Only the label's name is honoured;
//! the issue's text reaches the agent as untrusted, as for a bug fix.

use aegis_store::{Repo, RepoId, TenantId, WebhookOutcome, WebhookSource};
use axum::http::StatusCode;
use serde_json::json;

use super::{Handled, Hooks, answer, sender_can_write};
use crate::upgrade_job::{LabelUpgrade, approved_recipe};

/// Refused, with the reason: no job is made.
pub(super) fn refused(delivery: &str, why: &str, repo: Option<RepoId>) -> Handled {
    tracing::info!(delivery, why, "upgrade label refused");
    Handled::new(
        answer(
            StatusCode::OK,
            json!({ "status": "refused", "reason": why }),
        ),
        WebhookOutcome::Refused,
        Some(why.to_owned()),
        repo,
    )
}

/// What the label asks for, checked.
pub(super) struct Asked<'a> {
    pub source: WebhookSource,
    pub delivery: &'a str,
    pub issue_ref: &'a str,
    pub recipe: &'a str,
    pub sender: &'a str,
    pub on_app: Option<TenantId>,
}

/// The `issue_ref` of the job the label asks for; `Err`: why it is
/// refused, when the sender cannot write to `repo` or the repo has no
/// recipe by that name.
pub(super) async fn checked(
    hooks: &Hooks,
    repo: &Repo,
    asked: Asked<'_>,
) -> Result<String, String> {
    let Asked {
        source,
        delivery,
        issue_ref,
        recipe,
        sender,
        on_app,
    } = asked;
    // The sender, not the issue's author: whoever put the label on.
    match sender_can_write(hooks, source, repo, sender, on_app).await {
        Ok(Ok(true)) => {}
        Ok(Ok(false)) => {
            return Err(
                "the person who put the upgrade label on cannot write to the repository".into(),
            );
        }
        Ok(Err(why)) => {
            tracing::warn!(delivery, why, "checking the upgrade label sender's rights");
            return Err("the upgrade label sender's rights could not be checked".into());
        }
        Err(why) => return Err(why.into()),
    }
    let Some(modes) = hooks.config.modes.as_deref() else {
        return Err(
            "this server has no repo configuration to read the repo's upgrade recipes from".into(),
        );
    };
    let recipes = modes
        .run_config(repo)
        .map_err(|e| e.to_string())?
        .repo
        .upgrade_recipes;
    approved_recipe(&recipes, Some(recipe))?;
    Ok(LabelUpgrade {
        recipe: recipe.to_owned(),
        issue_ref: issue_ref.to_owned(),
    }
    .to_ref())
}
