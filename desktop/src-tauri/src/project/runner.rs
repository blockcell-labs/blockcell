use super::*;
use base64::{engine::general_purpose::STANDARD, Engine};
use rustix::process::{kill_process_group, Pid, Signal};
use std::{
    collections::VecDeque,
    os::fd::{AsRawFd, FromRawFd},
    os::unix::process::CommandExt,
    process::{Child, Command},
    thread,
    time::Duration,
};

const LOG_LIMIT: usize = 96 * 1024;

#[derive(Default)]
struct Log {
    bytes: VecDeque<u8>,
    end: u64,
}

fn open_terminal() -> Result<(File, File)> {
    let (mut master, mut slave) = (-1, -1);
    let mut size = libc::winsize {
        ws_row: 24,
        ws_col: 80,
        ws_xpixel: 0,
        ws_ypixel: 0,
    };
    if unsafe {
        libc::openpty(
            &mut master,
            &mut slave,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            &mut size,
        )
    } != 0
    {
        return Err(error(std::io::Error::last_os_error()));
    }
    let pair = unsafe { (File::from_raw_fd(master), File::from_raw_fd(slave)) };
    for handle in [&pair.0, &pair.1] {
        if unsafe { libc::fcntl(handle.as_raw_fd(), libc::F_SETFD, libc::FD_CLOEXEC) } < 0 {
            return Err(error(std::io::Error::last_os_error()));
        }
    }
    Ok(pair)
}

#[derive(Default)]
pub(super) struct Console {
    child: Option<Child>,
    log: Arc<Mutex<Log>>,
    session: String,
    master: Option<File>,
    input: Option<std::sync::mpsc::SyncSender<String>>,
    command: String,
    interactive: bool,
    code: Option<i32>,
    stopped: bool,
    drained: Arc<std::sync::atomic::AtomicBool>,
}

impl Console {
    fn poll(&mut self) -> Result<bool> {
        let Some(child) = self.child.as_mut() else {
            return Ok(false);
        };
        if let Some(status) = child.try_wait().map_err(error)? {
            self.code = status.code();
            self.child = None;
            self.input = None;
            self.master = None;
            return Ok(false);
        }
        Ok(true)
    }

    fn stop(&mut self) -> Result<()> {
        if !self.poll()? {
            return Ok(());
        }
        let child = self.child.as_mut().unwrap();
        let group = Pid::from_child(child);
        let foreground = self
            .master
            .as_ref()
            .and_then(|master| rustix::termios::tcgetpgrp(master).ok())
            .filter(|pid| *pid != group && *pid != rustix::process::getpgrp());
        if let Some(pid) = foreground {
            let _ = kill_process_group(pid, Signal::TERM);
        }
        kill_process_group(group, Signal::TERM).map_err(error)?;
        thread::sleep(Duration::from_millis(250));
        let _ = kill_process_group(group, Signal::KILL);
        child.wait().map_err(error)?;
        self.child = None;
        self.input = None;
        self.master = None;
        self.stopped = true;
        Ok(())
    }
}

impl Drop for Console {
    fn drop(&mut self) {
        let _ = self.stop();
    }
}

impl Project {
    pub(super) fn close(&self) {
        self.closed
            .store(true, std::sync::atomic::Ordering::Release);
        for slot in 0..self.runners.len() {
            let _ = self.stop_console(slot);
        }
    }

    pub(super) fn shell(&self, slot: usize) -> Result<()> {
        self.spawn_terminal(slot, None)
    }

    #[cfg(test)]
    pub(super) fn launch(&self, slot: usize, command: &str) -> Result<()> {
        if !self.trusted {
            return Err("只读项目不能自动运行命令".into());
        }
        self.spawn_terminal(slot, Some(command))
    }

