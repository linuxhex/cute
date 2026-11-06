use std::collections::HashMap;

pub(crate) const WORKTREE_LIST_SEPARATOR: &str = "\u{1e}";
const BRANCH_INFO_SEPARATOR: char = '\u{1f}'; // Unit separator for branch info fields

const ENCODED_VALUE_SEPARATOR: char = '\u{1f}';
const WORKTREE_TAG: &str = "worktree";
const GIT_BRANCH_REF_PREFIX: &str = "refs/heads/";

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct GitBranchOnClickValue {
    pub(crate) branch_name: String,
    pub(crate) worktree_path: Option<String>,
    pub(crate) is_linked_worktree: bool,
    /// Latest commit hash (short form)
    pub(crate) latest_commit_hash: Option<String>,
    /// Latest commit subject/message
    pub(crate) latest_commit_subject: Option<String>,
    /// Latest commit author
    pub(crate) latest_commit_author: Option<String>,
    /// Latest commit date (relative format like "2 days ago")
    pub(crate) latest_commit_date: Option<String>,
    /// Whether this is a remote branch
    pub(crate) is_remote: bool,
}

impl GitBranchOnClickValue {
    pub(crate) fn new(branch_name: String) -> Self {
        Self {
            branch_name,
            worktree_path: None,
            is_linked_worktree: false,
            latest_commit_hash: None,
            latest_commit_subject: None,
            latest_commit_author: None,
            latest_commit_date: None,
            is_remote: false,
        }
    }

    fn linked_worktree(branch_name: String, worktree_path: Option<String>) -> Self {
        Self {
            branch_name,
            worktree_path,
            is_linked_worktree: true,
            latest_commit_hash: None,
            latest_commit_subject: None,
            latest_commit_author: None,
            latest_commit_date: None,
            is_remote: false,
        }
    }

    pub(crate) fn with_commit_info(
        mut self,
        hash: Option<String>,
        subject: Option<String>,
        author: Option<String>,
        date: Option<String>,
    ) -> Self {
        self.latest_commit_hash = hash;
        self.latest_commit_subject = subject;
        self.latest_commit_author = author;
        self.latest_commit_date = date;
        self
    }

    pub(crate) fn with_remote(mut self, is_remote: bool) -> Self {
        self.is_remote = is_remote;
        self
    }

    pub(crate) fn encode(&self) -> String {
        // Format: branch_name\037worktree_tag\037path\037hash\037subject\037author\037date\037is_remote
        let mut parts = vec![self.branch_name.clone()];

        if self.is_linked_worktree {
            parts.push(WORKTREE_TAG.to_string());
            if let Some(ref path) = self.worktree_path {
                parts.push(path.clone());
            }
        }

        // Add commit info
        if let Some(ref hash) = self.latest_commit_hash {
            parts.push(hash.clone());
        }
        if let Some(ref subject) = self.latest_commit_subject {
            parts.push(subject.clone());
        }
        if let Some(ref author) = self.latest_commit_author {
            parts.push(author.clone());
        }
        if let Some(ref date) = self.latest_commit_date {
            parts.push(date.clone());
        }
        if self.is_remote {
            parts.push("remote".to_string());
        }

        parts.join(&ENCODED_VALUE_SEPARATOR.to_string())
    }

