//! M5 contract tests: skill frontmatter and local-first hard rules.

use std::path::{Path, PathBuf};
use std::process::Command;

const SKILL: &str = include_str!("../.pi/skills/paperlit/SKILL.md");
const AGENTS: &str = include_str!("../AGENTS.md");

fn frontmatter(skill: &str) -> &str {
    assert!(
        skill.starts_with("---\n"),
        "skill must start with frontmatter"
    );
    let end = skill[4..].find("\n---\n").expect("frontmatter end") + 4;
    &skill[4..end]
}

#[test]
fn skill_frontmatter_is_valid() {
    let fm = frontmatter(SKILL);
    assert!(fm.lines().any(|l| l.trim() == "name: paperlit"));
    let description = fm
        .lines()
        .find_map(|l| l.strip_prefix("description:"))
        .expect("description")
        .trim();
    assert!(!description.is_empty());
    assert!(description.chars().count() <= 1024);
    assert!(
        description.contains("本地") || description.to_lowercase().contains("local"),
        "description must state local-first"
    );
}

#[test]
fn skill_encodes_local_first_contract() {
    for needle in [
        "paperlit find",
        "paperlit search",
        "paperlit read",
        "paperlit remote",
        "paperlit grab",
        "group add",
        "未入库",
        "promote",
        "curate",
        "[REMOTE·",
        "[LOCAL·curated]",
        "[LOCAL·promoted]",
        "[LOCAL·note]",
        "source",
        "status",
        "origin",
        "coverage",
        "不要直接调用 `orx discover`",
        "禁止自动 promote",
        "--path",
        "--note",
    ] {
        assert!(
            SKILL.contains(needle),
            "skill is missing contract phrase: {needle}"
        );
    }
    // The skill must not tell the agent to use orx directly.
    assert!(SKILL.contains("远端统一走 `paperlit remote`"));
}

#[test]
fn agents_md_repeats_hard_rules() {
    for needle in [
        "本地",
        "REMOTE",
        "orx discover",
        "promote",
        "origin",
        "coverage",
        "不要修改 `~/papers`",
        "不是入库",
        "分组",
    ] {
        assert!(AGENTS.contains(needle), "AGENTS.md missing {needle}");
    }
}

#[test]
fn bin_wrapper_executes_binary() {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let wrapper = root.join("bin/paperlit");
    assert!(wrapper.is_file());
    let out = Command::new(&wrapper)
        .arg("version")
        .output()
        .expect("run bin/paperlit");
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(String::from_utf8_lossy(&out.stdout).contains("paperlit"));
    assert!(is_executable(&wrapper));
}

#[cfg(unix)]
fn is_executable(path: &Path) -> bool {
    use std::os::unix::fs::PermissionsExt;
    std::fs::metadata(path)
        .map(|m| m.permissions().mode() & 0o111 != 0)
        .unwrap_or(false)
}
