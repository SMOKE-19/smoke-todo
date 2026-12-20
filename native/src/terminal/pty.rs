use anyhow::Result;
use portable_pty::{CommandBuilder, PtySize, native_pty_system};
use smoke_todo_core::Store;
use std::{
    io::{Read, Write},
    sync::mpsc,
    thread,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(super) enum Profile {
    OpenCode,
    Omp,
    #[cfg(windows)]
    Wsl,
    #[cfg(windows)]
    PowerShell,
    #[cfg(unix)]
    Shell,
}

#[derive(Clone)]
pub(super) struct Launch {
    command: CommandBuilder,
    pub runtime: &'static str,
}

impl Profile {
    #[cfg(windows)]
    pub(super) const LOCAL: Self = Self::PowerShell;
    #[cfg(unix)]
    pub(super) const LOCAL: Self = Self::Shell;

    pub const ALL: &'static [Self] = &[
        Self::OpenCode,
        Self::Omp,
        #[cfg(windows)]
        Self::Wsl,
        Self::LOCAL,
    ];

    pub fn name(self) -> &'static str {
        match self {
            #[cfg(windows)]
            Self::Wsl => "WSL",
            #[cfg(windows)]
            Self::PowerShell => "PowerShell",
            #[cfg(unix)]
            Self::Shell => "Shell",
            Self::OpenCode => "OpenCode",
            Self::Omp => "omp",
        }
    }

    pub fn prepare(self, store: &Store) -> Result<Launch> {
        // Keep a normal drive-letter path for PowerShell and wsl.exe --cd.
        let root = std::path::absolute(crate::vault::root(store))?;
        #[cfg(windows)]
        let system = std::path::PathBuf::from(
            std::env::var_os("SystemRoot").ok_or_else(|| anyhow::anyhow!("SystemRoot 없음"))?,
        )
        .join("System32");
        #[cfg(windows)]
        let ps = || {
            let mut cmd =
                CommandBuilder::new(system.join(r"WindowsPowerShell\v1.0\powershell.exe"));
            cmd.arg("-NoLogo");
            cmd
        };
        #[cfg(windows)]
        let wsl = |distribution: &str| {
            let mut cmd = CommandBuilder::new(system.join("wsl.exe"));
            if !distribution.trim().is_empty() {
                cmd.args(["--distribution", distribution]);
            }
            cmd.arg("--cd");
            cmd.arg(&root);
            cmd
        };
        let mut runtime = self.name();
        let mut cmd = match self {
            #[cfg(windows)]
            Self::PowerShell => ps(),
            #[cfg(windows)]
            Self::Wsl => {
                let distribution = store.settings()?.opencode.wsl_distribution;
                smoke_todo_core::opencode::check_wsl_shell(&root, &distribution)?;
                wsl(&distribution)
            }
            #[cfg(unix)]
            Self::Shell => {
                CommandBuilder::new(std::env::var_os("SHELL").unwrap_or_else(|| "/bin/sh".into()))
            }
            Self::Omp => {
                let settings = smoke_todo_core::omp::Settings::load(&crate::omp_settings::root()?)?;
                let launch = settings.terminal(&root)?;
                runtime = launch.runtime;
                let cli = launch.command;
                let mut cmd = CommandBuilder::new(cli.get_program());
                cmd.args(cli.get_args());
                for (name, value) in cli.get_envs() {
                    if let Some(value) = value {
                        cmd.env(name, value);
                    }
                }
                cmd
            }
            Self::OpenCode => {
                let settings = store.settings()?;
                let cli = smoke_todo_core::opencode::executable(&root, &settings)?;
                runtime = cli.runtime();
                #[cfg(unix)]
                let mut cmd = {
                    use std::os::unix::fs::PermissionsExt;
                    anyhow::ensure!(
                        std::fs::metadata(&cli.path)?.permissions().mode() & 0o111 != 0,
                        "OpenCode 실행 권한을 확인하세요."
                    );
                    CommandBuilder::new(cli.path)
                };
                #[cfg(windows)]
                let cmd = if cli.wsl {
                    let mut cmd = wsl(&settings.opencode.wsl_distribution);
                    cmd.args([
                        "--exec",
                        "zsh",
                        "-lic",
                        r#"exec "$1" ."#,
                        "smoke-todo",
                        &cli.path,
                    ]);
                    cmd
                } else {
                    let mut cmd = ps();
                    cmd.env("SMOKE_OC_EXECUTABLE", cli.path);
                    cmd.args(["-Command", "& $env:SMOKE_OC_EXECUTABLE ."]);
                    cmd
                };
                #[cfg(unix)]
                cmd.arg(".");
                cmd
            }
        };
        cmd.cwd(&root);
        cmd.env("TERM", "xterm-256color");
        cmd.env("COLORTERM", "truecolor");
        cmd.env("SMOKE_TODO_DATA", std::path::absolute(store.root())?);
        Ok(Launch {
            command: cmd,
            runtime,
        })
    }
}

pub(super) enum Input {
    Bytes(String),
    Resize(PtySize),
}

pub(super) enum Output {
    Ready,
    Data(Vec<u8>),
    End(String),
}

pub(super) fn start(
    profile: Profile,
    launch: Launch,
    size: PtySize,
) -> (mpsc::Sender<Input>, async_channel::Receiver<Output>) {
    let (input, commands) = mpsc::channel();
    let (events, output) = async_channel::bounded(32);
    thread::spawn(move || {
        let result = run(launch.command, size, commands, &events);
        let message = match result {
            Ok(status) => format!("세션 종료 · {status}"),
            Err(err) => format!("{} 연결 실패: {err}", profile.name()),
        };
        let _ = events.send_blocking(Output::End(message));
    });
    (input, output)
}

