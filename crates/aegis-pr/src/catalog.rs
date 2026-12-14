//! Translations as data (#828): one TOML file per language under a crate's
//! `i18n/`, embedded at compile time and read once, when its language is
//! first used. The platform's posts (`aegis-pr/i18n`) are keyed by the
//! field of [`crate::PrStrings`] they fill; the pages
//! (`aegis-server/i18n`) by their English text, which is why that crate
//! has no `en.toml`. Text with arguments names them as `{name}`
//! placeholders, the same in every language.

use std::cell::RefCell;
use std::collections::{BTreeSet, HashMap};

/// A catalog that cannot be used: the build embeds it, so its tests catch
/// this before it ships.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum CatalogError {
    #[error("catalog `{catalog}`: {message}")]
    Toml { catalog: String, message: String },
    #[error("catalog `{catalog}`: `{key}` is not text")]
    NotText { catalog: String, key: String },
    #[error("catalog `{catalog}`: no `{key}`")]
    Missing { catalog: String, key: String },
    #[error("catalog `{catalog}`: unknown keys {keys:?}")]
    Unknown { catalog: String, keys: Vec<String> },
    #[error("catalog `{catalog}`: `{key}` must name {expected:?}, names {found:?}")]
    Placeholders {
        catalog: String,
        key: String,
        expected: Vec<String>,
        found: Vec<String>,
    },
}

/// Text with `{name}` placeholders, filled in when it is used.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Template(&'static str);

impl Template {
    /// The names it uses, or `None` when a brace opens no placeholder.
    pub fn placeholders(&self) -> Option<BTreeSet<&'static str>> {
        let mut names = BTreeSet::new();
        let mut rest = self.0;
        while let Some(open) = rest.find(['{', '}']) {
            if rest[open..].starts_with('}') {
                return None;
            }
            let after = &rest[open + 1..];
            let close = after.find('}')?;
            let name = &after[..close];
            let plain =
                !name.is_empty() && name.bytes().all(|b| b.is_ascii_lowercase() || b == b'_');
            if !plain {
                return None;
            }
            names.insert(name);
            rest = &after[close + 1..];
        }
        Some(names)
    }

    /// The text with each `{name}` replaced by its value in `args`, in one
    /// pass: a value is never read for placeholders of its own.
    pub fn fill(&self, args: &[(&str, &str)]) -> String {
        let mut out = String::with_capacity(self.0.len());
        let mut rest = self.0;
        while let Some(open) = rest.find('{') {
            out.push_str(&rest[..open]);
            let after = &rest[open + 1..];
            let Some(close) = after.find('}') else {
                break;
            };
            let name = &after[..close];
            match args.iter().find(|(n, _)| *n == name) {
                Some((_, value)) => out.push_str(value),
                None => out.push_str(&rest[open..open + close + 2]),
            }
            rest = &after[close + 1..];
        }
        out.push_str(rest);
        out
    }
}

/// The phrases of a catalog keyed by their English text: the pages'.
pub fn phrases(
    catalog: &str,
    src: &str,
) -> Result<HashMap<&'static str, &'static str>, CatalogError> {
    let table = parse(catalog, src)?;
    table
        .into_iter()
        .map(|(key, value)| match value {
            toml::Value::String(text) => Ok((leak(key), leak(text))),
            _ => Err(CatalogError::NotText {
                catalog: catalog.to_owned(),
                key,
            }),
        })
        .collect()
}

/// Reads a catalog keyed by field, each key once: [`Reader::finish`]
/// names the keys nothing read.
pub(crate) struct Reader {
    catalog: String,
    table: toml::Table,
    read: RefCell<BTreeSet<String>>,
}

impl Reader {
    pub(crate) fn new(catalog: &str, src: &str) -> Result<Self, CatalogError> {
        Ok(Self {
            catalog: catalog.to_owned(),
            table: parse(catalog, src)?,
            read: RefCell::default(),
        })
    }

