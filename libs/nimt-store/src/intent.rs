//! Editor intents (spec §7.1): structural commands record which anchor they
//! acted on, so the next commit keeps its NodeId even when the matcher would
//! not pair it (a rename plus a large body change, say).

use crate::error::{Error, Result};
use crate::hash::Hash;
use crate::repo::Repo;
use nimt_core::anchor::AnchorTree;
use nimt_diff::anchor::NodeId;
use serde::{Deserialize, Serialize};
use std::fs;

#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Default)]
pub struct IntentLog {
    /// HEAD when the intents were recorded; a log for another HEAD is ignored.
    pub head: Option<Hash>,
    pub intents: Vec<Intent>,
}

#[derive(Serialize, Deserialize, Debug, Clone, PartialEq)]
pub struct Intent {
    pub path: String,
    /// The anchor's id at HEAD.
    pub id: NodeId,
    pub kind: String,
    pub locate: Locate,
}

/// How to find the anchor again in the committed file.
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq)]
pub enum Locate {
    /// Its (new) name, after a rename.
    Name(String),
    /// Its shape hash (code without trivia), after a move.
    Shape(u64),
}

impl Intent {
    /// The single anchor of `tree` this intent points at.
    pub fn find(&self, tree: &AnchorTree) -> Option<usize> {
        let mut hits = tree.anchors.iter().enumerate().filter(|(_, a)| {
            a.kind == self.kind
                && match &self.locate {
                    Locate::Name(n) => a.name.as_deref() == Some(n.as_str()),
                    Locate::Shape(s) => a.shape_hash == *s,
                }
        });
        let first = hits.next()?.0;
        hits.next().is_none().then_some(first)
    }
}

impl Repo {
    fn intent_path(&self) -> std::path::PathBuf {
        self.root().join(".nimt").join("intents")
    }

    /// Intents recorded against the current HEAD (empty otherwise).
    pub fn intents(&self) -> Result<Vec<Intent>> {
        let p = self.intent_path();
        let Ok(bytes) = fs::read(&p) else { return Ok(Vec::new()) };
        let log: IntentLog = match bincode::deserialize(&bytes) {
            Ok(l) => l,
            Err(_) => return Ok(Vec::new()), // unreadable log: ignore, it is only a hint
        };
        Ok(if log.head == self.head()? { log.intents } else { Vec::new() })
    }

    /// Append an intent for the current HEAD. A later intent for the same id
    /// replaces an earlier one.
    pub fn record_intent(&self, intent: Intent) -> Result<()> {
        let mut intents = self.intents()?;
        intents.retain(|i| i.id != intent.id);
        intents.push(intent);
        let log = IntentLog { head: self.head()?, intents };
        let bytes = bincode::serialize(&log).map_err(|e| Error::Encode(e.to_string()))?;
        let p = self.intent_path();
        let tmp = p.with_file_name(format!("intents.tmp-{}", std::process::id()));
        fs::write(&tmp, bytes)?;
        fs::rename(&tmp, &p)?;
        Ok(())
    }

    pub fn clear_intents(&self) -> Result<()> {
        let p = self.intent_path();
        if p.exists() {
            fs::remove_file(p)?;
        }
        Ok(())
    }
}

impl Repo {
    fn config_path(&self) -> std::path::PathBuf {
        self.root().join(".nimt").join("config")
    }

    /// A value from `.nimt/config` (`key = value` lines).
    pub fn config_get(&self, key: &str) -> Option<String> {
        let s = fs::read_to_string(self.config_path()).ok()?;
        s.lines()
            .filter_map(|l| l.split_once('='))
            .find(|(k, _)| k.trim() == key)
            .map(|(_, v)| v.trim().to_string())
            .filter(|v| !v.is_empty())
    }

    /// Commit author: `$NIMT_AUTHOR`, else `.nimt/config` `user.name`, else
    /// git's `user.name` (`~/.gitconfig`, `$XDG_CONFIG_HOME/git/config`; a
    /// tiny parser, no includes), else "unknown". The CLI's `--author`
    /// overrides this.
    /// `$NIMT_AUTHOR` or `.nimt/config` `user.name`, if set.
    pub fn default_author_without_git(&self) -> Option<String> {
        std::env::var("NIMT_AUTHOR").ok().filter(|s| !s.is_empty()).or_else(|| self.config_get("user.name"))
    }

    pub fn default_author(&self) -> String {
        let git_name = || {
            let home = std::env::var_os("HOME").map(std::path::PathBuf::from)?;
            let xdg = std::env::var_os("XDG_CONFIG_HOME")
                .map(std::path::PathBuf::from)
                .unwrap_or_else(|| home.join(".config"));
            [home.join(".gitconfig"), xdg.join("git").join("config")]
                .iter()
                .find_map(|p| fs::read_to_string(p).ok().and_then(|t| git_user_name(&t)))
        };
        std::env::var("NIMT_AUTHOR")
            .ok()
            .filter(|s| !s.is_empty())
            .or_else(|| self.config_get("user.name"))
            .or_else(git_name)
            .unwrap_or_else(|| "unknown".to_string())
    }

    /// Set (or, with `None`, remove) a `.nimt/config` value.
    pub fn config_set(&self, key: &str, value: Option<&str>) -> Result<()> {
        let old = fs::read_to_string(self.config_path()).unwrap_or_default();
        let mut lines: Vec<String> =
            old.lines().filter(|l| l.split_once('=').is_none_or(|(k, _)| k.trim() != key)).map(str::to_string).collect();
        if let Some(v) = value {
            lines.push(format!("{key} = {v}"));
        }
        let mut body = lines.join("\n");
        body.push('\n');
        fs::write(self.config_path(), body)?;
        Ok(())
    }
}

/// `name` under `[user]` in git-config text.
pub fn git_user_name(text: &str) -> Option<String> {
    let mut in_user = false;
    for line in text.lines() {
        // Strip `#` / `;` comments outside quotes.
        let mut quoted = false;
        let end = line
            .char_indices()
            .find(|&(_, c)| {
                if c == '"' {
                    quoted = !quoted;
                }
                !quoted && (c == '#' || c == ';')
            })
            .map_or(line.len(), |(i, _)| i);
        let mut l = line[..end].trim();
        if let Some(sec) = l.strip_prefix('[') {
            let (name, rest) = sec.split_once(']').unwrap_or((sec, ""));
            in_user = name.trim().eq_ignore_ascii_case("user");
            // `[user] name = X` on one line.
            l = rest.trim();
            if !in_user || l.is_empty() {
                continue;
            }
        }
        if in_user {
            if let Some((k, v)) = l.split_once('=') {
                let v = v.trim().trim_matches('"').trim();
                if k.trim().eq_ignore_ascii_case("name") && !v.is_empty() {
                    return Some(v.to_string());
                }
            }
        }
    }
    None
}

#[cfg(test)]
mod git_name_tests {
    use super::git_user_name;

    #[test]
    fn parses_user_name() {
        assert_eq!(git_user_name("[user] name = One Line\n").as_deref(), Some("One Line"));
        assert_eq!(git_user_name("[user]\n\tname = Bo # nick\n").as_deref(), Some("Bo"));
        let t = "[core]\n\tname = no\n[user]\n\temail = a@b\n\tname = Ada Lovelace\n[other]\n\tname = x\n";
        assert_eq!(git_user_name(t).as_deref(), Some("Ada Lovelace"));
        assert_eq!(git_user_name("[user]\nname = \"Q R\"\n").as_deref(), Some("Q R"));
        assert_eq!(git_user_name("[core]\nname = x\n"), None);
    }
}
