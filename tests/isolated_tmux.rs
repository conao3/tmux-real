#![cfg(unix)]

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Output};
use std::thread;
use std::time::{Duration, Instant};

use tempfile::{Builder, TempDir};

struct Fixture {
    root: TempDir,
    socket_name: String,
    socket_path: String,
    server_pid: String,
    session_id: String,
    pane_id: String,
}

impl Fixture {
    fn new() -> Self {
        let root = Builder::new()
            .prefix("tmux-real, ")
            .tempdir_in("/tmp")
            .unwrap();
        let suffix = root
            .path()
            .file_name()
            .unwrap()
            .to_str()
            .unwrap()
            .split(' ')
            .next_back()
            .unwrap();
        let mut fixture = Self {
            socket_name: format!("test-{suffix}"),
            root,
            socket_path: String::new(),
            server_pid: String::new(),
            session_id: String::new(),
            pane_id: String::new(),
        };
        let pane_context = fixture.root.path().join("pane-context");
        let pane_context_env = format!("PANE_CONTEXT={}", pane_context.display());
        fixture.tmux(&[
            "new-session",
            "-e",
            &pane_context_env,
            "-d",
            "-s",
            "target # synthetic123",
            "-n",
            "window [test]  ",
            "printf '%s\\n%s\\n' \"$TMUX\" \"$TMUX_PANE\" > \"$PANE_CONTEXT\"; printf 'target marker synthetic456\\n'; exec sleep 60",
        ]);
        let record = fixture.tmux(&[
            "display-message",
            "-p",
            "#{socket_path}\t#{pid}\t#{session_id}\t#{pane_id}",
        ]);
        let parts: Vec<_> = record.trim_end_matches('\n').split('\t').collect();
        fixture.socket_path = parts[0].to_owned();
        fixture.server_pid = parts[1].to_owned();
        fixture.session_id = parts[2].to_owned();
        fixture.pane_id = parts[3].to_owned();
        wait_for(|| {
            fs::read_to_string(&pane_context).is_ok_and(|value| value.lines().count() == 2)
        });
        assert_eq!(
            fs::read_to_string(pane_context).unwrap(),
            format!(
                "{},{},{}\n{}\n",
                fixture.socket_path,
                fixture.server_pid,
                fixture.session_id.strip_prefix('$').unwrap(),
                fixture.pane_id
            )
        );
        let gh = fixture.root.path().join("fake gh");
        fs::write(
            &gh,
            r#"#!/bin/sh
set -eu
case "$1:$2" in
    auth:status) printf 'auth\n' >> "$FIXTURE/calls" ;;
    gist:create)
        [ "$#" -eq 6 ] && [ "$3" = -d ] && [ "$5" = -- ]
        printf 'create\n' >> "$FIXTURE/calls"
        cp "$6" "$FIXTURE/capture"
        printf '%s\n' "$6" > "$FIXTURE/capture-path"
        printf '%s\n' "$4" > "$FIXTURE/description"
        if [ -e "$FIXTURE/fail" ]; then
            printf 'fake create failed\n' >&2
            exit 1
        fi
        printf 'https://example.invalid/synthetic-gist\n'
        ;;
    *) exit 99 ;;