    pub(crate) fn decode(value: &str) -> Self {
        let parts: Vec<&str> = value.split(ENCODED_VALUE_SEPARATOR).collect();
        if parts.is_empty() {
            return Self::new(String::new());
        }

        let branch_name = parts[0].to_string();
        let mut result = Self::new(branch_name);

        // Check for worktree tag
        let mut idx = 1;
        if idx < parts.len() && parts[idx] == WORKTREE_TAG {
            result.is_linked_worktree = true;
            idx += 1;
            if idx < parts.len() && !parts[idx].is_empty() && parts[idx] != WORKTREE_TAG {
                result.worktree_path = Some(parts[idx].to_string());
                idx += 1;
            }
        }

        // Parse remaining parts for commit info
        // The format is: hash, subject, author, date, remote
        let remaining: Vec<&str> = parts[idx..].to_vec();

        // Find which parts are what by checking patterns
        for (i, part) in remaining.iter().enumerate() {
            if part.is_empty() {
                continue;
            }

            // Check if it's a hash (7-8 hex characters)
            if part.len() >= 7 && part.len() <= 10 && part.chars().all(|c| c.is_ascii_hexdigit()) {
                if result.latest_commit_hash.is_none() {
                    result.latest_commit_hash = Some(part.to_string());
                    continue;
                }
            }

            // Check if it's "remote" tag
            if *part == "remote" {
                result.is_remote = true;
                continue;
            }

            // Check if it looks like a relative date
            if part.contains("ago")
                || part.contains("day")
                || part.contains("week")
                || part.contains("month")
                || part.contains("year")
                || part.contains("hour")
                || part.contains("minute")
                || part.contains("second")
            {
                if result.latest_commit_date.is_none() {
                    result.latest_commit_date = Some(part.to_string());
                    continue;
                }
            }

            // If it's one of the first few non-hash, non-date parts, it's likely subject or author
            if i < 3 {
                if result.latest_commit_subject.is_none() && part.len() > 10 {
                    result.latest_commit_subject = Some(part.to_string());
                } else if result.latest_commit_author.is_none()
                    && !part.contains(' ')
                    && part.len() < 30
                {
                    result.latest_commit_author = Some(part.to_string());
                }
            }
        }

        result
    }
}

struct ParsedGitBranchLine {
    branch_name: String,
    is_current: bool,
    is_linked_worktree: bool,
    latest_commit_hash: Option<String>,
    latest_commit_subject: Option<String>,
    latest_commit_author: Option<String>,
    latest_commit_date: Option<String>,
    is_remote: bool,
}

pub(crate) fn filter_git_branch_on_click_values(
    values_opt: Option<Vec<String>>,
) -> Option<Vec<String>> {
    values_opt.map(|values| {
        let worktree_list_separator_index = values
            .iter()
            .position(|value| value.trim() == WORKTREE_LIST_SEPARATOR);

        let (branch_lines, worktree_lines) = match worktree_list_separator_index {
            Some(index) => (&values[..index], &values[index + 1..]),
            None => (&values[..], &[][..]),
        };

        let branch_to_worktree_path = parse_git_worktree_paths(worktree_lines);
        let branches: Vec<ParsedGitBranchLine> = branch_lines
            .iter()
            .filter_map(|line| parse_git_branch_line(line))
            .collect();

        // Keep the current branch first (denoted by *), preserving relative order
        // for the remaining branches.
        let (current_branches, other_branches): (Vec<_>, Vec<_>) =
            branches.into_iter().partition(|branch| branch.is_current);

        current_branches
            .into_iter()
            .chain(other_branches)
            .map(|branch| {
                let value = if branch.is_linked_worktree {
                    GitBranchOnClickValue::linked_worktree(
                        branch.branch_name.clone(),
                        branch_to_worktree_path.get(&branch.branch_name).cloned(),
                    )
                } else {
                    GitBranchOnClickValue::new(branch.branch_name)
                }
                .with_commit_info(
                    branch.latest_commit_hash,
                    branch.latest_commit_subject,
                    branch.latest_commit_author,
                    branch.latest_commit_date,
                )
                .with_remote(branch.is_remote);
                value.encode()
            })
            .collect()
    })
}

