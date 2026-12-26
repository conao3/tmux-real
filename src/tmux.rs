use std::env;
use std::process::{Command, Output};

use anyhow::{bail, ensure, Context, Result};

#[derive(Debug, Clone)]
pub struct TmuxClient {
    socket_path: String,
    server_pid: u32,
}

pub struct Session {
    pub id: String,
    pub name: String,
}

pub struct Window {
    pub id: String,
    pub index: String,
}

pub struct Pane {
    pub id: String,
    pub active: bool,
}

impl TmuxClient {
    pub fn for_current_client() -> Result<Self> {
        let (socket, pid, _) = current_tmux()?;
        Ok(Self::from_socket_path(socket, pid))
    }

    pub fn for_server_context() -> Result<Self> {
        if env::var_os("TMUX").is_some() {
            return Self::for_current_client();
        }
        let output = Command::new("tmux")
            .args(["display-message", "-p", "#{pid} #{socket_path}"])
            .output()
            .context("failed to execute tmux")?;
        if !output.status.success() {
            let stderr = String::from_utf8_lossy(&output.stderr);
            bail!("failed to resolve tmux server: {}", stderr.trim());
        }
        let record = output_text(&output);
        let (pid, socket_path) = record
            .split_once(' ')
            .context("missing tmux server fields")?;
        ensure!(
            !socket_path.is_empty(),
            "tmux returned an empty socket path"
        );
        let pid = pid.parse().context("invalid tmux server PID")?;
        Ok(Self::from_socket_path(socket_path.to_owned(), pid))
    }

    pub fn from_socket_path(socket_path: String, server_pid: u32) -> Self {
        Self {
            socket_path,
            server_pid,
        }
    }

    pub fn socket_path(&self) -> &str {
        &self.socket_path
    }

    pub fn server_pid(&self) -> u32 {
        self.server_pid
    }

    pub fn verify_server(&self) -> Result<()> {
        let actual = self.run_text(["display-message", "-p", "#{pid}"])?;
        ensure!(
            actual.parse::<u32>() == Ok(self.server_pid),
            "tmux server changed; run the command from the current tmux session"
        );
        Ok(())
    }

    pub fn host(&self) -> Result<String> {
        let host = self.run_text(["display-message", "-p", "#{host}"])?;
        ensure!(!host.trim().is_empty(), "tmux returned an empty host name");
        Ok(host)
    }

    pub fn current_session(&self) -> Result<Session> {
        self.verify_server()?;
        let (_, _, session_id) = current_tmux()?;
        let pane_id = env::var("TMUX_PANE")
            .context("TMUX_PANE is not set; run this command inside a tmux pane")?;
        ensure!(is_id(&pane_id, '%'), "invalid TMUX_PANE");
        ensure!(is_id(&session_id, '$'), "no tmux session in this context");
        // The session from TMUX disambiguates windows linked into multiple sessions.
        let panes = self.run_text(["list-panes", "-s", "-t", &session_id, "-F", "#{pane_id}"])?;
        ensure!(
            panes.lines().any(|line| line == pane_id),
            "calling pane is not in its original tmux session"
        );
        let name = self.session_name(&session_id)?;
        Ok(Session {
            id: session_id,
            name,
        })
    }

    pub fn session_name(&self, session_id: &str) -> Result<String> {
        ensure!(is_id(session_id, '$'), "invalid tmux session ID");
        self.target_field(
            &format!("{session_id}:"),
            session_id,
            "#{session_id}\t#{session_name}",
        )
    }

    pub fn show_global_option(&self, name: &str) -> Result<Option<String>> {
        let value = self.run_text(["show-options", "-gqv", name])?;
        Ok((!value.is_empty()).then_some(value))
    }

    /// Reads (name, default) options in one tmux process, using the default for empty values.
    pub fn global_options_or_default<const N: usize>(
        &self,
        options: [(&str, &str); N],
    ) -> Result<[String; N]> {
        // Values may contain newlines, so an unpredictable line marks the end of each one.
        let end = format!("tmux-real-{:032x}", rand::random::<u128>());
        let mut args = Vec::new();
        for (name, _) in options {
            args.extend(["show-options", "-gqv", name, ";"]);
            args.extend(["display-message", "-p", &end, ";"]);
        }
        args.pop();
        let output = self.run_output(&args)?;
        let text = String::from_utf8_lossy(&output.stdout);
        let end = end + "\n";
        let mut values = text.split(&end);
        let mut result = options.map(|(_, default)| default.to_owned());
        for slot in &mut result {
            let value = values.next().context("missing tmux option value")?;
            let value = value.strip_suffix('\n').unwrap_or(value);
            if !value.is_empty() {
                *slot = value.to_owned();
            }
        }
        ensure!(values.eq([""]), "unexpected tmux option output");
        Ok(result)
    }

    pub fn set_global_option_if_empty(&self, name: &str, value: &str) -> Result<()> {
        if self.show_global_option(name)?.is_none() {
            self.run_output(&["set-option", "-gq", name, value])?;
        }
        Ok(())
    }

    pub fn display_message_best_effort(&self, session_id: &str, message: &str) {
        if !is_id(session_id, '$') || self.verify_server().is_err() {
            return;
        }
        let target = format!("{session_id}:");
        // Keep dynamic text literal and separate its ending from command separators.
        let message = format!("{message} ");
        let _ = self.run_output(&["display-message", "-l", "-t", &target, "--", &message]);
    }

