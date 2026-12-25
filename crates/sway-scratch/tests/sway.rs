//! Runs the real binary against a private headless sway per test.
//!
//! Needs sway, Xwayland, rofi and python with GTK 3. Skipped if sway isn't installed,
//! unless `REQUIRE_SWAY` is set.

use std::fs;
use std::io::ErrorKind;
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Output, Stdio};
use std::sync::atomic::{AtomicU32, Ordering};
use std::thread::sleep;
use std::time::{Duration, Instant};
use swayipc::{Connection, Node};

const WINDOW: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/window.py");

const CONFIG: &str = r#"
xwayland enable
for_window [app_id="^scratch"] move scratchpad, scratchpad show
for_window [class="^scratch"] move scratchpad, scratchpad show
"#;

struct Sway {
    process: Child,
    dir: PathBuf,
    socket: PathBuf,
    ipc: Connection,
}

#[derive(Debug, PartialEq)]
enum State {
    Hidden,
    /// Contains the name of the output.
    Shown(String),
}

fn wait_for<T>(what: &str, mut poll: impl FnMut() -> Option<T>) -> T {
    let start = Instant::now();
    loop {
        if let Some(value) = poll() {
            return value;
        }
        assert!(
            start.elapsed() < Duration::from_secs(15),
            "timed out waiting for {what}"
        );
        sleep(Duration::from_millis(50));
    }
}