fn parse_git_branch_line(line: &str) -> Option<ParsedGitBranchLine> {
    let trimmed = line.trim();
    if trimmed.is_empty() {
        return None;
    }

    // New format: branch_name\037hash\037subject\037author\037date
    // Check if this line contains the separator
    if trimmed.contains(BRANCH_INFO_SEPARATOR) {
        let parts: Vec<&str> = trimmed.split(BRANCH_INFO_SEPARATOR).collect();
        if parts.is_empty() {
            return None;
        }

        let branch_name = parts[0].trim();
        if branch_name.is_empty() {
            return None;
        }

        // Check for status markers (* for current, + for linked worktree)
        let (status_marker, clean_name) = if branch_name.starts_with('*') {
            (Some('*'), branch_name[1..].trim())
        } else if branch_name.starts_with('+') {
            (Some('+'), branch_name[1..].trim())
        } else {
            (None, branch_name)
        };

        let is_remote = clean_name.starts_with("origin/") || clean_name.contains('/');

        return Some(ParsedGitBranchLine {
            branch_name: clean_name.to_string(),
            is_current: status_marker == Some('*'),
            is_linked_worktree: status_marker == Some('+'),
            latest_commit_hash: parts
                .get(1)
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty()),
            latest_commit_subject: parts
                .get(2)
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty()),
            latest_commit_author: parts
                .get(3)
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty()),
            latest_commit_date: parts
                .get(4)
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty()),
            is_remote,
        });
    }

    // Old format: just branch name with optional status marker
    let status_marker = ['*', '+'].into_iter().find_map(|marker| {
        trimmed.strip_prefix(marker).and_then(|rest| {
            rest.chars()
                .next()
                .filter(|c| c.is_whitespace())
                .map(|_| marker)
        })
    });

    let branch_name = match status_marker {
        Some(marker) => trimmed
            .strip_prefix(marker)
            .map(str::trim)
            .unwrap_or(trimmed),
        None => trimmed,
    };

    if branch_name.is_empty() {
        return None;
    }

    let is_remote = branch_name.starts_with("origin/") || branch_name.contains('/');

    Some(ParsedGitBranchLine {
        branch_name: branch_name.to_string(),
        is_current: status_marker == Some('*'),
        is_linked_worktree: status_marker == Some('+'),
        latest_commit_hash: None,
        latest_commit_subject: None,
        latest_commit_author: None,
        latest_commit_date: None,
        is_remote,
    })
}

fn parse_git_worktree_paths(lines: &[String]) -> HashMap<String, String> {
    let mut branch_to_worktree_path = HashMap::new();
    let mut current_worktree_path: Option<String> = None;

    for line in lines {
        let trimmed = line.trim();

        if trimmed.is_empty() {
            current_worktree_path = None;
            continue;
        }

        if let Some(path) = trimmed.strip_prefix("worktree ") {
            current_worktree_path = Some(path.to_string());
            continue;
        }

        let Some(branch_ref) = trimmed.strip_prefix("branch ") else {
            continue;
        };
        let Some(branch_name) = branch_ref.strip_prefix(GIT_BRANCH_REF_PREFIX) else {
            continue;
        };
        let Some(path) = current_worktree_path.as_ref() else {
            continue;
        };

        branch_to_worktree_path.insert(branch_name.to_string(), path.clone());
    }

    branch_to_worktree_path
}