    fn spawn_terminal(&self, slot: usize, command: Option<&str>) -> Result<()> {
        let original = self.handle.metadata().map_err(error)?;
        let current = self.root.symlink_metadata().map_err(error)?;
        if (original.dev(), original.ino()) != (current.dev(), current.ino()) {
            return Err("项目目录已变化，请重新打开".into());
        }
        let mut runner = self.runner(slot)?.lock().map_err(error)?;
        if self.closed.load(std::sync::atomic::Ordering::Acquire) {
            return Err("项目已关闭".into());
        }
        if runner.poll()? {
            return Err("请先停止当前命令".into());
        }
        let (master, slave) = open_terminal()?;
        let mut reader = master.try_clone().map_err(error)?;
        let mut writer = master.try_clone().map_err(error)?;
        let mut shell = Command::new("/bin/zsh");
        shell.env_clear();
        if command.is_none() {
            shell.env("PS1", "%1~ %# ");
        }
        if let Some(parent) = self.root.parent() {
            shell.env(
                "GIT_CEILING_DIRECTORIES",
                std::env::join_paths([parent]).map_err(error)?,
            );
        }
        let mut paths = std::env::split_paths(&std::env::var_os("PATH").unwrap_or_default())
            .filter(|path| path.is_absolute())
            .collect::<Vec<_>>();
        paths.extend(
            [
                "/usr/bin",
                "/bin",
                "/opt/homebrew/bin",
                "/usr/local/bin",
                "/usr/local/go/bin",
            ]
            .map(PathBuf::from),
        );
        if let Some(home) = dirs::home_dir() {
            paths.push(home.join(".cargo/bin"));
        }
        shell.env("PATH", std::env::join_paths(paths).map_err(error)?);
        for key in ["HOME", "TMPDIR", "LANG", "USER", "SHELL", "LC_ALL"] {
            if let Some(value) = std::env::var_os(key) {
                shell.env(key, value);
            }
        }
        unsafe {
            shell.pre_exec(|| {
                if libc::login_tty(0) != 0 {
                    return Err(std::io::Error::last_os_error());
                }
                Ok(())
            });
        }
        let child = shell
            .current_dir(&self.root)
            .args(match command {
                Some(command) => vec!["-f", "-c", command],
                None => vec!["-f", "-i"],
            })
            .env("TERM", "xterm-256color")
            .env("PYTHONUNBUFFERED", "1")
            .stdin(slave.try_clone().map_err(error)?)
            .stdout(slave.try_clone().map_err(error)?)
            .stderr(slave)
            .spawn()
            .map_err(error)?;
        drop(shell);
        runner.command = command.unwrap_or("zsh").into();
        runner.interactive = command.is_none();
        runner.code = None;
        runner.stopped = false;
        runner.child = Some(child);
        runner.master = Some(master);
        runner.session = Uuid::new_v4().to_string();
        let (sender, receiver) = std::sync::mpsc::sync_channel::<String>(32);
        runner.input = Some(sender);
        thread::spawn(move || {
            for input in receiver {
                if writer.write_all(input.as_bytes()).is_err() {
                    break;
                }
            }
        });
        runner.log = Arc::default();
        runner.drained = Arc::default();
        let log = runner.log.clone();
        let drained = runner.drained.clone();
        thread::spawn(move || {
            let mut buffer = [0; 8192];
            while let Ok(size) = reader.read(&mut buffer) {
                if size == 0 {
                    break;
                }
                let Ok(mut bytes) = log.lock() else { break };
                bytes.end += size as u64;
                bytes.bytes.extend(&buffer[..size]);
                let excess = bytes.bytes.len().saturating_sub(LOG_LIMIT);
                bytes.bytes.drain(..excess);
            }
            drained.store(true, std::sync::atomic::Ordering::Release);
        });
        let weak = Arc::downgrade(self.runner(slot)?);
        let generation = runner.log.clone();
        thread::spawn(move || loop {
            thread::sleep(Duration::from_millis(350));
            let Some(state) = weak.upgrade() else { break };
            let Ok(mut state) = state.lock() else { break };
            if !Arc::ptr_eq(&state.log, &generation) || !state.poll().unwrap_or(false) {
                break;
            }
        });
        Ok(())
    }

    #[cfg(test)]
    pub(super) fn console(&self, slot: usize) -> Result<Value> {
        self.console_since(slot, None)
    }

    pub(super) fn console_since(&self, slot: usize, cursor: Option<&str>) -> Result<Value> {
        let mut runner = self.runner(slot)?.lock().map_err(error)?;
        let running = runner.poll()?;
        let draining = !runner.command.is_empty()
            && !runner.drained.load(std::sync::atomic::Ordering::Acquire);
        let mut log = runner.log.lock().map_err(error)?;
        let end = log.end;
        if running && cursor.is_some_and(|value| value == format!("{}:{end}", runner.session)) {
            return Ok(Value::Null);
        }
        let bytes = log.bytes.make_contiguous();
        let output = String::from_utf8_lossy(bytes);
        Ok(
            json!({"running":running,"draining":draining,"output":output,"code":runner.code,"command":runner.command,"stopped":runner.stopped,"session":runner.session,"end":end,"bytes":STANDARD.encode(bytes)}),
        )
    }

    pub(super) fn pty_event(
        &self,
        slot: usize,
        session: &str,
        action: &str,
        value: &str,
    ) -> Result<Value> {
        let mut runner = self.runner(slot)?.lock().map_err(error)?;
        if session != runner.session || !runner.poll()? || value.len() > 16384 {
            return Err("终端已退出或输入过长".into());
        }
        match action {
            "input" => runner
                .input
                .as_ref()
                .ok_or("终端已关闭")?
                .try_send(value.into())
                .map_err(|_| "终端输入队列已满")?,
            "resize" => {
                let [cols, rows]: [u16; 2] = serde_json::from_str(value).map_err(error)?;
                let size = rustix::termios::Winsize {
                    ws_col: cols.clamp(2, 600),
                    ws_row: rows.clamp(1, 300),
                    ws_xpixel: 0,
                    ws_ypixel: 0,
                };
                rustix::termios::tcsetwinsize(runner.master.as_ref().ok_or("终端已关闭")?, size)
                    .map_err(error)?;
            }
            _ => return Err("无效终端操作".into()),
        }
        Ok(Value::Null)
    }

    pub(super) fn stop_console(&self, slot: usize) -> Result<()> {
        self.runner(slot)?.lock().map_err(error)?.stop()
    }

    fn runner(&self, slot: usize) -> Result<&Arc<Mutex<Console>>> {
        self.runners.get(slot).ok_or_else(|| "无效终端编号".into())
    }

    pub(super) fn console_has_command(&self) -> Result<bool> {
        for runner in &self.runners {
            let mut runner = runner.lock().map_err(error)?;
            if !runner.poll()? {
                continue;
            }
            if !runner.interactive
                || !runner
                    .master
                    .as_ref()
                    .and_then(|master| rustix::termios::tcgetpgrp(master).ok())
                    .is_some_and(|group| Some(group) == runner.child.as_ref().map(Pid::from_child))
            {
                return Ok(true);
            }
        }
        Ok(false)
    }

    pub(super) fn console_statuses(&self) -> Result<Vec<bool>> {
        self.runners
            .iter()
            .map(|runner| runner.lock().map_err(error)?.poll())
            .collect()
    }
}
