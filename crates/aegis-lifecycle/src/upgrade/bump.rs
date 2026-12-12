//! The version bumps an upgrade recipe can name instead of a command
//! (#754, ADR 0020 follow-up (b)): a Maven `<parent>` or property-managed
//! version, and a Cargo major version. The platform makes them the same way
//! every time: the pom is edited in place, only the version's text changing,
//! and `cargo add` rewrites the manifest and the lockfile of a crate.

use std::path::Path;

use aegis_lang::ProfilePart;
use serde::{Deserialize, Serialize};
use tokio_util::sync::CancellationToken;

use crate::cve::run_platform_command;
use crate::{LifecycleError, RunConfig};

/// One bump of `[[repo.upgrade_recipes]]`'s `bumps`, run in the root part's
/// directory before the recipe's `command`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "kebab-case", deny_unknown_fields)]
pub enum Bump {
    /// The project's `<parent>` version in `pom.xml` (a Spring Boot starter
    /// parent).
    MavenParent { to: String },
    /// A property of the project's `<properties>` in `pom.xml` that holds a
    /// version.
    MavenProperty { name: String, to: String },
    /// A Cargo dependency's version requirement, then its lockfile entry
    /// (`cargo add <name>@<to>`, in each table that declares it).
    CargoMajor { name: String, to: String },
}

/// A version the platform writes into a build file or passes as one
/// argument: no leading `-`, no space, no markup.
fn version_ok(v: &str) -> bool {
    v.len() <= 64
        && v.chars().next().is_some_and(|c| c.is_ascii_alphanumeric())
        && v.chars()
            .all(|c| c.is_ascii_alphanumeric() || ".-_+".contains(c))
}

fn name_ok(name: &str, extra: &str) -> bool {
    name.len() <= 128
        && name
            .chars()
            .next()
            .is_some_and(|c| c.is_ascii_alphanumeric() || c == '_')
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || extra.contains(c))
}

impl Bump {
    /// Why the bump cannot be approved as written.
    pub(crate) fn check(&self) -> Result<(), String> {
        let (name, extra, to) = match self {
            Bump::MavenParent { to } => (None, "", to),
            Bump::MavenProperty { name, to } => (Some(name), ".-_", to),
            Bump::CargoMajor { name, to } => (Some(name), "-_", to),
        };
        if let Some(name) = name
            && !name_ok(name, extra)
        {
            return Err(format!("`{name}` is not a plain name"));
        }
        if !version_ok(to) {
            return Err(format!("`{to}` is not a plain version"));
        }
        Ok(())
    }

    /// Runs the bump in `dir`. `Ok(Err(reason))` when it cannot apply.
    pub(crate) async fn run(
        &self,
        cfg: &RunConfig,
        part: &ProfilePart,
        dir: &Path,
        log: &Path,
        cancel: &CancellationToken,
    ) -> Result<Result<(), String>, LifecycleError> {
        match self {
            Bump::MavenParent { to } => edit(&dir.join("pom.xml"), |pom| set_parent(pom, to)),
            Bump::MavenProperty { name, to } => {
                edit(&dir.join("pom.xml"), |pom| set_property(pom, name, to))
            }
            Bump::CargoMajor { name, to } => {
                let path = dir.join("Cargo.toml");
                let manifest = match read(&path)? {
                    Ok(text) => text,
                    Err(why) => return Ok(Err(why)),
                };
                let commands = match cargo_add(&manifest, name, to) {
                    Ok(c) => c,
                    Err(why) => return Ok(Err(why)),
                };
                for argv in commands {
                    if let Err(tail) =
                        run_platform_command(cfg, part, argv, dir, log, cancel).await?
                    {
                        return Ok(Err(format!("`cargo add {name}@{to}` failed:\n{tail}")));
                    }
                }
                Ok(Ok(()))
            }
        }
    }
}

fn read(path: &Path) -> Result<Result<String, String>, LifecycleError> {
    match std::fs::read_to_string(path) {
        Ok(text) => Ok(Ok(text)),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            let name = path.file_name().unwrap_or_default().to_string_lossy();
            Ok(Err(format!(
                "there is no {name} in the project's directory"
            )))
        }
        Err(e) => Err(LifecycleError::io(path, &e)),
    }
}

fn edit(
    path: &Path,
    change: impl FnOnce(&str) -> Result<String, String>,
) -> Result<Result<(), String>, LifecycleError> {
    let text = match read(path)? {
        Ok(text) => text,
        Err(why) => return Ok(Err(why)),
    };
    match change(&text) {
        Ok(changed) => {
            std::fs::write(path, changed).map_err(|e| LifecycleError::io(path, &e))?;
            Ok(Ok(()))
        }
        Err(why) => Ok(Err(why)),
    }
}

