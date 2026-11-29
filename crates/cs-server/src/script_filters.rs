//! Glob rules that hide files from the script browser.
//!
//! Rules are stored once in the primary database and applied to every
//! workspace, so the console shows the same files everywhere. They only affect
//! the listing: reading, saving and executing a hidden path still work, so
//! existing jobs keep running.
//!
//! Matching is case-insensitive and follows the familiar git-ignore shape:
//!
//! - `*` matches any run of characters inside one path segment;
//! - `?` matches one character inside one path segment;
//! - `**` matches across path segments;
//! - a pattern without `/` matches a single file or directory name at any
//!   depth, so `*.pyc` or `__pycache__` cover the whole tree;
//! - a pattern with `/` matches the relative path, and unless it starts with
//!   `/` it may match at any depth as well.

use std::collections::HashMap;
use std::collections::HashSet;

use cs_core::api::{ScriptListResponse, MAX_SCRIPT_HIDE_PATTERNS, MAX_SCRIPT_HIDE_PATTERN_CHARS};
use cs_core::{CsError, CsResult};

/// Rules applied on a fresh installation before an administrator saves their own.
///
/// Kept deliberately conservative: only cache and build artefacts that never
/// belong in a script list, so nothing a user may want to edit disappears.
pub const DEFAULT_HIDE_PATTERNS: &[&str] = &[
    "__pycache__",
    "*.pyc",
    "*.pyo",
    "node_modules",
    "*.tmp",
    "*.swp",
    "*.bak",
    "*~",
];

/// The default rules as owned strings, in display order.
pub fn default_hide_patterns() -> Vec<String> {
    DEFAULT_HIDE_PATTERNS
        .iter()
        .map(|pattern| (*pattern).to_owned())
        .collect()
}

/// Validate, normalise and de-duplicate user supplied patterns.
pub fn validate(patterns: &[String]) -> CsResult<Vec<String>> {
    if patterns.len() > MAX_SCRIPT_HIDE_PATTERNS {
        return Err(CsError::validation(format!(
            "隐藏规则不能超过 {MAX_SCRIPT_HIDE_PATTERNS} 条"
        )));
    }
    let mut seen = HashSet::new();
    let mut accepted = Vec::with_capacity(patterns.len());
    for pattern in patterns {
        // Accept Windows style separators because they are easy to type by mistake.
        let normalised = pattern.trim().replace('\\', "/");
        if normalised.is_empty() {
            return Err(CsError::validation("隐藏规则不能为空"));
        }
        if normalised.chars().count() > MAX_SCRIPT_HIDE_PATTERN_CHARS {
            return Err(CsError::validation(format!(
                "单条隐藏规则不能超过 {MAX_SCRIPT_HIDE_PATTERN_CHARS} 个字符"
            )));
        }
        if normalised.chars().any(char::is_control) {
            return Err(CsError::validation("隐藏规则不能包含控制字符"));
        }
        if normalised.trim_matches('/').is_empty() {
            return Err(CsError::validation("隐藏规则不能只包含 /"));
        }
        if seen.insert(normalised.clone()) {
            accepted.push(normalised);
        }
    }
    Ok(accepted)
}

/// A compiled rule set.
#[derive(Debug, Default, Clone)]
pub struct HideRules {
    rules: Vec<Rule>,
}

#[derive(Debug, Clone)]
enum Rule {
    /// Matches one path component anywhere in the tree.
    Name(Vec<char>),
    /// Matches the relative path, anchored to the root or free to start anywhere.
    Path { pattern: Vec<char>, anchored: bool },
}

impl HideRules {
    /// Compile validated patterns; invalid input is ignored instead of failing
    /// the listing, so a bad stored rule can never break the console.
    pub fn parse(patterns: &[String]) -> Self {
        let rules = patterns
            .iter()
            .filter_map(|pattern| {
                let mut text = pattern.trim().replace('\\', "/");
                while text.ends_with('/') {
                    text.pop();
                }
                if text.is_empty() {
                    return None;
                }
                if text.contains('/') {
                    let anchored = text.starts_with('/');
                    let pattern = text
                        .trim_start_matches('/')
                        .to_lowercase()
                        .chars()
                        .collect::<Vec<_>>();
                    if pattern.is_empty() {
                        return None;
                    }
                    Some(Rule::Path { pattern, anchored })
                } else {
                    Some(Rule::Name(text.to_lowercase().chars().collect()))
                }
            })
            .collect();
        Self { rules }
    }