    /// The text at `key`.
    pub(crate) fn text(&self, key: &str) -> Result<&'static str, CatalogError> {
        self.text_in(&self.table, key, key)
    }

    /// The template at `key`, naming exactly `names`.
    pub(crate) fn template(&self, key: &str, names: &[&str]) -> Result<Template, CatalogError> {
        let template = Template(self.text(key)?);
        let expected: BTreeSet<&str> = names.iter().copied().collect();
        let found = template.placeholders();
        if found.as_ref() == Some(&expected) {
            return Ok(template);
        }
        Err(CatalogError::Placeholders {
            catalog: self.catalog.clone(),
            key: key.to_owned(),
            expected: expected.iter().map(|n| (*n).to_owned()).collect(),
            found: found
                .map(|f| f.iter().map(|n| (*n).to_owned()).collect())
                .unwrap_or_else(|| vec!["(a stray brace)".to_owned()]),
        })
    }

    /// The text at `key` of the table `table`.
    pub(crate) fn text_of(&self, table: &str, key: &str) -> Result<&'static str, CatalogError> {
        let missing = || CatalogError::Missing {
            catalog: self.catalog.clone(),
            key: table.to_owned(),
        };
        let inner = self.table.get(table).ok_or_else(missing)?;
        let inner = inner.as_table().ok_or_else(|| CatalogError::NotText {
            catalog: self.catalog.clone(),
            key: table.to_owned(),
        })?;
        self.read.borrow_mut().insert(table.to_owned());
        self.text_in(inner, key, &format!("{table}.{key}"))
    }

    fn text_in(
        &self,
        table: &toml::Table,
        key: &str,
        path: &str,
    ) -> Result<&'static str, CatalogError> {
        self.read.borrow_mut().insert(path.to_owned());
        match table.get(key) {
            Some(toml::Value::String(text)) => Ok(leak(text.clone())),
            Some(_) => Err(CatalogError::NotText {
                catalog: self.catalog.clone(),
                key: path.to_owned(),
            }),
            None => Err(CatalogError::Missing {
                catalog: self.catalog.clone(),
                key: path.to_owned(),
            }),
        }
    }

    /// `Ok` when every key of the catalog was read.
    pub(crate) fn finish(self) -> Result<(), CatalogError> {
        let read = self.read.into_inner();
        let mut unknown = Vec::new();
        for (key, value) in &self.table {
            match value.as_table() {
                Some(inner) => unknown.extend(
                    inner
                        .keys()
                        .map(|k| format!("{key}.{k}"))
                        .filter(|path| !read.contains(path)),
                ),
                None if !read.contains(key) => unknown.push(key.clone()),
                None => {}
            }
        }
        if unknown.is_empty() {
            Ok(())
        } else {
            Err(CatalogError::Unknown {
                catalog: self.catalog,
                keys: unknown,
            })
        }
    }
}

fn parse(catalog: &str, src: &str) -> Result<toml::Table, CatalogError> {
    src.parse::<toml::Table>().map_err(|e| CatalogError::Toml {
        catalog: catalog.to_owned(),
        message: e.to_string(),
    })
}

/// A catalog's text lives as long as the process: each is read once.
fn leak(text: String) -> &'static str {
    Box::leak(text.into_boxed_str())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_template_is_filled_in_one_pass() {
        let t = Template("{who} said {what}, {who} again");
        assert_eq!(
            t.fill(&[("who", "lan"), ("what", "{who}")]),
            "lan said {who}, lan again"
        );
        assert_eq!(t.placeholders(), Some(BTreeSet::from(["what", "who"])));
        assert_eq!(Template("a } b").placeholders(), None);
        assert_eq!(Template("a {B} b").placeholders(), None);
        assert_eq!(Template("no braces").placeholders(), Some(BTreeSet::new()));
    }

    #[test]
    fn a_reader_names_what_is_missing_unknown_or_misnamed() {
        let reader = Reader::new(
            "t",
            "a = \"x\"\nb = \"{n} more\"\nextra = \"y\"\n[k]\ns = \"z\"\nt = \"w\"\n",
        )
        .unwrap();
        assert_eq!(reader.text("a"), Ok("x"));
        assert!(matches!(
            reader.text("nope"),
            Err(CatalogError::Missing { .. })
        ));
        assert!(matches!(
            reader.template("b", &["count"]),
            Err(CatalogError::Placeholders { .. })
        ));
        assert_eq!(
            reader.template("b", &["n"]).unwrap().fill(&[("n", "2")]),
            "2 more"
        );
        assert_eq!(reader.text_of("k", "s"), Ok("z"));
        match reader.finish() {
            Err(CatalogError::Unknown { keys, .. }) => assert_eq!(keys, ["extra", "k.t"]),
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn phrases_are_text_only() {
        let map = phrases("p", "\"Jobs\" = \"ジョブ\"\n").unwrap();
        assert_eq!(map.get("Jobs"), Some(&"ジョブ"));
        assert!(matches!(
            phrases("p", "\"Jobs\" = 1\n"),
            Err(CatalogError::NotText { .. })
        ));
        assert!(matches!(
            phrases("p", "= nope"),
            Err(CatalogError::Toml { .. })
        ));
    }
}