/// The child element `name` of `node`, when there is exactly one.
fn child<'a, 'i>(
    node: roxmltree::Node<'a, 'i>,
    name: &str,
) -> Result<Option<roxmltree::Node<'a, 'i>>, String> {
    let mut found = node
        .children()
        .filter(|c| c.is_element() && c.tag_name().name() == name);
    match (found.next(), found.next()) {
        (Some(one), None) => Ok(Some(one)),
        (None, _) => Ok(None),
        (Some(_), Some(_)) => Err(format!(
            "pom.xml: <{}> has more than one <{name}>",
            node.tag_name().name()
        )),
    }
}

/// `pom` with the text of `element` replaced by `to`; the rest of the
/// file, comments and layout included, as it was.
fn replace_text(
    pom: &str,
    element: roxmltree::Node,
    what: &str,
    to: &str,
) -> Result<String, String> {
    let mut children = element.children();
    let text = match (children.next(), children.next()) {
        (Some(t), None) if t.is_text() => t,
        _ => return Err(format!("pom.xml: {what} is not a plain version to replace")),
    };
    let current = text.text().unwrap_or_default().trim();
    if current.is_empty() || current.contains("${") {
        return Err(format!(
            "pom.xml: {what} is `{current}`, not a plain version to replace"
        ));
    }
    let range = text.range();
    // Keep the whitespace around the version as it was.
    let raw = &pom[range.clone()];
    let start = range.start + (raw.len() - raw.trim_start().len());
    let end = range.end - (raw.len() - raw.trim_end().len());
    Ok(format!("{}{to}{}", &pom[..start], &pom[end..]))
}

fn parse(pom: &str) -> Result<roxmltree::Document<'_>, String> {
    roxmltree::Document::parse(pom).map_err(|e| format!("pom.xml does not parse: {e}"))
}

/// The project's `<parent><version>` set to `to`.
pub(crate) fn set_parent(pom: &str, to: &str) -> Result<String, String> {
    let doc = parse(pom)?;
    let parent = child(doc.root_element(), "parent")?
        .ok_or("pom.xml: the project has no <parent> to bump")?;
    let version = child(parent, "version")?.ok_or("pom.xml: <parent> has no <version>")?;
    replace_text(pom, version, "<parent>'s <version>", to)
}

/// The project's `<properties><name>` set to `to`.
pub(crate) fn set_property(pom: &str, name: &str, to: &str) -> Result<String, String> {
    let doc = parse(pom)?;
    let property = child(doc.root_element(), "properties")?
        .and_then(|p| child(p, name).transpose())
        .transpose()?
        .ok_or_else(|| format!("pom.xml: the project's <properties> has no <{name}>"))?;
    replace_text(pom, property, &format!("<{name}>"), to)
}

/// The `cargo add` runs that move `name` to `to` in every dependency table
/// of `manifest` that declares it.
pub(crate) fn cargo_add(manifest: &str, name: &str, to: &str) -> Result<Vec<Vec<String>>, String> {
    let table: toml::Table =
        toml::from_str(manifest).map_err(|e| format!("Cargo.toml does not parse: {e}"))?;
    let declared = |key: &str| table.get(key).and_then(|t| t.get(name));
    let mut commands = vec![];
    for (key, flag) in [
        ("dependencies", None),
        ("dev-dependencies", Some("--dev")),
        ("build-dependencies", Some("--build")),
    ] {
        let Some(dep) = declared(key) else { continue };
        if dep.get("workspace").and_then(toml::Value::as_bool) == Some(true) {
            return Err(format!(
                "Cargo.toml: `{name}` in [{key}] comes from the workspace's dependencies, \
                 which `cargo add` does not edit"
            ));
        }
        let mut argv = vec!["cargo".to_owned(), "add".to_owned(), format!("{name}@{to}")];
        argv.extend(flag.map(str::to_owned));
        commands.push(argv);
    }
    if commands.is_empty() {
        return Err(format!(
            "Cargo.toml: `{name}` is not in [dependencies], [dev-dependencies] or \
             [build-dependencies]"
        ));
    }
    Ok(commands)
}

#[cfg(test)]
mod tests {
    use super::*;

