#![cfg(unix)]

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Output, Stdio};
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
        [ "$#" -eq 6 ]
        [ "$3" = -d ]
        [ "$5" = -- ]
        printf 'create\n' >> "$FIXTURE/calls"
        cp "$6" "$FIXTURE/capture"
        printf '%s\n' "$6" > "$FIXTURE/capture-path"
        printf '%s\n' "$4" > "$FIXTURE/description"
        if [ -e "$FIXTURE/fail" ]; then
            printf 'fake create failed\n' >&2
            exit 1
        fi
        if [ -e "$FIXTURE/break-state" ]; then
            mv "$XDG_STATE_HOME" "$FIXTURE/moved-state"
            : > "$XDG_STATE_HOME"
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

    fn state_file(&self) -> PathBuf {
        fs::read_dir(self.state_home().join("tmux-real"))
            .unwrap()
            .map(|entry| entry.unwrap().path())
            .find(|path| {
                path.extension()
                    .is_some_and(|extension| extension == "json")
            })
            .unwrap()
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
    let mut once = ManagedChild(tmux.cli(&["once"]).stderr(Stdio::null()).spawn().unwrap());
    tmux.wait_for_status("active_challenge: yes");
    tmux.set_option("@tmux-real-exclude-panes", &tmux.pane_id);
    assert!(!once.0.wait().unwrap().success());
    assert_eq!(tmux.read("calls"), "auth\n");
    assert!(tmux.run(&["status"]).contains("active_challenge: no"));
}

#[test]
fn redaction_covers_text_wrapped_at_the_pane_edge() {
    let tmux = Fixture::new();
    let width: usize = tmux
        .tmux(&["display-message", "-p", "#{pane_width}"])
        .trim()
        .parse()
        .unwrap();
    let padding = "x".repeat(width - 4);
    let pane = tmux.tmux(&[
        "new-window",
        "-d",
        "-P",
        "-F",
        "#{pane_id}",
        "-t",
        &format!("{}:", tmux.session_id),
        &format!("printf '%s\\n' '{padding}wrapsecret77 end'; exec sleep 60"),
    ]);
    wait_for(|| {
        tmux.tmux(&["capture-pane", "-p", "-t", pane.trim()])
            .contains("\nsecret77 end")
    });
    tmux.set_option("@tmux-real-redact-patterns", "wrapsecret[0-9]+");

    tmux.run(&["post-now"]);
    let capture = tmux.read("capture");
    assert!(
        capture.contains(&format!("{padding}[REDACTED] end\n")),
        "{capture}"
    );
    assert!(!capture.contains("secret77"));
}

#[test]
fn redaction_anchors_match_each_row() {
    let tmux = Fixture::new();
    let pane = tmux.tmux(&[
        "new-window",
        "-d",
        "-P",
        "-F",
        "#{pane_id}",
        "-t",
        &format!("{}:", tmux.session_id),
        "printf 'first row\\nPASSWORD=hunter2\\nmiddle row\\nends with hunter3\\nlast row\\n'; exec sleep 60",
    ]);
    wait_for(|| {
        tmux.tmux(&["capture-pane", "-p", "-t", pane.trim()])
            .contains("last row")
    });
    tmux.set_option("@tmux-real-redact-patterns", "^PASSWORD=.*$||hunter3$");

    tmux.run(&["post-now"]);
    let capture = tmux.read("capture");
    assert!(
        capture.contains("first row\n[REDACTED]\nmiddle row\nends with [REDACTED]\nlast row\n"),
        "{capture}"
    );
}

#[test]
fn sessions_are_excluded_by_name_or_id() {
    let tmux = Fixture::new();
    tmux.tmux(&["rename-session", "-t", &tmux.session_id, "a,b"]);
    tmux.set_option(
        "@tmux-real-exclude-sessions",
        &format!("x, {}", tmux.session_id),
    );
    tmux.fails(&["post-now"], "session is excluded from capture: a,b");
    tmux.tmux(&["rename-session", "-t", &tmux.session_id, "plain"]);
    tmux.set_option("@tmux-real-exclude-sessions", "plain");
    tmux.fails(&["post-now"], "session is excluded from capture: plain");
    assert!(!tmux.root.path().join("calls").exists());
    tmux.set_option("@tmux-real-exclude-sessions", "$999,other");
    tmux.run(&["post-now"]);
}