    pub fn is_empty(&self) -> bool {
        self.rules.is_empty()
    }

    /// Whether this exact file or directory path is hidden.
    pub fn is_hidden(&self, path: &str) -> bool {
        self.matches(path)
    }

    /// Drop hidden directories and files, returning how many files were hidden.
    pub fn apply(&self, listing: &mut ScriptListResponse) -> i64 {
        if self.is_empty() {
            return 0;
        }
        let hidden_directories: Vec<String> = listing
            .directories
            .iter()
            .filter(|directory| self.is_hidden(directory))
            .cloned()
            .collect();
        listing
            .directories
            .retain(|directory| !hidden_directories.contains(directory));
        let mut hidden = 0;
        listing.items.retain(|item| {
            let hide = self.is_hidden(&item.name)
                || hidden_directories.iter().any(|directory| {
                    item.name
                        .strip_prefix(directory.as_str())
                        .is_some_and(|rest| rest.starts_with('/'))
                });
            if hide {
                hidden += 1;
            }
            !hide
        });
        listing
            .items
            .sort_by_cached_key(|script| script.name.to_lowercase());
        hidden
    }

    fn matches(&self, path: &str) -> bool {
        if self.rules.is_empty() {
            return false;
        }
        let path = path.to_lowercase();
        let path: Vec<char> = path.chars().collect();
        self.rules.iter().any(|rule| match rule {
            Rule::Name(pattern) => split_components(&path)
                .iter()
                .any(|component| glob_match(pattern, component)),
            Rule::Path {
                pattern,
                anchored: true,
            } => glob_match(pattern, &path),
            Rule::Path {
                pattern,
                anchored: false,
            } => {
                // Try the full path and every suffix that starts after a separator.
                let mut starts = vec![0];
                for (index, character) in path.iter().enumerate() {
                    if *character == '/' {
                        starts.push(index + 1);
                    }
                }
                starts
                    .into_iter()
                    .any(|start| glob_match(pattern, &path[start..]))
            }
        })
    }
}

fn split_components(path: &[char]) -> Vec<&[char]> {
    let mut components = Vec::new();
    let mut start = 0;
    for (index, character) in path.iter().enumerate() {
        if *character == '/' {
            components.push(&path[start..index]);
            start = index + 1;
        }
    }
    components.push(&path[start..]);
    components
}

