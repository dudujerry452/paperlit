use std::collections::HashSet;
use std::ffi::OsString;
use std::fs;
use std::io::ErrorKind;
use std::path::Path;
use std::process::{Command, Stdio};

use anyhow::{bail, Context, Result};
use serde::Deserialize;

const PLACEHOLDERS: [&str; 3] = ["{path}", "{id}", "{title}"];
const RESERVED: &str = "1234/?qjkhlgGopmrsfaRiIcbMUP ";

fn default_open() -> Vec<String> {
    vec!["open".into(), "{path}".into()]
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Commands {
    pub remote_source: Option<String>,
    #[serde(default = "default_open")]
    pub pdf: Vec<String>,
    #[serde(default = "default_open")]
    pub md: Vec<String>,
    #[serde(default)]
    pub custom: Vec<Custom>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Custom {
    pub key: char,
    pub label: String,
    pub args: Vec<String>,
}

impl Default for Commands {
    fn default() -> Self {
        Self {
            remote_source: None,
            pdf: default_open(),
            md: default_open(),
            custom: Vec::new(),
        }
    }
}

impl Commands {
    pub fn load() -> Result<Self> {
        let path = crate::config::config_path()?;
        let p = path.display();
        let text = match fs::read_to_string(&path) {
            Ok(t) => t,
            Err(e) if e.kind() == ErrorKind::NotFound => return Ok(Self::default()),
            Err(e) => return Err(e).with_context(|| format!("read {p}")),
        };
        let cmds: Self = toml::from_str(&text).with_context(|| format!("parse {p}"))?;
        cmds.validate()
            .with_context(|| format!("invalid config {p}"))?;
        Ok(cmds)
    }

    fn validate(&self) -> Result<()> {
        validate_args("pdf", &self.pdf)?;
        validate_args("md", &self.md)?;
        let mut seen = HashSet::new();
        for custom in &self.custom {
            if custom.key.is_control() || RESERVED.contains(custom.key) {
                bail!("{}: reserved custom key '{}'", custom.label, custom.key);
            }
            if !seen.insert(custom.key) {
                bail!("duplicate custom key '{}' ({})", custom.key, custom.label);
            }
            validate_args(&format!("custom '{}'", custom.key), &custom.args)?;
        }
        Ok(())
    }
}

fn validate_args(name: &str, args: &[String]) -> Result<()> {
    let Some(program) = args.first() else {
        bail!("{name} command is empty");
    };
    if program.trim().is_empty() {
        bail!("{name} command has an empty executable");
    }
    if args[1..]
        .iter()
        .any(|s| PLACEHOLDERS.iter().any(|p| s.contains(p) && s != p))
    {
        bail!("{name}: placeholders must be separate arguments");
    }
    if PLACEHOLDERS.iter().any(|p| program.contains(p)) {
        bail!("{name} executable must not contain a placeholder: {program:?}");
    }
    Ok(())
}

pub(super) fn prepare(
    args: &[String],
    path: Option<&Path>,
    id: &str,
    title: &str,
) -> Result<Command> {
    validate_args("command", args)?;
    let mut cmd = Command::new(&args[0]);
    for arg in &args[1..] {
        cmd.arg(match arg.as_str() {
            "{path}" => path.context("select an attachment first")?.as_os_str(),
            "{id}" => id.as_ref(),
            "{title}" => title.as_ref(),
            literal => literal.as_ref(),
        });
    }
    Ok(cmd)
}

pub(super) fn desktop_opener(cmd: &Command) -> bool {
    matches!(
        Path::new(cmd.get_program())
            .file_name()
            .and_then(|p| p.to_str()),
        Some("open" | "xdg-open")
    )
}

// Wait only for the launcher to confirm exec, not the viewer. No shell or
// terminal is involved, and paperlit has no long-lived child to reap.
pub(super) fn detach(cmd: &Command) -> Result<()> {
    let output = Command::new(std::env::current_exe()?)
        .args(["launch", "--"])
        .arg(cmd.get_program())
        .args(cmd.get_args())
        .output()?;
    if !output.status.success() {
        bail!("{}", String::from_utf8_lossy(&output.stderr).trim());
    }
    Ok(())
}

pub(crate) fn launch(program: OsString, args: Vec<OsString>) -> Result<()> {
    rustix::process::setsid()?;
    Command::new(program)
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_and_prepare() {
        let cmds = Commands::default();
        assert_eq!(cmds.pdf, cmds.md);
        assert_eq!(cmds.pdf, ["open", "{path}"]);
        let args = ["open", "{path}", "--id", "{id}", "{title}"];
        let args: Vec<String> = args.iter().map(|s| s.to_string()).collect();
        let cmd = prepare(&args, Some(Path::new("/tmp/a.pdf")), "42", "A Paper").unwrap();
        assert_eq!(cmd.get_program(), "open");
        let got: Vec<_> = cmd.get_args().map(|a| a.to_string_lossy()).collect();
        assert_eq!(got, ["/tmp/a.pdf", "--id", "42", "A Paper"]);
    }

    #[test]
    fn prepare_rejects_bad_commands() {
        assert!(prepare(&[], None, "1", "t").is_err());
        assert!(prepare(
            &["open".into(), "x{path}".into()],
            Some(Path::new("/tmp")),
            "1",
            "t"
        )
        .is_err());
        assert!(prepare(&["{path}".to_string()], Some(Path::new("/a")), "1", "t").is_err());
        let needs_path = vec!["open".to_string(), "{path}".to_string()];
        assert!(prepare(&needs_path, None, "1", "t").is_err());
    }
    fn parse(s: &str) -> Commands {
        toml::from_str(s).unwrap()
    }

    #[test]
    fn config_validation() {
        assert!(parse("md = [\"open\", \"{path}\"]").validate().is_ok());
        let dup = r#"custom = [{ key = "x", label = "View", args = ["open", "{path}"] }, { key = "x", label = "Again", args = ["true"] }]"#;
        assert!(parse(dup).validate().is_err());
        let reserved = r#"custom = [{ key = "q", label = "Quit", args = ["true"] }]"#;
        assert!(parse(reserved).validate().is_err());
        let valid = r#"custom = [{ key = "x", label = "View", args = ["open", "{path}"] }]"#;
        assert!(parse(valid).validate().is_ok());
    }
}