#[test]
fn option_values_may_span_lines_or_be_empty() {
    let tmux = Fixture::new();
    tmux.set_option("@tmux-real-interval-minutes", "");
    tmux.set_option("@tmux-real-exclude-windows", "7,\n8,\n");
    tmux.set_option("@tmux-real-exclude-panes", "bad\nentry");
    tmux.fails(&["check"], "pane IDs such as %2: bad\nentry");
    tmux.set_option("@tmux-real-exclude-panes", "");
    assert_eq!(tmux.run(&["check"]), "configuration: valid\n");
}

#[test]
fn malformed_exclusions_are_rejected_before_any_upload() {
    let tmux = Fixture::new();
    tmux.set_option("@tmux-real-exclude-windows", "secrets");
    tmux.fails(&["check"], "@tmux-real-exclude-windows");
    tmux.fails(&["post-now"], "@tmux-real-exclude-windows");
    tmux.set_option("@tmux-real-exclude-windows", "");
    tmux.set_option("@tmux-real-exclude-panes", "2");
    tmux.fails(&["check"], "@tmux-real-exclude-panes");
    assert!(!tmux.root.path().join("calls").exists());
}

#[test]
fn scheduler_survives_an_interrupt_in_the_calling_pane() {
    let tmux = Fixture::new();
    tmux.set_option("@tmux-real-interval-minutes", "0");
    tmux.set_option("@tmux-real-jitter-minutes", "0");
    tmux.set_option("@tmux-real-grace-seconds", "2");
    let variable = |name: &str, path: &Path| format!("{name}={}", path.display());
    let started = tmux.root.path().join("started");
    let pane_is_open = |pane: &str| {
        tmux.tmux(&["list-panes", "-a", "-F", "#{pane_id}"])
            .lines()
            .any(|line| line == pane)
    };
    let pane = tmux.tmux(&[
        "new-window",
        "-d",
        "-P",
        "-F",
        "#{pane_id}",
        "-t",
        &format!("{}:", tmux.session_id),
        "-e",
        &variable("XDG_STATE_HOME", &tmux.state_home()),
        "-e",
        &variable("FIXTURE", tmux.root.path()),
        "-e",
        &variable("STARTED", &started),
        &format!(
            "'{}' start && : > \"$STARTED\"; exec sleep 60",
            env!("CARGO_BIN_EXE_tmux-real")
        ),
    ]);
    wait_for(|| started.exists());
    tmux.tmux(&["send-keys", "-t", pane.trim(), "C-c"]);
    wait_for(|| !pane_is_open(pane.trim()));
    // Only a live scheduler keeps posting.
    let posts = || tmux.read("calls").matches("create").count();
    let before = posts();
    wait_for(|| posts() > before);
    tmux.run(&["stop"]);
    tmux.wait_for_status("target_session: none");
}

#[test]
fn state_from_another_tmux_server_does_not_block_a_start() {
    let tmux = Fixture::new();
    tmux.run(&["status"]);
    let path = tmux.state_file();
    let mut state: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(&path).unwrap()).unwrap();
    // This live test process stands in for a program that reused the scheduler PID.
    state["scheduler_running"] = true.into();
    state["scheduler_pid"] = std::process::id().into();
    state["target_session_id"] = tmux.session_id.clone().into();
    state["server_pid"] = 1.into();
    fs::write(&path, state.to_string()).unwrap();

    assert!(tmux.run(&["status"]).contains("scheduler: stopped"));
    fs::write(&path, state.to_string()).unwrap();
    tmux.run(&["start"]);
    let started: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(&path).unwrap()).unwrap();
    assert_eq!(started["server_pid"].to_string(), tmux.server_pid);
    assert_ne!(started["scheduler_pid"], std::process::id());
    tmux.run(&["stop"]);
    tmux.wait_for_status("target_session: none");
}

#[test]
fn reused_pid_on_the_same_server_does_not_block_a_start() {
    let tmux = Fixture::new();
    let read = || -> serde_json::Value {
        serde_json::from_str(&fs::read_to_string(tmux.state_file()).unwrap()).unwrap()
    };
    tmux.run(&["start"]);
    assert!(tmux.run(&["status"]).contains("scheduler: running"));
    let mut state = read();
    let daemon = state["scheduler_pid"].as_i64().unwrap();
    // SAFETY: kill only sends a signal, here to the daemon that this test started.
    assert_eq!(unsafe { libc::kill(daemon as i32, libc::SIGKILL) }, 0);
    // This live test process stands in for a program that reused the scheduler PID.
    state["scheduler_pid"] = std::process::id().into();
    fs::write(tmux.state_file(), state.to_string()).unwrap();
    tmux.wait_for_status("scheduler: stopped");

    fs::write(tmux.state_file(), state.to_string()).unwrap();
    tmux.run(&["start"]);
    assert_ne!(read()["scheduler_pid"], std::process::id());
    assert!(tmux.run(&["status"]).contains("scheduler: running"));
    tmux.run(&["stop"]);
    tmux.wait_for_status("target_session: none");
}

