//! Upgrade jobs started from the server (#809, ADR 0020): an approved
//! recipe of the repo's `upgrade_recipes` runs first, then the agent works
//! from what it broke. The job keeps its target in `issue_ref` as
//! `upgrade:<recipe> <product> <cycle> <version>`, and a campaign's job
//! (#757) adds ` campaign-<id>`. A tracker label asks for one too (#815):
//! `upgrade:<recipe> <issue>`, where `<issue>` is the labeled issue the
//! worker reads, as a bug-fix job reads its own.

use aegis_ledger::IssueId;
use aegis_lifecycle::{IssueInput, UpgradeRecipe};
use aegis_store::{Job, JobSource, NewJob, RepoId};

use crate::api::default_ledger_key;
use crate::runner::Attempt;

/// What an upgrade job raises, and with which of the repo's recipes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UpgradeTarget {
    /// The recipe's name in the repo's `upgrade_recipes`.
    pub recipe: String,
    /// The End-of-Life product: `spring-boot`, `python`.
    pub product: String,
    /// The cycle it is on now: `2.7`.
    pub cycle: String,
    /// The version it is raised to: `3.4.1`.
    pub version: String,
    /// The campaign that rolls a library's release out (#757): `product`
    /// is the library, `cycle` the release it leaves.
    pub campaign: Option<i64>,
}

/// One word of a ref: no leading `-`, no space, nothing but
/// `[A-Za-z0-9._+-]`.
fn plain(text: &str) -> bool {
    !text.is_empty()
        && text.len() <= 64
        && !text.starts_with('-')
        && text
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || "._+-".contains(c))
}

impl UpgradeTarget {
    /// Why the target cannot go in a ref.
    pub fn check(&self) -> Result<(), String> {
        for (what, text) in [
            ("recipe", &self.recipe),
            ("product", &self.product),
            ("cycle", &self.cycle),
            ("version", &self.version),
        ] {
            if !plain(text) {
                return Err(format!("upgrade {what} `{text}` is not a plain name"));
            }
        }
        Ok(())
    }

    pub fn to_ref(&self) -> String {
        let campaign = self
            .campaign
            .map(|c| format!(" campaign-{c}"))
            .unwrap_or_default();
        format!(
            "upgrade:{} {} {} {}{campaign}",
            self.recipe, self.product, self.cycle, self.version
        )
    }

    /// The target of a [`Self::to_ref`] string, checked again: the row is
    /// data, not trusted.
    pub fn from_ref(text: &str) -> Result<Self, String> {
        let bad = || {
            format!(
                "`{text}` is not `upgrade:<recipe> <product> <cycle> <version> [campaign-<id>]`"
            )
        };
        let rest = text.strip_prefix("upgrade:").ok_or_else(bad)?;
        let parts: Vec<&str> = rest.split(' ').collect();
        let (recipe, product, cycle, version, campaign) = match parts.as_slice() {
            [r, p, c, v] => (r, p, c, v, None),
            [r, p, c, v, tail] => {
                let id = tail
                    .strip_prefix("campaign-")
                    .filter(|n| !n.starts_with('0') && n.len() <= 18)
                    .and_then(|n| n.parse::<i64>().ok())
                    .ok_or_else(bad)?;
                (r, p, c, v, Some(id))
            }
            _ => return Err(bad()),
        };
        let target = Self {
            recipe: (*recipe).to_owned(),
            product: (*product).to_owned(),
            cycle: (*cycle).to_owned(),
            version: (*version).to_owned(),
            campaign,
        };
        target.check()?;
        Ok(target)
    }

    pub fn title(&self) -> String {
        format!(
            "Upgrade {} {} to {} (recipe {})",
            self.product, self.cycle, self.version, self.recipe
        )
    }

    fn body(&self) -> String {
        if let Some(campaign) = self.campaign {
            return format!(
                "The library {product} has released {version}; this repo is on {cycle}. \
                 Upgrade campaign {campaign} rolls the release out: the platform ran the \
                 approved recipe `{recipe}` first. Make the code build and the whole \
                 test suite pass on the upgraded tree.",
                product = self.product,
                cycle = self.cycle,
                version = self.version,
                recipe = self.recipe,
            );
        }
        format!(
            "{product} {cycle} reaches its end of life. A maintainer approved \
             the upgrade to {version}: the platform ran the approved recipe \
             `{recipe}` first. Make the code build and the whole test suite \
             pass on the upgraded tree.",
            product = self.product,
            cycle = self.cycle,
            version = self.version,
            recipe = self.recipe,
        )
    }
}