esac
"#,
        )
        .unwrap();
        fs::set_permissions(&gh, fs::Permissions::from_mode(0o700)).unwrap();
        fixture.set_option("@tmux-real-gh-path", gh.to_str().unwrap());
        fixture
    }

    fn base_tmux(&self) -> Command {
        let mut command = Command::new("tmux");
        command
            .env_remove("TMUX")
            .env_remove("TMUX_PANE")
            .env("TMUX_TMPDIR", self.root.path())
            .env("SHELL", "/bin/sh")
            .args(["-L", &self.socket_name, "-f", "/dev/null"]);
        command
    }

    fn tmux(&self, args: &[&str]) -> String {
        success(self.base_tmux().args(args).output().unwrap())
    }

    fn set_option(&self, name: &str, value: &str) {
        self.tmux(&["set-option", "-g", name, value]);
    }

    fn state_home(&self) -> PathBuf {
        self.root.path().join("state")
    }

    fn context(&self, command: &mut Command) {
        let session_index = self.session_id.strip_prefix('$').unwrap();
        command
            .env_remove("TMUX")
            .env_remove("TMUX_PANE")
            .env("TMUX_TMPDIR", self.root.path())
            .env(
                "TMUX",
                format!("{},{},{session_index}", self.socket_path, self.server_pid),
            )
            .env("TMUX_PANE", &self.pane_id)
            .env("XDG_STATE_HOME", self.state_home())
            .env("TMPDIR", self.root.path())
            .env("HOSTNAME", "synthetic789.test")
            .env("FIXTURE", self.root.path());
    }

    fn cli(&self, args: &[&str]) -> Command {
        let mut command = Command::new(env!("CARGO_BIN_EXE_tmux-real"));
        self.context(&mut command);
        command.args(args);
        command
    }

    fn run(&self, args: &[&str]) -> String {
        success(self.cli(args).output().unwrap())
    }

    fn fails(&self, args: &[&str], message: &str) {
        let output = self.cli(args).output().unwrap();
        assert!(
            !output.status.success(),
            "command unexpectedly succeeded: {args:?}"
        );
        assert!(
            String::from_utf8_lossy(&output.stderr).contains(message),
            "{output:?}"
        );
    }

    fn read(&self, name: &str) -> String {
        fs::read_to_string(self.root.path().join(name)).unwrap()
    }

    fn wait_for_status(&self, expected: &str) {
        wait_for(|| self.run(&["status"]).contains(expected));
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = self.base_tmux().arg("kill-server").output();
    }
}

struct ManagedChild(Child);