    pub fn list_windows(&self, session_id: &str) -> Result<Vec<Window>> {
        ensure!(is_id(session_id, '$'), "invalid tmux session ID");
        let output = self.run_text([
            "list-windows",
            "-t",
            session_id,
            "-F",
            "#{window_id}\t#{window_index}",
        ])?;
        output
            .lines()
            .map(|line| {
                let (id, index) = line
                    .split_once('\t')
                    .context("missing tmux window fields")?;
                ensure!(
                    is_id(id, '@') && is_digits(index),
                    "invalid tmux window record"
                );
                Ok(Window {
                    id: id.to_owned(),
                    index: index.to_owned(),
                })
            })
            .collect()
    }

    pub fn window_name(&self, session_id: &str, window_id: &str) -> Result<String> {
        let target = window_target(session_id, window_id)?;
        self.target_field(&target, window_id, "#{window_id}\t#{window_name}")
    }

    pub fn list_panes(&self, session_id: &str, window_id: &str) -> Result<Vec<Pane>> {
        let target = window_target(session_id, window_id)?;
        let output = self.run_text([
            "list-panes",
            "-t",
            &target,
            "-F",
            "#{pane_id}\t#{pane_active}",
        ])?;
        output
            .lines()
            .map(|line| {
                let (id, active) = line.split_once('\t').context("missing tmux pane fields")?;
                ensure!(
                    is_id(id, '%') && matches!(active, "0" | "1"),
                    "invalid tmux pane record"
                );
                Ok(Pane {
                    id: id.to_owned(),
                    active: active == "1",
                })
            })
            .collect()
    }

    pub fn pane_title(&self, session_id: &str, window_id: &str, pane_id: &str) -> Result<String> {
        let target = pane_target(session_id, window_id, pane_id)?;
        self.target_field(&target, pane_id, "#{pane_id}\t#{pane_title}")
    }

    pub fn capture_pane(&self, session_id: &str, window_id: &str, pane_id: &str) -> Result<String> {
        let target = pane_target(session_id, window_id, pane_id)?;
        // Join wrapped rows so that redaction patterns see text split at the pane edge.
        self.run_text(["capture-pane", "-p", "-J", "-t", &target])
    }

    fn target_field(&self, target: &str, id: &str, format: &str) -> Result<String> {
        let record = self.run_text(["display-message", "-p", "-t", target, format])?;
        let (found, value) = record.split_once('\t').unwrap_or_default();
        ensure!(found == id, "target tmux object no longer exists");
        Ok(value.to_owned())
    }

    fn run_text<const N: usize>(&self, args: [&str; N]) -> Result<String> {
        Ok(output_text(&self.run_output(&args)?))
    }

    fn run_output(&self, args: &[&str]) -> Result<Output> {
        let output = Command::new("tmux")
            .arg("-S")
            .arg(&self.socket_path)
            .args(args)
            .output()
            .context("failed to execute tmux")?;
        if !output.status.success() {
            let stderr = String::from_utf8_lossy(&output.stderr);
            bail!("tmux {} failed: {}", args[0], stderr.trim());
        }
        Ok(output)
    }
}

fn window_target(session_id: &str, window_id: &str) -> Result<String> {
    ensure!(
        is_id(session_id, '$') && is_id(window_id, '@'),
        "invalid tmux window target"
    );
    Ok(format!("{session_id}:{window_id}"))
}

fn pane_target(session_id: &str, window_id: &str, pane_id: &str) -> Result<String> {
    ensure!(is_id(pane_id, '%'), "invalid tmux pane ID");
    Ok(format!(
        "{}.{pane_id}",
        window_target(session_id, window_id)?
    ))
}

fn output_text(output: &Output) -> String {
    let text = String::from_utf8_lossy(&output.stdout);
    text.strip_suffix('\n').unwrap_or(&text).to_owned()
}

fn is_digits(value: &str) -> bool {
    !value.is_empty() && value.bytes().all(|byte| byte.is_ascii_digit())
}

fn is_id(value: &str, prefix: char) -> bool {
    value.strip_prefix(prefix).is_some_and(is_digits)
}

fn current_tmux() -> Result<(String, u32, String)> {
    let raw = env::var("TMUX").context("TMUX is not set; run this command inside tmux")?;
    parse_tmux_env(&raw).context("invalid TMUX environment")
}

fn parse_tmux_env(raw: &str) -> Option<(String, u32, String)> {
    let mut fields = raw.rsplitn(3, ',');
    let session = fields.next()?;
    let pid = fields.next()?.parse().ok()?;
    let socket = fields.next()?;
    if socket.is_empty() || pid == 0 || !(is_digits(session) || session == "-1") {
        return None;
    }
    Some((socket.to_owned(), pid, "$".to_owned() + session))
}

#[cfg(test)]
mod tests {
    use super::parse_tmux_env;

    #[test]
    fn parses_socket_paths_with_commas() {
        assert_eq!(
            parse_tmux_env("/tmp/socket, with spaces,42,7"),
            Some(("/tmp/socket, with spaces".to_owned(), 42, "$7".to_owned()))
        );
        assert_eq!(parse_tmux_env("/tmp/socket,42"), None);
        assert_eq!(parse_tmux_env("/tmp/socket,0,7"), None);
    }
}