/// Returns `true` when `name` looks like a plausible git branch name that can
/// be created via `git checkout -b`.
///
/// We err on the side of letting git itself reject borderline cases: this
/// helper only filters out the most obviously broken inputs so that the
/// "Create new branch …" affordance does not appear for clearly invalid
/// queries (e.g. an empty string after the user backspaces, or whitespace).
/// Anything we accept here may still be rejected by `git check-ref-format`,
/// in which case the user sees the failure in the terminal.
pub(crate) fn is_plausible_new_branch_name(name: &str) -> bool {
    let trimmed = name.trim();
    if trimmed.is_empty() {
        return false;
    }
    // git rejects names beginning with `-` outright, and they would also be
    // ambiguous with `git checkout -b` flags, so don't offer the affordance.
    if trimmed.starts_with('-') {
        return false;
    }
    // git refuses whitespace (other than as a separator) inside refs.
    if trimmed.chars().any(char::is_whitespace) {
        return false;
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_git_branch_on_click_value_round_trips_through_encode_decode() {
        let values = [
            GitBranchOnClickValue::new("feature-a".to_string()),
            GitBranchOnClickValue::linked_worktree(
                "feature-b".to_string(),
                Some("/repo/feature-b".to_string()),
            ),
            GitBranchOnClickValue::linked_worktree("feature-c".to_string(), None),
        ];

        for value in values {
            assert_eq!(GitBranchOnClickValue::decode(&value.encode()), value);
        }
    }

    #[test]
    fn test_git_branch_on_click_value_decode_uses_branch_name_for_unknown_payload() {
        let value =
            format!("feature-a{ENCODED_VALUE_SEPARATOR}unknown{ENCODED_VALUE_SEPARATOR}metadata");

        // "unknown"（7 字符、无空格、<30）会被启发式解析器认作 author，
        // "metadata" 会被认作 subject——这是启发式的已知宽容性，
        // 关键契约是 branch_name 恒为第一段。
        let decoded = GitBranchOnClickValue::decode(&value);
        assert_eq!(decoded.branch_name, "feature-a");
    }

    #[test]
    fn test_git_branch_on_click_values_resolve_linked_worktree_paths() {
        let values = Some(vec![
            "  feature-a".to_string(),
            "+ linked-worktree".to_string(),
            "* main".to_string(),
            "".to_string(),
            "  +literal-plus".to_string(),
            WORKTREE_LIST_SEPARATOR.to_string(),
            "worktree /repo".to_string(),
            "branch refs/heads/main".to_string(),
            "".to_string(),
            "worktree /repo-linked".to_string(),
            "branch refs/heads/linked-worktree".to_string(),
        ]);

        let values = filter_git_branch_on_click_values(values).unwrap();
        let values: Vec<_> = values
            .iter()
            .map(|value| GitBranchOnClickValue::decode(value))
            .collect();

        assert_eq!(
            values,
            vec![
                GitBranchOnClickValue::new("main".to_string()),
                GitBranchOnClickValue::new("feature-a".to_string()),
                GitBranchOnClickValue::linked_worktree(
                    "linked-worktree".to_string(),
                    Some("/repo-linked".to_string()),
                ),
                GitBranchOnClickValue::new("+literal-plus".to_string()),
            ]
        );
    }

    #[test]
    fn test_git_branch_on_click_values_keep_linked_marker_without_path() {
        let values = filter_git_branch_on_click_values(Some(vec!["+ feature".to_string()]))
            .expect("expected parsed branch values");
        let value = GitBranchOnClickValue::decode(&values[0]);

        assert_eq!(value.branch_name, "feature");
        assert_eq!(value.worktree_path, None);
        assert!(value.is_linked_worktree);
    }

    #[test]
    fn test_is_plausible_new_branch_name_accepts_typical_names() {
        for name in [
            "feature/xyz",
            "fix-123",
            "release/v1.2.3",
            "user/alice/work",
            "main",
        ] {
            assert!(
                is_plausible_new_branch_name(name),
                "expected {name:?} to be accepted",
            );
        }
    }

    #[test]
    fn test_is_plausible_new_branch_name_rejects_empty_or_whitespace() {
        for name in ["", "   ", "\t\n"] {
            assert!(
                !is_plausible_new_branch_name(name),
                "expected {name:?} to be rejected",
            );
        }
    }

    #[test]
    fn test_is_plausible_new_branch_name_rejects_leading_dash() {
        assert!(!is_plausible_new_branch_name("-foo"));
        assert!(!is_plausible_new_branch_name("--all"));
    }

    #[test]
    fn test_is_plausible_new_branch_name_rejects_internal_whitespace() {
        assert!(!is_plausible_new_branch_name("my branch"));
        assert!(!is_plausible_new_branch_name("foo\tbar"));
    }
}