/// An upgrade a tracker label asked for (#815): the repo's recipe, and the
/// issue it was put on, `owner/name#12` or `group/project#12`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LabelUpgrade {
    pub recipe: String,
    pub issue_ref: String,
}

/// An issue's ref as a webhook builds it: a path, `#`, a number.
fn issue_like(text: &str) -> bool {
    text.rsplit_once('#').is_some_and(|(path, n)| {
        !path.is_empty()
            && !path.starts_with('-')
            && !n.is_empty()
            && n.bytes().all(|b| b.is_ascii_digit())
            && path
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || "._-/".contains(c))
    }) && text.len() <= 200
}

impl LabelUpgrade {
    pub fn to_ref(&self) -> String {
        format!("upgrade:{} {}", self.recipe, self.issue_ref)
    }

    /// The label's upgrade of a ref, checked again; `None` when the ref is
    /// not of that form, as a [`UpgradeTarget`]'s is not.
    pub fn from_ref(text: &str) -> Option<Self> {
        let rest = text.strip_prefix("upgrade:")?;
        let (recipe, issue_ref) = rest.split_once(' ')?;
        (plain(recipe) && issue_like(issue_ref)).then(|| Self {
            recipe: recipe.to_owned(),
            issue_ref: issue_ref.to_owned(),
        })
    }
}

/// The `upgrade` job a label on the issue `issue_ref` of `repo_id` asks
/// for, running the recipe `recipe`.
pub fn label_upgrade_job(repo_id: RepoId, upgrade: &LabelUpgrade) -> Result<NewJob, String> {
    if !plain(&upgrade.recipe) {
        return Err(format!(
            "upgrade recipe `{}` is not a plain name",
            upgrade.recipe
        ));
    }
    if !issue_like(&upgrade.issue_ref) {
        return Err(format!("`{}` is not an issue", upgrade.issue_ref));
    }
    let issue_ref = upgrade.to_ref();
    let ledger_key = IssueId::parse(default_ledger_key(&issue_ref)).map_err(|e| e.to_string())?;
    Ok(NewJob {
        repo_id,
        issue_ref,
        ledger_key,
        source: JobSource::Upgrade,
        priority: None,
        sla_deadline: None,
    })
}

/// The recipe `name` of `recipes`, or why the repo has none by that name.
/// A refusal, never a bug-fix job in its place.
pub fn approved_recipe<'r>(
    recipes: &'r [UpgradeRecipe],
    name: Option<&str>,
) -> Result<&'r UpgradeRecipe, String> {
    if recipes.is_empty() {
        return Err(
            "no upgrade recipe is approved for this repo: add one to its \
             `upgrade_recipes` before approving a major upgrade"
                .into(),
        );
    }
    let names = || {
        recipes
            .iter()
            .map(|r| format!("`{}`", r.name))
            .collect::<Vec<_>>()
            .join(", ")
    };
    let name = name
        .map(str::trim)
        .filter(|n| !n.is_empty())
        .ok_or_else(|| {
            format!(
                "approving a major upgrade needs the recipe to run: one of {}",
                names()
            )
        })?;
    recipes.iter().find(|r| r.name == name).ok_or_else(|| {
        format!(
            "no upgrade recipe `{name}` is approved for this repo: its recipes are {}",
            names()
        )
    })
}

/// The `upgrade` job of `target` on `repo_id`.
pub fn upgrade_job(repo_id: RepoId, target: &UpgradeTarget) -> Result<NewJob, String> {
    target.check()?;
    let issue_ref = target.to_ref();
    let ledger_key = IssueId::parse(default_ledger_key(&issue_ref)).map_err(|e| e.to_string())?;
    Ok(NewJob {
        repo_id,
        issue_ref,
        ledger_key,
        source: JobSource::Upgrade,
        priority: None,
        sla_deadline: None,
    })
}

