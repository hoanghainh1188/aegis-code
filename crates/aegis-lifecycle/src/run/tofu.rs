//! Where OpenTofu gets its providers in the fetch and gate commands of an
//! `opentofu` part (#760, ADR 0021, ADR 0007): the deployment's
//! `[run.tofu]` mirror, CLI configuration and plugin cache.
//!
//! In a sandbox, the mirror and the CLI configuration are mounted
//! read-only in every container, the fetch step's included: no job may
//! change what every repo installs from. The plugin cache is a cache like
//! the profile's others, writable by the fetch step alone. On the machine,
//! the commands are pointed at the same paths.
//!
//! `tofu init` checks every provider it installs, from the mirror or the
//! cache, against the hashes of `.terraform.lock.hcl` (the profile's fetch
//! runs it with `-lockfile=readonly`).

use std::path::{Path, PathBuf};

use aegis_gate::Sandbox;
use aegis_lang::{Language, ResolvedProfile};

use crate::{LifecycleError, RunConfig, TofuSettings};

/// Where a sandbox finds the CLI configuration.
const CLI_CONFIG_IN: &str = "/aegis-tofu/tofurc";
/// Where a sandbox finds the plugin cache.
const PLUGINS_IN: &str = "/aegis-tofu-plugins";
const CLI_CONFIG_VAR: &str = "TF_CLI_CONFIG_FILE";
const PLUGINS_VAR: &str = "TF_PLUGIN_CACHE_DIR";

fn is_tofu(profile: &ResolvedProfile) -> bool {
    profile.profile.language == Language::OpenTofu
}

/// A CLI configuration that installs every provider from `mirror` alone:
/// with no `direct` block, OpenTofu never asks a registry.
fn mirror_only(mirror: &Path) -> String {
    format!(
        "# Written by aegis (#760): providers come from the deployment's mirror alone.\n\
         provider_installation {{\n  filesystem_mirror {{\n    path = \"{}\"\n  }}\n}}\n",
        mirror.display()
    )
}

/// The CLI configuration on the host: the deployment's, or one written
/// under `state_dir` for its mirror; `None` without either.
fn cli_config(tofu: &TofuSettings, state_dir: &Path) -> Result<Option<PathBuf>, LifecycleError> {
    if let Some(file) = &tofu.cli_config {
        if !file.is_file() {
            return Err(LifecycleError::Config(format!(
                "run.tofu.cli_config `{}` is not a file",
                file.display()
            )));
        }
        return Ok(Some(file.clone()));
    }
    let Some(mirror) = &tofu.mirror else {
        return Ok(None);
    };
    let dir = state_dir.join("tofu");
    std::fs::create_dir_all(&dir).map_err(|e| LifecycleError::io(&dir, &e))?;
    let file = dir.join("tofurc");
    // Jobs write it at once: each its own file, renamed into place.
    let tmp = dir.join(format!("tofurc.{}.tmp", std::process::id()));
    std::fs::write(&tmp, mirror_only(mirror)).map_err(|e| LifecycleError::io(&tmp, &e))?;
    std::fs::rename(&tmp, &file).map_err(|e| LifecycleError::io(&file, &e))?;
    Ok(Some(file))
}

fn mirror(tofu: &TofuSettings) -> Result<Option<&Path>, LifecycleError> {
    let Some(mirror) = tofu.mirror.as_deref() else {
        return Ok(None);
    };
    if !mirror.is_dir() {
        return Err(LifecycleError::Config(format!(
            "run.tofu.mirror `{}` is not a directory",
            mirror.display()
        )));
    }
    Ok(Some(mirror))
}

fn plugin_cache(tofu: &TofuSettings) -> Result<Option<&Path>, LifecycleError> {
    let Some(cache) = tofu.plugin_cache.as_deref() else {
        return Ok(None);
    };
    std::fs::create_dir_all(cache).map_err(|e| LifecycleError::io(cache, &e))?;
    Ok(Some(cache))
}

/// `sandbox` of a part of `profile`, with the deployment's providers when
/// the part is an OpenTofu stack.
pub(crate) fn supply_sandbox(
    cfg: &RunConfig,
    profile: &ResolvedProfile,
    sandbox: &mut Sandbox,
) -> Result<(), LifecycleError> {
    let tofu = &cfg.run.tofu;
    if !is_tofu(profile) || !tofu.is_set() {
        return Ok(());
    }
    if let Some(mirror) = mirror(tofu)? {
        let at = mirror.display().to_string();
        sandbox.fixed_mounts.push((mirror.to_path_buf(), at));
    }
    if let Some(file) = cli_config(tofu, &cfg.run.state_dir)? {
        sandbox.fixed_mounts.push((file, CLI_CONFIG_IN.to_owned()));
        sandbox
            .env
            .push((CLI_CONFIG_VAR.into(), CLI_CONFIG_IN.into()));
    }
    if let Some(cache) = plugin_cache(tofu)? {
        sandbox
            .mounts
            .push((cache.to_path_buf(), PLUGINS_IN.to_owned()));
        sandbox.env.push((PLUGINS_VAR.into(), PLUGINS_IN.into()));
    }
    Ok(())
}

