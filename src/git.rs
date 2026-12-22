use anyhow::{anyhow, Context, Result};
use serde::Serialize;
use std::path::Path;
use std::process::Command;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PushResult {
    pub commit_message: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct GitCommit {
    pub hash: String,
    pub date: String,
    pub subject: String,
}

/// Inspect recent non-merge commits in `repo_dir` for `dotplan from-git`.
/// Skips auto-generated dotplan commits matching `exclude_prefix` (e.g. `"plan:"`).
pub fn recent_commits(
    repo_dir: &Path,
    since: Option<&str>,
    limit: usize,
    exclude_prefix: Option<&str>,
) -> Result<Vec<GitCommit>> {
    run_git(repo_dir, &["rev-parse", "--is-inside-work-tree"]).with_context(|| {
        format!(
            "{} is not inside a git repository",
            repo_dir.display()
        )
    })?;

    let limit_arg = limit.clamp(1, 200).to_string();
    let mut args: Vec<String> = vec![
        "log".to_string(),
        "--no-merges".to_string(),
        "--pretty=format:%h%x1f%cs%x1f%s".to_string(),
        "-n".to_string(),
        limit_arg,
    ];
    if let Some(s) = since.map(str::trim).filter(|s| !s.is_empty()) {
        args.push(format!("--since={s}"));
    }

    let arg_refs: Vec<&str> = args.iter().map(String::as_str).collect();
    let stdout = run_git(repo_dir, &arg_refs)?;
    let skip_pref = exclude_prefix
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_lowercase);

    let mut out = Vec::new();
    for line in stdout.lines() {
        let mut parts = line.split('\x1f');
        let Some(hash) = parts.next() else { continue };
        let Some(date) = parts.next() else { continue };
        let Some(subject) = parts.next() else { continue };
        let subject = subject.trim();
        if subject.is_empty() {
            continue;
        }
        if let Some(pref) = &skip_pref {
            if subject.to_lowercase().starts_with(pref) {
                continue;
            }
        }
        out.push(GitCommit {
            hash: hash.trim().to_string(),
            date: date.trim().to_string(),
            subject: subject.to_string(),
        });
    }
    Ok(out)
}

#[derive(Debug, Clone, Serialize)]
pub struct GitHealth {
    pub in_repo: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub branch: Option<String>,
    pub remote_configured: bool,
    pub plan_dirty: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
}

/// Non-destructively inspect the Git repository containing `plan_path` for `dotplan doctor`.
pub fn inspect_git_repo(plan_path: &Path) -> GitHealth {
    let repo_dir = match plan_path.parent() {
        Some(p) if !p.as_os_str().is_empty() => p,
        _ => Path::new("."),
    };

    if !repo_dir.exists() {
        return GitHealth {
            in_repo: false,
            branch: None,
            remote_configured: false,
            plan_dirty: false,
            detail: Some(format!("parent directory {} does not exist", repo_dir.display())),
        };
    }

    if run_git(repo_dir, &["rev-parse", "--is-inside-work-tree"]).is_err() {
        return GitHealth {
            in_repo: false,
            branch: None,
            remote_configured: false,
            plan_dirty: false,
            detail: Some(format!("{} is not inside a git repository", repo_dir.display())),
        };
    }

    let branch = run_git(repo_dir, &["rev-parse", "--abbrev-ref", "HEAD"])
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty());

    let remote_configured = run_git(repo_dir, &["remote"])
        .ok()
        .is_some_and(|s| !s.trim().is_empty());

    let plan_arg = plan_path.to_string_lossy().into_owned();
    let plan_dirty = run_git(repo_dir, &["status", "--porcelain", "--", &plan_arg])
        .ok()
        .is_some_and(|s| !s.trim().is_empty());

    GitHealth {
        in_repo: true,
        branch,
        remote_configured,
        plan_dirty,
        detail: None,
    }
}