impl Sway {
    fn start() -> Option<Sway> {
        static COUNT: AtomicU32 = AtomicU32::new(0);

        if let Err(error) = Command::new("sway").arg("--version").output() {
            let skip =
                error.kind() == ErrorKind::NotFound && std::env::var_os("REQUIRE_SWAY").is_none();
            assert!(skip, "could not run sway: {error}");
            eprintln!("skipped: sway is not installed");
            return None;
        }

        // socket paths have a short length limit, so keep this short
        let dir = std::env::temp_dir().join(format!(
            "sway-scratch-{}-{}",
            std::process::id(),
            COUNT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir(&dir).unwrap();
        fs::write(dir.join("config"), CONFIG).unwrap();

        let mut process = Command::new("sway")
            .arg("--config")
            .arg(dir.join("config"))
            .env_remove("WAYLAND_DISPLAY")
            .env_remove("DISPLAY")
            .env_remove("I3SOCK")
            .env_remove("SWAYSOCK")
            .env("XDG_RUNTIME_DIR", &dir)
            .env("WLR_BACKENDS", "headless")
            .env("WLR_RENDERER", "pixman")
            .env("WLR_HEADLESS_OUTPUTS", "2")
            .stdout(Stdio::null())
            .stderr(fs::File::create(dir.join("log")).unwrap())
            .spawn()
            .unwrap();

        let (socket, ipc) = wait_for("sway to start", || {
            if let Some(status) = process.try_wait().unwrap() {
                let log = fs::read_to_string(dir.join("log")).unwrap();
                panic!("sway exited with {status}:\n{log}");
            }
            let socket = fs::read_dir(&dir)
                .unwrap()
                .map(|entry| entry.unwrap().path())
                .find(|path| path.to_string_lossy().contains("sway-ipc"))?;
            let mut ipc = Connection::from(UnixStream::connect(&socket).ok()?);
            // both outputs are there once the config has been run
            (ipc.get_outputs().ok()?.len() == 2).then_some((socket, ipc))
        });

        Some(Sway {
            process,
            dir,
            socket,
            ipc,
        })
    }

    fn run(&mut self, command: &str) {
        for result in self.ipc.run_command(command).unwrap() {
            result.unwrap();
        }
    }

    fn command(&self, args: &[&str]) -> Command {
        let mut command = Command::new(env!("CARGO_BIN_EXE_sway-scratch"));
        command
            .arg("show")
            .args(args)
            .env("I3SOCK", &self.socket)
            .env("SWAYSOCK", &self.socket)
            .env("XDG_RUNTIME_DIR", &self.dir);
        command
    }

    fn show(&self, args: &[&str]) -> Output {
        self.command(args).output().unwrap()
    }

    #[track_caller]
    fn toggle(&self, name: &str) {
        let output = self.show(&["--app-id", name, "--exec", &window(name)]);
        assert!(output.status.success(), "{output:?}");
    }

    /// Opens a normal window and waits for it to appear.
    fn open(&mut self, name: &str) {
        self.run(&format!("exec {}", window(name)));
        wait_for(name, || self.states(name).pop());
    }

    /// The state of every window with the given app_id or class.
    fn states(&mut self, name: &str) -> Vec<State> {
        fn collect(node: &Node, name: &str, output: &str, states: &mut Vec<State>) {
            let class = node
                .window_properties
                .as_ref()
                .and_then(|properties| properties.class.as_deref());
            if node.app_id.as_deref() == Some(name) || class == Some(name) {
                states.push(match output {
                    "__i3" => State::Hidden,
                    _ => State::Shown(output.to_string()),
                });
            }
            for child in node.nodes.iter().chain(&node.floating_nodes) {
                collect(child, name, output, states);
            }
        }

        let mut states = Vec::new();
        for output in self.ipc.get_tree().unwrap().nodes {
            collect(&output, name, output.name.as_ref().unwrap(), &mut states);
        }
        states
    }

    fn focused_output(&mut self) -> String {
        let workspaces = self.ipc.get_workspaces().unwrap();
        let focused = workspaces.into_iter().find(|workspace| workspace.focused);
        focused.unwrap().output
    }

    #[track_caller]
    fn assert_shown(&mut self, name: &str) {
        let output = self.focused_output();
        assert_eq!(self.states(name), [State::Shown(output)], "{name}");
    }

    #[track_caller]
    fn assert_hidden(&mut self, name: &str) {
        assert_eq!(self.states(name), [State::Hidden], "{name}");
    }
}

impl Drop for Sway {
    fn drop(&mut self) {
        // exiting cleanly also stops Xwayland
        let _ = self.ipc.run_command("exit");
        let start = Instant::now();
        while matches!(self.process.try_wait(), Ok(None)) {
            if start.elapsed() > Duration::from_secs(5) {
                let _ = self.process.kill();
            }
            sleep(Duration::from_millis(20));
        }
        let _ = fs::remove_dir_all(&self.dir);
    }
}

fn window(name: &str) -> String {
    format!("GDK_BACKEND=wayland python3 '{WINDOW}' '{name}'")
}

macro_rules! sway {
    () => {
        match Sway::start() {
            Some(sway) => sway,
            None => return,
        }
    };
}

#[test]
fn toggles_and_switches() {
    let mut sway = sway!();
    sway.toggle("scratch_a");
    sway.assert_shown("scratch_a");
    sway.toggle("scratch_a");
    sway.assert_hidden("scratch_a");
    sway.toggle("scratch_a");
    sway.assert_shown("scratch_a");

    sway.toggle("scratch_b");
    sway.assert_shown("scratch_b");
    sway.assert_hidden("scratch_a");
    sway.toggle("scratch_a");
    sway.assert_shown("scratch_a");
    sway.assert_hidden("scratch_b");
}

#[test]
fn names_match_exactly() {
    let mut sway = sway!();
    sway.toggle("scratch_10");
    sway.toggle("scratch_1");
    sway.assert_shown("scratch_1");
    sway.assert_hidden("scratch_10");

    sway.toggle("scratch with spaces");
    sway.toggle("scratch with spaces");
    sway.assert_hidden("scratch with spaces");
}

#[test]
fn hides_when_focus_is_in_nested_container() {
    let mut sway = sway!();
    sway.open("tiled_a");
    sway.open("tiled_b");
    sway.run("splitv; layout tabbed");
    sway.open("tiled_c");
    sway.toggle("scratch");
    sway.run("[app_id=tiled_c] focus");
    sway.assert_shown("scratch");
    sway.toggle("scratch");
    sway.assert_hidden("scratch");
}

#[test]
fn hides_while_launcher_has_the_keyboard() {
    fn has_focus(node: &Node) -> bool {
        node.focused || node.nodes.iter().chain(&node.floating_nodes).any(has_focus)
    }

    let mut sway = sway!();
    sway.toggle("scratch");
    sway.run("exec rofi -show run");
    wait_for("rofi", || {
        (!has_focus(&sway.ipc.get_tree().unwrap())).then_some(())
    });
    sway.toggle("scratch");
    sway.assert_hidden("scratch");
}

#[test]
fn scratch_on_other_output_stays_until_toggled() {
    let mut sway = sway!();
    let first = sway.focused_output();
    sway.toggle("scratch_a");
    sway.assert_shown("scratch_a");

    let outputs = sway.ipc.get_outputs().unwrap();
    let second = outputs.into_iter().find(|output| output.name != first);
    let second = second.unwrap().name;
    sway.run(&format!("focus output {second}"));
    assert_eq!(sway.focused_output(), second);

    sway.toggle("scratch_b");
    assert_eq!(sway.states("scratch_a"), [State::Shown(first)]);
    assert_eq!(sway.states("scratch_b"), [State::Shown(second.clone())]);

    // toggling it brings it to the current output
    sway.toggle("scratch_a");
    assert_eq!(sway.states("scratch_a"), [State::Shown(second)]);
    sway.assert_hidden("scratch_b");
}

#[test]
fn tiled_scratch_goes_back_to_scratchpad() {
    let mut sway = sway!();
    sway.toggle("scratch");
    sway.run("[app_id=scratch] floating disable");
    sway.toggle("scratch");
    sway.assert_hidden("scratch");
    sway.toggle("scratch");
    sway.assert_shown("scratch");
}

#[test]
fn xwayland_class() {
    let mut sway = sway!();
    let exec = window("scratch x11").replace("BACKEND=wayland", "BACKEND=x11");
    let toggle = |sway: &Sway| {
        let output = sway.show(&["--class", "scratch x11", "--exec", &exec]);
        assert!(output.status.success(), "{output:?}");
    };
    toggle(&sway);
    sway.assert_shown("scratch x11");
    toggle(&sway);
    sway.assert_hidden("scratch x11");
    toggle(&sway);
    sway.assert_shown("scratch x11");
}

#[test]
fn repeated_presses_start_the_app_once() {
    let mut sway = sway!();
    // slow enough that all presses happen before the window appears
    let exec = format!("sleep 1; {}", window("scratch"));
    let presses: Vec<Child> = (0..3)
        .map(|_| {
            sway.command(&["--app-id", "scratch", "--exec", &exec])
                .stderr(Stdio::piped())
                .spawn()
                .unwrap()
        })
        .collect();
    let ignored = presses
        .into_iter()
        .map(|press| press.wait_with_output().unwrap())
        .inspect(|output| assert!(output.status.success(), "{output:?}"))
        .filter(|output| String::from_utf8_lossy(&output.stderr).contains("already starting"))
        .count();
    assert_eq!(ignored, 2);
    sleep(Duration::from_secs(1));
    sway.assert_shown("scratch");
}

#[test]
fn gives_up_waiting_for_window() {
    let sway = sway!();
    let start = Instant::now();
    let output = sway.show(&["--app-id", "scratch", "--exec", "true"]);
    assert!(output.status.success(), "{output:?}");
    let elapsed = start.elapsed().as_secs();
    assert!((10..15).contains(&elapsed), "took {elapsed} s");
}

#[test]
fn resizes_and_reports_bad_resize() {
    let mut sway = sway!();
    let show = |sway: &Sway, resize| {
        let exec = window("scratch");
        sway.show(&["--app-id", "scratch", "--exec", &exec, "--resize", resize])
    };
    sway.toggle("scratch");
    sway.toggle("scratch");
    assert!(show(&sway, "set 500 px 400 px").status.success());
    sway.assert_shown("scratch");
    let tree = sway.ipc.get_tree().unwrap();
    let rect = tree
        .find(|node| node.app_id.as_deref() == Some("scratch"))
        .unwrap()
        .rect;
    assert_eq!(rect.width, 500);

    sway.toggle("scratch");
    let output = show(&sway, "bogus");
    assert_eq!(output.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&output.stderr).contains("resize"));
    sway.assert_shown("scratch");
}

#[test]
fn exec_reaches_the_shell_unchanged() {
    let sway = sway!();
    let commands = [
        r"printf '%s|' a b",
        r"printf '%s|' a,b; printf '%s|' c",
        r#"printf '%s|' "it's, ok" 'say "hi"; bye' ''"#,
        r#"printf '%s|' a\\b, 'c\' \; 'x'"'"'y,z'"#,
        "printf '%s|' 'two  spaces, kept' \"tab\tx;\"",
        r#"printf '%s|' '\' "\"," '\\;' "'""#,
    ];
    // they never open a window, so don't wait for each in turn
    let children: Vec<Child> = commands
        .iter()
        .enumerate()
        .map(|(i, command)| {
            let path = sway.dir.join(format!("out{i}"));
            let exec = format!(
                "{{ {command}; }} > '{0}.tmp'; mv '{0}.tmp' '{0}'",
                path.display()
            );
            sway.command(&["--app-id", &format!("none{i}"), "--exec", &exec])
                .spawn()
                .unwrap()
        })
        .collect();

    for (i, command) in commands.iter().enumerate() {
        let expected = Command::new("sh").args(["-c", command]).output().unwrap();
        let path = sway.dir.join(format!("out{i}"));
        let actual = wait_for(command, || read(&path));
        assert_eq!(
            actual,
            String::from_utf8(expected.stdout).unwrap(),
            "{command}"
        );
    }
    for mut child in children {
        let _ = child.kill();
        let _ = child.wait();
    }
}

fn read(path: &Path) -> Option<String> {
    fs::read_to_string(path).ok()
}

#[test]
fn reports_missing_sway() {
    let output = Command::new(env!("CARGO_BIN_EXE_sway-scratch"))
        .args(["show", "--app-id", "scratch", "--exec", "true"])
        .env("I3SOCK", "/nonexistent")
        .env("SWAYSOCK", "/nonexistent")
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&output.stderr).contains("could not connect to sway"));
}