impl Drop for ManagedChild {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

fn success(output: Output) -> String {
    assert!(output.status.success(), "{output:?}");
    String::from_utf8(output.stdout).unwrap()
}

fn wait_for(mut predicate: impl FnMut() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(8);
    while !predicate() {
        assert!(Instant::now() < deadline, "condition not reached in time");
        thread::sleep(Duration::from_millis(25));
    }
}

#[test]
fn check_validates_configuration_without_running_gh_or_writing_state() {
    let tmux = Fixture::new();
    assert!(tmux.run(&["--help"]).contains("check"));
    assert_eq!(tmux.run(&["check"]), "configuration: valid\n");
    assert!(!tmux.root.path().join("calls").exists());
    assert!(!tmux.state_home().exists());

    tmux.set_option("@tmux-real-redact-patterns", "[");
    tmux.fails(&["check"], "invalid redact regex");
    tmux.set_option("@tmux-real-redact-patterns", "");
    tmux.set_option("@tmux-real-interval-minutes", "18446744073709551615");
    tmux.fails(&["check"], "@tmux-real-interval-minutes");
    tmux.set_option("@tmux-real-interval-minutes", "1");
    tmux.set_option("@tmux-real-gh-path", "/does-not-exist/gh");
    tmux.fails(&["check"], "gh binary not found");
    assert!(!tmux.root.path().join("calls").exists());
    assert!(!tmux.state_home().exists());
}

#[test]
fn post_now_uses_the_calling_session_and_redacts_capture_metadata() {
    let tmux = Fixture::new();
    let target = format!("{}:", tmux.session_id);
    tmux.tmux(&[
        "select-pane",
        "-t",
        &tmux.pane_id,
        "-T",
        "label synthetic111",
    ]);
    tmux.tmux(&[
        "new-window",
        "-d",
        "-t",
        &target,
        "-n",
        "not for capture",
        "echo excluded window; exec sleep 60",
    ]);
    let excluded_pane = tmux.tmux(&[
        "split-window",
        "-d",
        "-P",
        "-F",
        "#{pane_id}",
        "-t",
        &tmux.pane_id,
        "echo excluded pane; exec sleep 60",
    ]);
    tmux.tmux(&[
        "new-session",
        "-d",
        "-s",
        "other",
        "echo other marker; exec sleep 60",
    ]);
    tmux.set_option("@tmux-real-exclude-windows", "1");
    tmux.set_option("@tmux-real-exclude-panes", excluded_pane.trim());
    tmux.set_option("@tmux-real-redact-patterns", "synthetic[0-9]+");
    wait_for(|| {
        tmux.tmux(&["capture-pane", "-p", "-t", &tmux.pane_id])
            .contains("target marker")
    });

    tmux.run(&["post-now"]);
    assert_eq!(tmux.read("calls"), "auth\ncreate\n");
    let capture = tmux.read("capture");
    assert!(
        capture.contains("session: target # [REDACTED]"),
        "{capture}"
    );
    assert!(capture.contains("host: [REDACTED].test"));
    assert!(capture.contains("name=window [test]   ---"));
    assert!(capture.contains("title=label [REDACTED]"));
    assert!(capture.contains("target marker [REDACTED]"));
    for omitted in [
        "excluded window",
        "excluded pane",
        "other marker",
        "tmux_socket",
        "synthetic",
    ] {
        assert!(!capture.contains(omitted));
    }
    let description = tmux.read("description");
    assert!(description.contains("session=target # [REDACTED]"));
    assert!(description.contains("host=[REDACTED].test"));
    assert!(tmux
        .run(&["status"])
        .contains("last_gist_url: https://example.invalid/synthetic-gist"));
    assert!(!Path::new(tmux.read("capture-path").trim_end()).exists());
}

#[test]
fn empty_or_failed_capture_does_not_stick_in_posting_state() {
    let tmux = Fixture::new();
    tmux.set_option("@tmux-real-grace-seconds", "0");
    tmux.set_option("@tmux-real-exclude-panes", &tmux.pane_id);
    tmux.fails(&["once"], "no eligible panes to capture");
    assert_eq!(tmux.read("calls"), "auth\n");
    assert!(tmux.run(&["status"]).contains("active_challenge: no"));

    tmux.set_option("@tmux-real-exclude-panes", "");
    fs::write(tmux.root.path().join("fail"), "").unwrap();
    tmux.fails(&["once"], "fake create failed");
    assert!(tmux.run(&["status"]).contains("active_challenge: no"));
    assert!(!Path::new(tmux.read("capture-path").trim_end()).exists());
}

#[test]
fn skip_and_stop_leave_no_upload_and_allow_a_fresh_start() {
    let tmux = Fixture::new();
    tmux.set_option("@tmux-real-grace-seconds", "10");
    let mut once = ManagedChild(tmux.cli(&["once"]).spawn().unwrap());
    tmux.wait_for_status("active_challenge: yes");
    tmux.run(&["skip"]);
    assert!(once.0.wait().unwrap().success());
    tmux.wait_for_status("active_challenge: no");

    tmux.set_option("@tmux-real-interval-minutes", "1");
    tmux.set_option("@tmux-real-jitter-minutes", "0");
    tmux.run(&["start"]);
    let renamed = "renamed synthetic session";
    tmux.tmux(&["rename-session", "-t", &tmux.session_id, renamed]);
    tmux.wait_for_status("target_session: renamed synthetic session");
    tmux.run(&["stop"]);
    tmux.wait_for_status("target_session: none");
    assert!(!tmux.read("calls").contains("create"));
}

#[test]
fn tpm_entry_point_sets_defaults_and_preserves_overrides() {
    let tmux = Fixture::new();
    tmux.set_option("@tmux-real-interval-minutes", "5");
    let mut command = Command::new("bash");
    tmux.context(&mut command);
    success(
        command
            .arg(Path::new(env!("CARGO_MANIFEST_DIR")).join("tmux-real.tmux"))
            .output()
            .unwrap(),
    );
    assert_eq!(
        tmux.tmux(&["show-option", "-gqv", "@tmux-real-interval-minutes"]),
        "5\n"
    );
    assert_eq!(
        tmux.tmux(&["show-option", "-gqv", "@tmux-real-grace-seconds"]),
        "120\n"
    );
    assert!(!tmux.state_home().exists());
}

#[test]
fn countdown_reloads_exclusions_before_any_upload() {
    let tmux = Fixture::new();
    tmux.set_option("@tmux-real-grace-seconds", "2");
    let mut once = ManagedChild(
        tmux.cli(&["once"])
            .stderr(std::process::Stdio::null())
            .spawn()
            .unwrap(),
    );
    tmux.wait_for_status("active_challenge: yes");
    tmux.set_option("@tmux-real-exclude-panes", &tmux.pane_id);
    assert!(!once.0.wait().unwrap().success());
    assert_eq!(tmux.read("calls"), "auth\n");
    assert!(tmux.run(&["status"]).contains("active_challenge: no"));
}