/// Stage `plan_path`, commit with `<commit_prefix> update <date>` (or `custom_message`),
/// and push using the system `git` binary inside the repository containing `plan_path`.
pub fn push_plan(
    plan_path: &Path,
    commit_prefix: &str,
    date: &str,
    custom_message: Option<&str>,
) -> Result<PushResult> {
    if !plan_path.exists() {
        return Err(anyhow!(
            "plan file does not exist at {}",
            plan_path.display()
        ));
    }

    let repo_dir = match plan_path.parent() {
        Some(p) if !p.as_os_str().is_empty() => p,
        _ => Path::new("."),
    };

    // Verify git is available and repo_dir is inside a git repository.
    run_git(repo_dir, &["rev-parse", "--is-inside-work-tree"])
        .with_context(|| format!("{} is not inside a git repository", repo_dir.display()))?;

    let plan_arg = plan_path.to_string_lossy().into_owned();

    // Stage only plan_path.
    run_git(repo_dir, &["add", "--", &plan_arg])?;

    // Check whether plan_path actually has staged changes.
    let diff_status = Command::new("git")
        .current_dir(repo_dir)
        .args(["diff", "--cached", "--quiet", "--", &plan_arg])
        .status()
        .context("failed to execute `git diff --cached`")?;

    match diff_status.code() {
        Some(0) => {
            return Err(anyhow!(
                "no changes to commit in {}",
                plan_path.display()
            ));
        }
        Some(1) => {
            // Changes exist; proceed with commit.
        }
        code => {
            return Err(anyhow!(
                "`git diff --cached` exited unexpectedly with status {:?}",
                code
            ));
        }
    }

    let commit_message = match custom_message {
        Some(msg) if !msg.trim().is_empty() => msg.trim().to_string(),
        _ => {
            let prefix = commit_prefix.trim();
            if prefix.is_empty() {
                format!("update {}", date)
            } else {
                format!("{} update {}", prefix, date)
            }
        }
    };

    run_git(
        repo_dir,
        &["commit", "-m", &commit_message, "--", &plan_arg],
    )?;

    run_git(repo_dir, &["push"])?;

    Ok(PushResult { commit_message })
}

fn run_git(repo_dir: &Path, args: &[&str]) -> Result<String> {
    let output = Command::new("git")
        .current_dir(repo_dir)
        .args(args)
        .output()
        .with_context(|| format!("failed to invoke `git {}`", args.join(" ")))?;

    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
        let stdout = String::from_utf8_lossy(&output.stdout).trim().to_string();
        let detail = if !stderr.is_empty() { stderr } else { stdout };
        return Err(anyhow!(
            "`git {}` failed: {}",
            args.join(" "),
            if detail.is_empty() {
                format!("exit status {}", output.status)
            } else {
                detail
            }
        ));
    }

    Ok(String::from_utf8_lossy(&output.stdout).to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use tempfile::tempdir;

    fn git(dir: &Path, args: &[&str]) {
        let out = Command::new("git")
            .current_dir(dir)
            .args(args)
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "git {:?} failed: {}",
            args,
            String::from_utf8_lossy(&out.stderr)
        );
    }

    #[test]
    fn push_plan_commits_and_pushes_to_bare_remote() {
        let root = tempdir().unwrap();
        let bare = root.path().join("remote.git");
        let work = root.path().join("work");
        fs::create_dir_all(&bare).unwrap();
        fs::create_dir_all(&work).unwrap();

        git(&bare, &["init", "--bare", "-b", "main"]);
        git(&work, &["init", "-b", "main"]);
        git(&work, &["config", "user.email", "test@example.com"]);
        git(&work, &["config", "user.name", "Test User"]);
        git(
            &work,
            &["remote", "add", "origin", bare.to_str().unwrap()],
        );

        let plan_path = work.join("plan.txt");
        fs::write(&plan_path, "Login: test\nUpdated: 2026-12-15\n\nPlan:\n").unwrap();
        git(&work, &["add", "plan.txt"]);
        git(&work, &["commit", "-m", "initial"]);
        git(&work, &["push", "-u", "origin", "main"]);

        // No changes should fail gracefully.
        let err = push_plan(&plan_path, "plan:", "2026-12-15", None).unwrap_err();
        assert!(err.to_string().contains("no changes to commit"));

        // Modify plan.txt and push.
        fs::write(
            &plan_path,
            "Login: test\nUpdated: 2026-12-15\n\nPlan:\n[2026-12-15]\n* Shipped\n",
        )
        .unwrap();
        let res = push_plan(&plan_path, "plan:", "2026-12-15", None).unwrap();
        assert_eq!(res.commit_message, "plan: update 2026-12-15");

        // Verify bare repo received the commit.
        let log = Command::new("git")
            .current_dir(&bare)
            .args(["log", "-1", "--pretty=%s"])
            .output()
            .unwrap();
        assert_eq!(
            String::from_utf8_lossy(&log.stdout).trim(),
            "plan: update 2026-12-15"
        );

        // Verify recent_commits returns non-plan commits and skips `plan:` auto-commits.
        let commits = recent_commits(&work, None, 10, Some("plan:")).unwrap();
        assert_eq!(commits.len(), 1);
        assert_eq!(commits[0].subject, "initial");
    }
}