    const POM: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<project xmlns="http://maven.apache.org/POM/4.0.0">
    <modelVersion>4.0.0</modelVersion>
    <version>2.6.2</version>
    <parent>
        <groupId>org.springframework.boot</groupId>
        <artifactId>spring-boot-starter-parent</artifactId>
        <version>2.6.2</version>
        <relativePath/> <!-- lookup parent from Maven repository -->
    </parent>
    <properties>
        <!-- <springdoc.version>0.0.1</springdoc.version> -->
        <springdoc.version>1.6.11</springdoc.version>
        <jaxb.version>${other}</jaxb.version>
    </properties>
    <profiles><profile><properties><springdoc.version>9</springdoc.version></properties></profile></profiles>
</project>
"#;

    #[test]
    fn the_parent_s_version_changes_and_nothing_else() {
        let bumped = set_parent(POM, "3.0.2").unwrap();
        assert_eq!(
            bumped,
            POM.replacen(
                "<version>2.6.2</version>\n        <relativePath/>",
                "<version>3.0.2</version>\n        <relativePath/>",
                1
            )
        );
        // The project's own version is not the parent's.
        assert!(bumped.contains("    <version>2.6.2</version>\n    <parent>"));
    }

    #[test]
    fn a_property_of_the_project_changes_not_one_in_a_comment_or_a_profile() {
        let bumped = set_property(POM, "springdoc.version", "2.0.2").unwrap();
        assert_eq!(
            bumped,
            POM.replacen(
                "<springdoc.version>1.6.11</springdoc.version>",
                "<springdoc.version>2.0.2</springdoc.version>",
                1
            )
        );
    }

    #[test]
    fn what_cannot_be_bumped_is_named() {
        let err = set_property(POM, "missing.version", "1").unwrap_err();
        assert!(err.contains("has no <missing.version>"), "{err}");
        let err = set_property(POM, "jaxb.version", "1").unwrap_err();
        assert!(err.contains("not a plain version"), "{err}");
        let err = set_parent("<project><version>1</version></project>", "2").unwrap_err();
        assert!(err.contains("no <parent>"), "{err}");
        let err = set_parent("<project><parent>", "2").unwrap_err();
        assert!(err.contains("does not parse"), "{err}");
    }

    #[test]
    fn cargo_add_runs_in_each_table_that_declares_the_crate() {
        let manifest = "[package]\nname = \"svc\"\n\n[dependencies]\nserde = \"1\"\n\
                        shared-money = { version = \"1.4\", features = [\"tax\"] }\n\n\
                        [dev-dependencies]\nshared-money = \"1.4\"\n";
        assert_eq!(
            cargo_add(manifest, "shared-money", "2.0").unwrap(),
            vec![
                vec!["cargo", "add", "shared-money@2.0"],
                vec!["cargo", "add", "shared-money@2.0", "--dev"],
            ]
        );
        let err = cargo_add(manifest, "tokio", "1").unwrap_err();
        assert!(err.contains("`tokio` is not in"), "{err}");
        let err = cargo_add(
            "[dependencies]\nserde = { workspace = true }\n",
            "serde",
            "2",
        )
        .unwrap_err();
        assert!(err.contains("workspace"), "{err}");
    }

    #[test]
    fn names_and_versions_are_plain() {
        let parent = |to: &str| Bump::MavenParent { to: to.into() }.check();
        assert!(parent("3.0.2").is_ok() && parent("2.0.0-RC1+build.5").is_ok());
        assert!(parent("-Dx").is_err() && parent("3 0").is_err() && parent("").is_err());
        let crate_ = |name: &str| {
            Bump::CargoMajor {
                name: name.into(),
                to: "2".into(),
            }
            .check()
        };
        assert!(crate_("shared-money").is_ok() && crate_("serde_json").is_ok());
        assert!(crate_("--offline").is_err() && crate_("a@b").is_err());
        let property = Bump::MavenProperty {
            name: "</x>".into(),
            to: "1".into(),
        };
        assert!(property.check().is_err());
    }

    #[test]
    fn a_bump_reads_from_the_recipe_s_toml() {
        #[derive(Deserialize)]
        struct R {
            bumps: Vec<Bump>,
        }
        let r: R = toml::from_str(
            r#"bumps = [
                { kind = "maven-parent", to = "3.0.2" },
                { kind = "maven-property", name = "springdoc.version", to = "2.0.2" },
                { kind = "cargo-major", name = "shared-money", to = "2.0" },
            ]"#,
        )
        .unwrap();
        assert_eq!(r.bumps.len(), 3);
        assert!(
            toml::from_str::<R>(r#"bumps = [{ kind = "maven-parent", to = "3", x = 1 }]"#).is_err()
        );
        assert!(toml::from_str::<R>(r#"bumps = [{ kind = "gradle", to = "3" }]"#).is_err());
    }
}
