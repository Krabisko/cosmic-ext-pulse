//! One-tap actions: the `pulse-run` forced command on each machine. Names are checked here before anything is sent.
use crate::db::Db;
use crate::ssh::exec::{SshError, exec};
use russh::keys::PrivateKey;
use std::sync::Arc;
use std::time::Duration;

#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Action { pub name: String, pub description: String }

#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct ActionResult { pub output: String, pub exit: Option<i32> }

/// `[A-Za-z0-9][A-Za-z0-9._-]*`
pub fn valid_action_name(n: &str) -> bool {
    let mut c = n.chars();
    matches!(c.next(), Some(f) if f.is_ascii_alphanumeric()) && c.all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-'))
}

#[derive(Debug, thiserror::Error, PartialEq, Eq)]
#[error("bad action name")]
pub struct BadName;

pub fn run_command(name: &str) -> Result<String, BadName> {
    if valid_action_name(name) { Ok(format!("run {name}")) } else { Err(BadName) }
}

pub fn show_command(name: &str) -> Result<String, BadName> {
    if valid_action_name(name) { Ok(format!("show {name}")) } else { Err(BadName) }
}

/// One action per line: `name<TAB>description`; names that could not be run are skipped.
pub fn parse_list(text: &str) -> Vec<Action> {
    text.lines().filter_map(|l| {
        let (name, desc) = l.split_once('\t').unwrap_or((l, ""));
        valid_action_name(name.trim()).then(|| Action { name: name.trim().into(), description: desc.trim().into() })
    }).collect()
}

/// The runner ends its output with `pulse-exit=N`; that line is cut off and read as the exit code.
pub fn parse_run(text: &str) -> ActionResult {
    let text = text.trim_end();
    let (body, last) = text.rsplit_once('\n').unwrap_or(("", text));
    match last.strip_prefix("pulse-exit=").and_then(|n| n.parse().ok()) {
        Some(code) => ActionResult { output: body.trim_end().into(), exit: Some(code) },
        None => ActionResult { output: text.into(), exit: None },
    }
}

#[derive(Debug, thiserror::Error)]
pub enum ActionError {
    #[error(transparent)]
    Name(#[from] BadName),
    #[error(transparent)]
    Ssh(#[from] SshError),
}

pub struct Target<'a> { pub db: Arc<Db>, pub host: &'a str, pub port: u16, pub user: &'a str, pub key: &'a PrivateKey }

impl Target<'_> {
    async fn call(&self, cmd: &str, secs: u64) -> Result<String, SshError> {
        let o = exec(self.db.clone(), self.host, self.port, self.user, self.key, cmd, Duration::from_secs(secs)).await?;
        Ok(o.stdout)
    }
    pub async fn list(&self) -> Result<Vec<Action>, ActionError> { Ok(parse_list(&self.call("list", 8).await?)) }
    pub async fn show(&self, name: &str) -> Result<String, ActionError> { Ok(self.call(&show_command(name)?, 8).await?) }
    pub async fn run(&self, name: &str) -> Result<ActionResult, ActionError> { Ok(parse_run(&self.call(&run_command(name)?, 70).await?)) }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn action_names_follow_the_runner_rule() {
        for ok in ["uptime", "docker-logs-web", "a.b_c-1", "0day"] { assert!(valid_action_name(ok), "{ok}"); }
        for bad in ["", ".hidden", "../etc/passwd", "a b", "a;b", "a/b", "-rf", "a\nb", "x$(id)"] { assert!(!valid_action_name(bad), "{bad:?}"); }
    }

    #[test]
    fn list_parses_name_tab_description_and_skips_bad_names() {
        let a = parse_list("uptime\tShow how long this machine has been up\n../x\tevil\ndocker-ps\t\n");
        assert_eq!(a, vec![Action { name: "uptime".into(), description: "Show how long this machine has been up".into() }, Action { name: "docker-ps".into(), description: String::new() }]);
    }

    #[test]
    fn run_output_ends_with_pulse_exit() {
        let r = parse_run("hello\nworld\npulse-exit=3\n");
        assert_eq!((r.output.as_str(), r.exit), ("hello\nworld", Some(3)));
        let r = parse_run("no marker here\n");
        assert_eq!((r.output.as_str(), r.exit), ("no marker here", None));
    }

    #[test]
    fn commands_are_built_only_from_valid_names() {
        assert_eq!(run_command("uptime").unwrap(), "run uptime");
        assert_eq!(show_command("uptime").unwrap(), "show uptime");
        assert!(run_command("a;b").is_err());
        assert!(show_command("../x").is_err());
    }
}
