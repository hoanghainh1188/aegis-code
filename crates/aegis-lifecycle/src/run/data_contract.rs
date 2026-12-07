//! A dbt repo's ticket whose base build fails on its data (#762, ADR 0022
//! prerequisite 3): before any worktree of the job's, the base is built
//! once in a checkout of its own, in the sandbox as the gate builds it,
//! and `dbt parse` writes its manifest. When the build fails first on a
//! generic data test of a seed, a source or a staging model, and nothing
//! of the code fails (`aegis_gate::data_contract_failure`), the ticket is
//! the data's: it goes to the diagnosis lane with the rows `dbt show`
//! previews, and no PR is opened. aegis does not widen a contract.
//!
//! Anything else, including a check that cannot run, leaves the ticket to
//! the fix loop, as before.

use aegis_gate::{DataContractFailure, MANIFEST_PATH};
use aegis_lang::TestOutput;

use super::*;

/// What the base's build failed on, and the failing rows when `dbt show`
/// gave them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct DataContract {
    pub(crate) failure: DataContractFailure,
    pub(crate) rows: Option<Vec<String>>,
}

/// The repo's part whose tests the gate reads as dbt's, with the command
/// that writes its manifest.
fn dbt_part(profiles: &RepoProfiles) -> Option<&ProfilePart> {
    profiles.parts().iter().find(|p| {
        p.profile.gate.test_output == Some(TestOutput::Dbt)
            && p.profile.gate.test_manifest.is_some()
    })
}

/// Runs `argv` in `dir` with `runner`, its output in `log`; the output.
async fn output(
    runner: &Runner,
    argv: Vec<String>,
    dir: &Path,
    log: PathBuf,
) -> Result<String, LifecycleError> {
    let (runner, dir) = (runner.clone(), dir.to_path_buf());
    let ran = tokio::task::spawn_blocking(move || runner.run(&argv, &dir, &log, &[]))
        .await
        .map_err(|e| {
            LifecycleError::Config(format!("the base's dbt build did not finish: {e}"))
        })??;
    Ok(std::fs::read_to_string(&ran.log).unwrap_or_default())
}

/// The data test the base of `issue` fails on, when the failure is the
/// data's; `None` for a repo that is not dbt's and for anything else.
pub(crate) async fn at_base(
    cfg: &RunConfig,
    profiles: &RepoProfiles,
    issue: &IssueInput,
    cancel: &CancellationToken,
) -> Result<Option<DataContract>, LifecycleError> {
    let Some(part) = dbt_part(profiles) else {
        return Ok(None);
    };
    let gate = &part.profile.gate;
    let render = |c: &aegis_lang::CommandTemplate| {
        c.render(&[])
            .map_err(|e| LifecycleError::Config(e.to_string()))
    };
    let build = render(&gate.test)?;
    let manifest = match &gate.test_manifest {
        Some(c) => render(c)?,
        None => return Ok(None),
    };
    let base = job::resolve(
        &cfg.repo.path,
        issue.base.as_deref().unwrap_or(&cfg.repo.base),
    )?;
    let job_dir = cfg.run.state_dir.join("jobs").join(&issue.id);
    let checkout = job::Worktree::create(&cfg.repo.path, &base, &job_dir.join("data-contract"))?;
    let tree = checkout.path();
    if let Some(why) = fetch_base(cfg, part, tree, &job_dir, cancel).await? {
        tracing::info!(issue = %issue.id, %why, "the data-contract check did not run");
        return Ok(None);
    }
    let gate_cancel = CancelToken::new();
    let _stop = CancelOnDrop(gate_cancel.clone());
    let _watcher = AbortOnDrop(tokio::spawn({
        let (outer, inner) = (cancel.clone(), gate_cancel.clone());
        async move {
            outer.cancelled().await;
            inner.cancel();
        }
    }));
    let runner = Runner {
        env: vec![],
        timeout: Duration::from_secs(cfg.run.step_timeout_s),
        cancel: gate_cancel,
        sandbox: sandbox(cfg, part)?,
    };
    let dir = tree.join(&part.dir);
    let log = |name: &str| job_dir.join(format!("data-contract-{name}.log"));
    let built = output(&runner, build.clone(), &dir, log("build")).await?;
    output(&runner, manifest, &dir, log("manifest")).await?;
    if cancel.is_cancelled() {
        return Ok(None);
    }
    let manifest = std::fs::read_to_string(dir.join(MANIFEST_PATH)).unwrap_or_default();
    let Some(failure) = aegis_gate::data_contract_failure(&built, &manifest) else {
        return Ok(None);
    };
    // The rows, from the database the build left: shown when dbt gives
    // them, the ticket routed either way.
    let rows = match aegis_gate::show_command(&build, &failure.test) {
        Some(show) => aegis_gate::failing_rows(&output(&runner, show, &dir, log("show")).await?),
        None => None,
    };
    Ok(Some(DataContract { failure, rows }))
}

/// The platform's own finding, as the diagnosis report shows it: every
/// text from the repo or its database made inert.
pub(crate) fn render(found: &DataContract, locale: aegis_pr::Locale) -> String {
    let t = locale.strings();
    let inert = aegis_pr::inert;
    let f = &found.failure;
    let mut out = (t.data_contract)(&inert(&f.key), f.upstream.as_str(), &inert(&f.node));
    // The rows are the database's: in a fence, each inert, so none can
    // close it or render as anything but text.
    if let Some(rows) = &found.rows {
        out.push_str(&format!("\n\n{}\n\n```text\n", t.failing_rows));
        for row in rows {
            out.push_str(inert(row).trim_start_matches('\u{200b}'));
            out.push('\n');
        }
        out.push_str("```");
    }
    out.trim_end().to_owned()
}

#[cfg(test)]
mod tests {
    use super::*;
    use aegis_gate::Upstream;

    #[test]
    fn the_finding_names_the_test_and_shows_the_rows_inert() {
        let found = DataContract {
            failure: DataContractFailure {
                test: "accepted_values_stg_orders_status".into(),
                key: "stg_orders.status:accepted_values".into(),
                node: "stg_orders".into(),
                upstream: Upstream::Staging,
            },
            rows: Some(vec![
                "| value_field | n_records |".into(),
                "| ----------- | --------- |".into(),
                "| on_hold @team |         1 |".into(),
            ]),
        };
        for locale in aegis_pr::Locale::ALL {
            let text = render(&found, locale);
            assert!(text.contains("stg_orders.status:accepted_values"), "{text}");
            assert!(text.contains(locale.strings().failing_rows), "{text}");
            assert!(
                text.contains("```text\n| value_field | n_records |\n"),
                "{text}"
            );
            assert!(
                text.contains("\n| on_hold @\u{200b}team | 1 |\n```"),
                "{text}"
            );
        }
        let en = render(&found, aegis_pr::Locale::En);
        assert!(en.contains("of the staging model `stg_orders`"), "{en}");
        let no_rows = render(
            &DataContract {
                rows: None,
                ..found
            },
            aegis_pr::Locale::En,
        );
        assert!(!no_rows.contains("dbt show"), "{no_rows}");
    }
}