/// Case-insensitive glob matching where `*`/`?` stay inside one segment.
fn glob_match(pattern: &[char], text: &[char]) -> bool {
    fn walk(
        pattern: &[char],
        text: &[char],
        pi: usize,
        ti: usize,
        memo: &mut HashMap<(usize, usize), bool>,
    ) -> bool {
        if let Some(hit) = memo.get(&(pi, ti)) {
            return *hit;
        }
        let result = if pi == pattern.len() {
            ti == text.len()
        } else if pattern[pi] == '*' && pattern.get(pi + 1) == Some(&'*') {
            // `**` spans separators and may match nothing at all, even when it
            // is followed by `/`.
            let after = pi + 2;
            let mut matched = walk(pattern, text, after, ti, memo);
            if pattern.get(after) == Some(&'/') {
                matched = matched || walk(pattern, text, after + 1, ti, memo);
            }
            matched || (ti < text.len() && walk(pattern, text, pi, ti + 1, memo))
        } else if pattern[pi] == '*' {
            walk(pattern, text, pi + 1, ti, memo)
                || (ti < text.len() && text[ti] != '/' && walk(pattern, text, pi, ti + 1, memo))
        } else if pattern[pi] == '?' {
            ti < text.len() && text[ti] != '/' && walk(pattern, text, pi + 1, ti + 1, memo)
        } else {
            ti < text.len() && text[ti] == pattern[pi] && walk(pattern, text, pi + 1, ti + 1, memo)
        };
        memo.insert((pi, ti), result);
        result
    }

    walk(pattern, text, 0, 0, &mut HashMap::new())
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::Utc;
    use cs_core::api::ScriptSummary;

    fn compile(patterns: &[&str]) -> HideRules {
        HideRules::parse(
            &patterns
                .iter()
                .map(|pattern| (*pattern).to_owned())
                .collect::<Vec<_>>(),
        )
    }

    #[test]
    fn validates_and_normalises_patterns() {
        let saved = validate(&[
            "  __pycache__ ".into(),
            "__pycache__".into(),
            "macos\\*.log".into(),
        ])
        .unwrap();
        assert_eq!(saved, ["__pycache__", "macos/*.log"]);
        for bad in ["", "   ", "/", "//", "bad\nname"] {
            assert!(validate(&[bad.into()]).is_err(), "{bad:?} must be rejected");
        }
        assert!(validate(&vec!["a".into(); MAX_SCRIPT_HIDE_PATTERNS + 1]).is_err());
        assert!(validate(&["x".repeat(MAX_SCRIPT_HIDE_PATTERN_CHARS + 1)]).is_err());
    }

    #[test]
    fn shipped_defaults_are_valid_and_conservative() {
        let defaults = default_hide_patterns();
        assert_eq!(validate(&defaults).unwrap(), defaults);
        let rules = HideRules::parse(&defaults);
        for path in [
            "macos/__pycache__/test.cpython-310.pyc",
            "build/app.pyc",
            "web/node_modules/vue/index.js",
            "deploy.sh.tmp",
            ".deploy.sh.swp",
            "deploy.sh.bak",
            "deploy.sh~",
        ] {
            assert!(rules.is_hidden(path), "{path} should be hidden by default");
        }
        for path in ["deploy.sh", "macos/run.sh", "README.md", "tools/build.py"] {
            assert!(!rules.is_hidden(path), "{path} must stay visible");
        }
    }

    #[test]
    fn basename_rules_match_files_and_directories_at_any_depth() {
        let rules = compile(&["*.pyc", "__pycache__"]);
        for path in [
            "test.pyc",
            "macos/__pycache__/test.cpython-310.pyc",
            "a/b/c/__pycache__",
            "UPPER.PYC",
        ] {
            assert!(rules.is_hidden(path), "{path} should be hidden");
        }
        for path in ["deploy.sh", "macos/run.sh", "pyc"] {
            assert!(!rules.is_hidden(path), "{path} should stay visible");
        }
    }

    #[test]
    fn path_rules_follow_git_ignore_shape() {
        let rules = compile(&["macos/*.log", "/tmp", "build/**", "logs/**/debug.txt"]);
        assert!(rules.is_hidden("macos/run.log"));
        assert!(!rules.is_hidden("macos/nested/run.log"));
        assert!(!rules.is_hidden("windows/run.log"));
        assert!(rules.is_hidden("tmp"));
        assert!(!rules.is_hidden("nested/tmp"));
        assert!(rules.is_hidden("build/out.bin"));
        assert!(rules.is_hidden("logs/a/b/debug.txt"));
        // `**/` may match zero directories, like gitignore.
        assert!(rules.is_hidden("logs/debug.txt"));
        assert!(!rules.is_hidden("logs/debug.log"));

        // Unanchored path rules also match deeper occurrences.
        let nested = compile(&["macos/*.log"]);
        assert!(nested.is_hidden("deep/macos/run.log"));
    }

    #[test]
    fn apply_drops_hidden_files_and_directories() {
        let mut listing = ScriptListResponse {
            dir: "/scripts".into(),
            items: ["keep.sh", "macos/__pycache__/test.pyc", "macos/run.sh"]
                .into_iter()
                .map(|name| ScriptSummary {
                    name: name.into(),
                    size: 1,
                    modified_at: Utc::now(),
                })
                .collect(),
            directories: ["macos", "macos/__pycache__", "empty"]
                .into_iter()
                .map(String::from)
                .collect(),
            release_enabled: true,
            version_source: None,
            released_version: None,
            released_scripts: Vec::new(),
            released_files: Vec::new(),
            hidden_count: 0,
        };
        let hidden = compile(&["__pycache__"]).apply(&mut listing);
        assert_eq!(hidden, 1);
        assert_eq!(
            listing.directories,
            vec!["macos".to_owned(), "empty".to_owned()]
        );
        assert_eq!(
            listing
                .items
                .iter()
                .map(|item| item.name.as_str())
                .collect::<Vec<_>>(),
            vec!["keep.sh", "macos/run.sh"]
        );
        assert_eq!(compile(&[]).apply(&mut listing), 0);
    }
}