#[test]
fn status_and_stop_work_outside_tmux_without_a_utf8_locale() {
    let tmux = Fixture::new();
    let default_socket = Path::new(&tmux.socket_path).with_file_name("default");
    std::os::unix::fs::symlink(&tmux.socket_path, default_socket).unwrap();
    let outside = |arg: &str| {
        success(
            tmux.cli(&[arg])
                .env_remove("TMUX")
                .env_remove("TMUX_PANE")
                .env("LC_ALL", "C")
                .output()
                .unwrap(),
        )
    };
    tmux.run(&["start"]);
    assert!(outside("status").contains("scheduler: running"));
    outside("stop");
    tmux.wait_for_status("target_session: none");
}

#[test]
fn state_failure_after_an_upload_reports_the_url() {
    let tmux = Fixture::new();
    fs::write(tmux.root.path().join("break-state"), "").unwrap();
    tmux.fails(&["post-now"], "https://example.invalid/synthetic-gist");
}

#[test]
fn host_name_falls_back_to_tmux() {
    let tmux = Fixture::new();
    let bin = tmux.root.path().join("bin");
    fs::create_dir(&bin).unwrap();
    let hostname = bin.join("hostname");
    fs::write(&hostname, "#!/bin/sh\nexit 1\n").unwrap();
    fs::set_permissions(&hostname, fs::Permissions::from_mode(0o700)).unwrap();
    let path = std::env::join_paths(
        std::iter::once(bin).chain(std::env::split_paths(&std::env::var_os("PATH").unwrap())),
    )
    .unwrap();
    success(
        tmux.cli(&["post-now"])
            .env_remove("HOSTNAME")
            .env("PATH", path)
            .output()
            .unwrap(),
    );
    let host = tmux.tmux(&["display-message", "-p", "#{host}"]);
    assert!(tmux.read("capture").contains(&format!("host: {host}")));
}

#[test]
fn state_is_private_to_the_user() {
    let tmux = Fixture::new();
    tmux.run(&["status"]);
    let mode = |path: &Path| fs::metadata(path).unwrap().permissions().mode() & 0o777;
    let state = tmux.state_file();
    assert_eq!(mode(state.parent().unwrap()), 0o700);
    assert_eq!(mode(&state), 0o600);
    assert_eq!(mode(&state.with_extension("lock")), 0o600);
}

#[test]
fn scheduler_failure_is_reported_and_clears_state() {
    let tmux = Fixture::new();
    tmux.set_option("@tmux-real-interval-minutes", "0");
    tmux.set_option("@tmux-real-jitter-minutes", "0");
    let client_output = tmux.root.path().join("client-output");
    let _client = ManagedChild(
        tmux.base_tmux()
            .args(["-C", "attach-session", "-t", &tmux.session_id])
            .stdin(Stdio::piped())
            .stdout(fs::File::create(&client_output).unwrap())
            .spawn()
            .unwrap(),
    );
    wait_for(|| !tmux.tmux(&["list-clients"]).is_empty());
    tmux.run(&["start"]);
    tmux.set_option("@tmux-real-exclude-windows", "secrets");
    tmux.wait_for_status("target_session: none");
    let log = fs::read_to_string(tmux.state_file().with_extension("log")).unwrap();
    assert!(log.contains("scheduler_failed"), "{log}");
    wait_for(|| {
        fs::read_to_string(&client_output)
            .is_ok_and(|text| text.contains("scheduler stopped: @tmux-real-exclude-windows"))
    });
    assert!(!tmux.read("calls").contains("create"));
}

#[test]
fn command_line_reports_its_version_and_describes_every_command() {
    let run = |arg| {
        success(
            Command::new(env!("CARGO_BIN_EXE_tmux-real"))
                .arg(arg)
                .output()
                .unwrap(),
        )
    };
    assert_eq!(
        run("--version"),
        format!("tmux-real {}\n", env!("CARGO_PKG_VERSION"))
    );
    let help = run("--help");
    for command in [
        "init", "check", "status", "once", "start", "skip", "stop", "post-now",
    ] {
        assert!(
            help.lines().any(|line| {
                let mut words = line.split_whitespace();
                words.next() == Some(command) && words.next().is_some()
            }),
            "{command}: {help}"
        );
    }
}