/// The issue of an `upgrade` job, under the job's ledger key: the
/// platform runs the recipe it names before the agent starts.
pub fn upgrade_issue(job: &Job) -> Result<IssueInput, Attempt> {
    let target = UpgradeTarget::from_ref(&job.issue_ref).map_err(Attempt::Rejected)?;
    Ok(IssueInput {
        id: job.ledger_key.as_str().to_owned(),
        title: target.title(),
        body: target.body(),
        url: String::new(),
        base: None,
        hidden: None,
        kind: None,
        cve: None,
        upgrade: Some(target.recipe),
        source: Some("upgrade".into()),
        memory: String::new(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn target() -> UpgradeTarget {
        UpgradeTarget {
            recipe: "boot-3".into(),
            product: "spring-boot".into(),
            cycle: "2.7".into(),
            version: "3.4.1".into(),
            campaign: None,
        }
    }

    fn recipe(name: &str) -> UpgradeRecipe {
        UpgradeRecipe {
            name: name.into(),
            version: "1".into(),
            bumps: vec![],
            command: vec!["true".into()],
        }
    }

    #[test]
    fn a_target_reads_back_from_its_ref() {
        let t = target();
        assert_eq!(t.to_ref(), "upgrade:boot-3 spring-boot 2.7 3.4.1");
        assert_eq!(UpgradeTarget::from_ref(&t.to_ref()).unwrap(), t);
        let c = UpgradeTarget {
            campaign: Some(12),
            ..target()
        };
        assert_eq!(
            c.to_ref(),
            "upgrade:boot-3 spring-boot 2.7 3.4.1 campaign-12"
        );
        assert_eq!(UpgradeTarget::from_ref(&c.to_ref()).unwrap(), c);
        assert!(c.body().contains("Upgrade campaign 12"));
    }

    #[test]
    fn a_ref_that_is_not_plain_is_refused() {
        for bad in [
            "upgrade:boot-3 spring-boot 2.7",
            "cve:GHSA-x a 1",
            "upgrade:-rf spring-boot 2.7 3",
            "upgrade:boot-3 spring boot 2.7 3",
            "upgrade:boot-3 spring-boot 2.7 3;rm",
            "upgrade:boot-3 spring-boot 2.7 3 campaign-x",
            "upgrade:boot-3 spring-boot 2.7 3 campaign-012",
            "upgrade:boot-3 spring-boot 2.7 3 more words",
        ] {
            assert!(UpgradeTarget::from_ref(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn the_recipe_must_be_one_the_repo_approved() {
        let none = approved_recipe(&[], Some("boot-3")).unwrap_err();
        assert!(none.contains("no upgrade recipe is approved"), "{none}");

        let recipes = [recipe("boot-3"), recipe("java-21")];
        let unnamed = approved_recipe(&recipes, None).unwrap_err();
        assert!(unnamed.contains("`boot-3`, `java-21`"), "{unnamed}");
        let blank = approved_recipe(&recipes, Some("  ")).unwrap_err();
        assert!(blank.contains("needs the recipe"), "{blank}");
        let other = approved_recipe(&recipes, Some("boot-4")).unwrap_err();
        assert!(other.contains("no upgrade recipe `boot-4`"), "{other}");

        assert_eq!(
            approved_recipe(&recipes, Some("java-21")).unwrap().name,
            "java-21"
        );
    }

    #[test]
    fn a_label_s_upgrade_reads_back_from_its_ref_and_is_no_eol_target() {
        let label = LabelUpgrade {
            recipe: "shared-money-2".into(),
            issue_ref: "acme/svc-cart#12".into(),
        };
        let job = label_upgrade_job(RepoId(3), &label).unwrap();
        assert_eq!(job.issue_ref, "upgrade:shared-money-2 acme/svc-cart#12");
        assert_eq!(job.source, JobSource::Upgrade);
        assert_eq!(LabelUpgrade::from_ref(&job.issue_ref), Some(label));
        assert!(UpgradeTarget::from_ref(&job.issue_ref).is_err());
        // A GitLab issue of a subgroup.
        assert!(LabelUpgrade::from_ref("upgrade:boot-3 group/sub/app#4").is_some());
        for other in [
            "upgrade:boot-3 spring-boot 2.7 3.4.1",
            "upgrade:boot-3 acme/shop#x",
            "upgrade:-rf acme/shop#1",
            "upgrade:boot-3 acme/shop#1 more",
            "acme/shop#1",
        ] {
            assert_eq!(LabelUpgrade::from_ref(other), None, "{other}");
        }
    }

    #[test]
    fn an_upgrade_job_carries_its_recipe_to_the_run() {
        let new = upgrade_job(RepoId(7), &target()).unwrap();
        assert_eq!(new.source, JobSource::Upgrade);
        assert_eq!(new.issue_ref, "upgrade:boot-3 spring-boot 2.7 3.4.1");
        let key = new.ledger_key.as_str();
        assert!(key.starts_with("UPGRADE-BOOT-3-SPRING-BOOT"), "{key}");
    }
}