/// The gate's environment on the machine, without a sandbox: the
/// deployment's providers when any of `profiles` is an OpenTofu stack.
pub(crate) fn machine_env<'p>(
    cfg: &RunConfig,
    mut profiles: impl Iterator<Item = &'p ResolvedProfile>,
) -> Result<Vec<(String, String)>, LifecycleError> {
    let tofu = &cfg.run.tofu;
    if cfg.run.sandbox || !tofu.is_set() || !profiles.any(is_tofu) {
        return Ok(vec![]);
    }
    mirror(tofu)?;
    let mut env = Vec::new();
    if let Some(file) = cli_config(tofu, &cfg.run.state_dir)? {
        env.push((CLI_CONFIG_VAR.into(), file.display().to_string()));
    }
    if let Some(cache) = plugin_cache(tofu)? {
        env.push((PLUGINS_VAR.into(), cache.display().to_string()));
    }
    Ok(env)
}

#[cfg(test)]
mod tests {
    use aegis_gate::Hardening;
    use aegis_lang::{ProfileOverrides, Profiles};

    use super::*;

    const POC: &str = include_str!("../../../../config/poc.toml");

    fn profile(language: Language) -> ResolvedProfile {
        Profiles::builtin()
            .unwrap()
            .get(language)
            .unwrap()
            .resolve(&ProfileOverrides::default())
            .unwrap()
    }

    /// A fresh directory of this test's own.
    fn scratch(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("aegis-tofu-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    /// The POC config, its state under `dir`, with `tofu` and `sandbox`.
    fn config(dir: &Path, tofu: TofuSettings, sandbox: bool) -> RunConfig {
        let mut cfg = RunConfig::from_toml(POC).unwrap();
        cfg.run.state_dir = dir.join("state");
        cfg.run.sandbox = sandbox;
        cfg.run.tofu = tofu;
        cfg
    }

    fn sandbox() -> Sandbox {
        Sandbox {
            docker: "docker".into(),
            image: "aegis-sandbox-opentofu".into(),
            mounts: vec![],
            env: vec![],
            network: None,
            read_only_mounts: true,
            fixed_mounts: vec![],
            hardening: Hardening::default(),
        }
    }

    #[test]
    fn a_mirror_alone_installs_from_it_and_never_from_a_registry() {
        let text = mirror_only(Path::new("/srv/tofu-mirror"));
        assert!(text.contains("filesystem_mirror {\n    path = \"/srv/tofu-mirror\""));
        assert!(!text.contains("direct"), "{text}");
        assert!(!text.contains("network_mirror"), "{text}");
    }

    #[test]
    fn a_stack_s_sandbox_mounts_the_mirror_read_only_and_the_cache_as_a_cache() {
        let dir = scratch("sandbox");
        let mirror = dir.join("mirror");
        std::fs::create_dir_all(&mirror).unwrap();
        let tofu = TofuSettings {
            cli_config: None,
            mirror: Some(mirror.clone()),
            plugin_cache: Some(dir.join("plugins")),
        };
        let cfg = config(&dir, tofu, true);
        let mut s = sandbox();
        supply_sandbox(&cfg, &profile(Language::OpenTofu), &mut s).unwrap();

        let written = cfg.run.state_dir.join("tofu/tofurc");
        assert_eq!(
            s.fixed_mounts,
            [
                (mirror.clone(), mirror.display().to_string()),
                (written.clone(), CLI_CONFIG_IN.to_owned()),
            ]
        );
        assert!(
            std::fs::read_to_string(&written)
                .unwrap()
                .contains(&format!("path = \"{}\"", mirror.display()))
        );
        assert_eq!(s.mounts, [(dir.join("plugins"), PLUGINS_IN.to_owned())]);
        assert!(dir.join("plugins").is_dir(), "the cache is made");
        assert_eq!(
            s.env,
            [
                (CLI_CONFIG_VAR.to_owned(), CLI_CONFIG_IN.to_owned()),
                (PLUGINS_VAR.to_owned(), PLUGINS_IN.to_owned()),
            ]
        );

        // Another profile's sandbox is left as it is.
        let mut other = sandbox();
        supply_sandbox(&cfg, &profile(Language::Helm), &mut other).unwrap();
        assert_eq!(other, sandbox());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn the_deployment_s_cli_config_wins_and_must_exist() {
        let dir = scratch("cli-config");
        let file = dir.join("tofurc");
        let tofu = TofuSettings {
            cli_config: Some(file.clone()),
            mirror: None,
            plugin_cache: None,
        };
        let cfg = config(&dir, tofu.clone(), true);
        let err = supply_sandbox(&cfg, &profile(Language::OpenTofu), &mut sandbox()).unwrap_err();
        assert!(err.to_string().contains("is not a file"), "{err}");

        std::fs::write(&file, "provider_installation {}\n").unwrap();
        let mut s = sandbox();
        supply_sandbox(&cfg, &profile(Language::OpenTofu), &mut s).unwrap();
        assert_eq!(s.fixed_mounts, [(file.clone(), CLI_CONFIG_IN.to_owned())]);
        assert!(!cfg.run.state_dir.join("tofu").exists(), "none written");

        // On the machine, the commands are pointed at the host's paths,
        // when a part is a stack and the gate has no sandbox.
        let cfg = config(&dir, tofu, false);
        let stack = profile(Language::OpenTofu);
        let rust = profile(Language::Rust);
        assert_eq!(
            machine_env(&cfg, [&rust, &stack].into_iter()).unwrap(),
            [(CLI_CONFIG_VAR.to_owned(), file.display().to_string())]
        );
        assert!(machine_env(&cfg, [&rust].into_iter()).unwrap().is_empty());
        let sandboxed = config(&dir, cfg.run.tofu.clone(), true);
        assert!(
            machine_env(&sandboxed, [&stack].into_iter())
                .unwrap()
                .is_empty()
        );
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