fn run(
    cmd: CommandBuilder,
    size: PtySize,
    commands: mpsc::Receiver<Input>,
    events: &async_channel::Sender<Output>,
) -> Result<portable_pty::ExitStatus> {
    let pair = native_pty_system().openpty(size)?;
    let mut reader = pair.master.try_clone_reader()?;
    let mut writer = pair.master.take_writer()?;
    if events.is_closed() {
        anyhow::bail!("취소됨");
    }
    let mut child = pair.slave.spawn_command(cmd)?;
    drop(pair.slave);
    let _ = events.send_blocking(Output::Ready);
    let output = events.clone();
    let pump = thread::spawn(move || {
        let mut buf = [0; 16384];
        while let Ok(n) = reader.read(&mut buf) {
            if n == 0
                || output
                    .send_blocking(Output::Data(buf[..n].to_vec()))
                    .is_err()
            {
                break;
            }
        }
    });
    // Keep blocking ConPTY writes, resizing and process shutdown off the UI thread.
    let status = loop {
        if let Some(status) = child.try_wait()? {
            break status;
        }
        match commands.recv_timeout(std::time::Duration::from_millis(120)) {
            Ok(Input::Resize(size)) => {
                let _ = pair.master.resize(size);
            }
            Ok(Input::Bytes(text)) if writer.write_all(text.as_bytes()).is_ok() => {}
            Err(mpsc::RecvTimeoutError::Timeout) => continue,
            _ => {
                let _ = child.kill();
                break child.wait()?;
            }
        }
    };
    drop(writer);
    drop(pair.master);
    let _ = pump.join();
    Ok(status)
}

#[derive(Default)]
pub(super) struct Replies(pub String);

impl vt100::Callbacks for Replies {
    fn unhandled_csi(
        &mut self,
        screen: &mut vt100::Screen,
        prefix: Option<u8>,
        _: Option<u8>,
        args: &[&[u16]],
        code: char,
    ) {
        match (
            prefix,
            code,
            args.first().and_then(|p| p.first()).copied().unwrap_or(0),
        ) {
            (None, 'n', 6) => {
                let (r, c) = screen.cursor_position();
                self.0.push_str(&format!("\x1b[{};{}R", r + 1, c + 1));
            }
            (None, 'n', 5) => self.0.push_str("\x1b[0n"),
            (None, 'c', 0) => self.0.push_str("\x1b[?1;2c"),
            (Some(b'>'), 'c', 0) => self.0.push_str("\x1b[>0;1;0c"),
            _ => {}
        }
    }

    fn unhandled_osc(&mut self, _: &mut vt100::Screen, args: &[&[u8]]) {
        match args {
            [b"10", b"?"] => self.0.push_str("\x1b]10;rgb:cccc/cccc/cccc\x1b\\"),
            [b"11", b"?"] => self.0.push_str("\x1b]11;rgb:0c0c/0c0c/0c0c\x1b\\"),
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{Input, Output, Profile, PtySize, Replies, Store, start};
    use std::{
        fs,
        time::{Duration, Instant},
    };

    #[test]
    fn interactive_shell_uses_workspace_and_accepts_input() {
        let root = std::env::temp_dir().join(format!("Smoke Todo 한글 {}", uuid::Uuid::new_v4()));
        let store = Store::open(root.clone()).unwrap();
        let shell = Profile::LOCAL.prepare(&store).unwrap();
        drop(store);
        let (tx, rx) = start(Profile::LOCAL, shell, PtySize::default());
        let mut parser = vt100::Parser::new_with_callbacks(
            vt100::Parser::DEFAULT_ROWS,
            vt100::Parser::DEFAULT_COLS,
            0,
            Replies::default(),
        );
        #[cfg(windows)]
        let cmd = "if (Test-Path database/work.sqlite) { Set-Content -Encoding Ascii terminal-ok (20 + 22) }\r";
        #[cfg(unix)]
        let cmd = "test -t 0 && test -t 1 && test -f database/work.sqlite && echo $((20+22)) > terminal-ok\r";
        let end = Instant::now() + Duration::from_secs(20);
        let marker = root.join("terminal-ok");
        let mut sent = false;
        let mut stopping = false;
        while Instant::now() < end {
            match rx.try_recv() {
                Ok(Output::Ready) => {
                    tx.send(Input::Resize(PtySize {
                        rows: 26,
                        cols: 96,
                        ..Default::default()
                    }))
                    .unwrap();
                }
                Ok(Output::Data(data)) => {
                    parser.process(&data);
                    let reply = std::mem::take(&mut parser.callbacks_mut().0);
                    if !reply.is_empty() {
                        let _ = tx.send(Input::Bytes(reply));
                    }
                    if !sent && !parser.screen().contents().trim().is_empty() {
                        tx.send(Input::Bytes(cmd.into())).unwrap();
                        sent = true;
                    }
                }
                Ok(Output::End(message)) => {
                    assert!(marker.exists(), "{message}: {}", parser.screen().contents());
                    assert_eq!(fs::read_to_string(marker).unwrap().trim(), "42");
                    let _ = fs::remove_dir_all(root);
                    return;
                }
                Err(_) => std::thread::sleep(Duration::from_millis(20)),
            }
            if sent && !stopping && marker.exists() {
                let _ = tx.send(Input::Bytes("exit\r".into()));
                stopping = true;
            }
        }
        panic!("PTY timeout: {}", parser.screen().contents());
    }
}
