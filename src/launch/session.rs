//! A separate subreaper per launch. UMU, gamescope and Wine can each start
//! new process groups. Only this helper's descendants are eligible to stop.
use super::*;
use std::{
    collections::HashSet,
    ffi::OsStr,
    io::{self, Read, Write},
    os::{
        fd::{AsFd, AsRawFd, FromRawFd, OwnedFd},
        unix::{ffi::OsStrExt, net::UnixStream, process::CommandExt},
    },
    time::{Duration, Instant},
};

const FLAG: &str = "--starisle-game-session";
const GRACE: Duration = Duration::from_secs(3);
const LIMIT: Duration = Duration::from_secs(9);
const TICK: Duration = Duration::from_millis(120);

pub(super) fn spawn(cmd: Command, g: &Game, log: fs::File, view: &mut Prepared) -> Res<Child> {
    // Unit tests run a libtest executable. The full release suite supplies
    // the real launcher too, including for its Wine and Proton fixtures.
    #[cfg(test)]
    let binary = match env::var_os("STARISLE_TEST_BINARY") {
        Some(bin) => bin,
        None => {
            return {
                let mut cmd = cmd;
                cmd.stdout(log.try_clone().map_err(err)?)
                    .stderr(log)
                    .spawn()
                    .map_err(err)
            }
        }
    };
    #[cfg(not(test))]
    let binary = "/proc/self/exe";
    let (mut control, peer) = UnixStream::pair().map_err(err)?;
    let mut outer = Command::new(binary);
    outer
        .arg(FLAG)
        .arg(if g.runner == Runner::Native {
            OsStr::new("")
        } else {
            g.exe.file_name().ok_or("启动文件名无效")?
        })
        .arg(cmd.get_program())
        .args(cmd.get_args())
        .process_group(0);
    if let Some(cwd) = cmd.get_current_dir() {
        outer.current_dir(cwd);
    }
    for (name, value) in cmd.get_envs() {
        if let Some(value) = value {
            outer.env(name, value);
        } else {
            outer.env_remove(name);
        }
    }
    let mut child = outer
        .stdin(Stdio::from(OwnedFd::from(peer)))
        .stdout(log.try_clone().map_err(err)?)
        .stderr(log)
        .spawn()
        .map_err(err)?;
    drop(outer);
    let mut ack = [0u8];
    if control.read_exact(&mut ack).is_err() || ack[0] != b'R' {
        let _ = child.wait();
        return Err("运行环境未能启动，请查看本次启动日志。".into());
    }
    view.control = Some(control);
    Ok(child)
}

pub fn request(socket: &UnixStream, force: bool, shared: bool) -> io::Result<()> {
    let mut writer = socket;
    writer.write_all(&[match (force, shared) {
        (false, false) => b'S',
        (true, false) => b'K',
        (false, true) => b's',
        (true, true) => b'k',
    }])
}

pub fn supervise() -> Option<u8> {
    let mut args = env::args_os().skip(1);
    if args.next().as_deref() != Some(OsStr::new(FLAG)) {
        return None;
    }
    Some(match run(args) {
        Ok(code) => code,
        Err(e) => {
            eprintln!("星屿 · 游戏进程管理失败，{e}");
            1
        }
    })
}

fn run(mut args: impl Iterator<Item = std::ffi::OsString>) -> io::Result<u8> {
    let invalid = || io::Error::other("无效的游戏会话");
    let target = args.next().ok_or_else(invalid)?;
    let program = args.next().ok_or_else(invalid)?;
    let mut peer = UnixStream::from(io::stdin().as_fd().try_clone_to_owned()?);
    peer.peer_addr()?;
    peer.set_nonblocking(true)?;
    // SAFETY: this is a fresh process, before GTK or any worker threads.
    // Only reparent orphaned descendants of this one game, never the GUI.
    if unsafe { libc::prctl(libc::PR_SET_CHILD_SUBREAPER, 1, 0, 0, 0) } != 0 {
        return Err(io::Error::last_os_error());
    }
    let child = Command::new(program)
        .args(args)
        .stdin(Stdio::null())
        .spawn()?;
    let runner = child.id() as i32;
    drop(child); // waitpid below reaps both the runner and adopted children.
    let mut connected = peer.write_all(b"R").is_ok();
    let mut stop: Option<Stop> = None;
    let mut result = None;
    let mut services_since = None;
    loop {
        if reap(runner, &mut result)? {
            return Ok(result.unwrap_or(1));
        }
        // A shared Wine server can outlive the first game indefinitely.
        // When its runner has already exited, leave the server running and
        // finish accounting for that game only. Never signal those services.
        if let Some(code) = result {
            if !target.is_empty() && only_wine_services(&target) {
                if services_since.get_or_insert_with(Instant::now).elapsed()
                    >= Duration::from_millis(480)
                {
                    return Ok(code);
                }
                std::thread::sleep(TICK);
                continue;
            }
            services_since = None;
        }
        if connected {
            let mut buf = [0u8];
            match peer.read(&mut buf) {
                Ok(1) => {
                    if let Some(next) = Stop::new(buf[0]) {
                        stop = Some(next);
                    }
                }
                Err(e)
                    if matches!(
                        e.kind(),
                        io::ErrorKind::WouldBlock | io::ErrorKind::Interrupted
                    ) => {}
                _ => connected = false, // losing the GUI must not kill a game
            }
        }
        if let Some(state) = &mut stop {
            if state.since.elapsed() >= LIMIT {
                eprintln!("星屿 · 无法安全结束剩余进程，已停止发送信号。");
                stop = None;
            } else {
                state.tick(&target);
            }
        }
        std::thread::sleep(TICK);
    }
}

fn reap(runner: i32, result: &mut Option<u8>) -> io::Result<bool> {
    loop {
        let mut status = 0;
        // SAFETY: valid writable status, in the dedicated session process.
        let pid = unsafe { libc::waitpid(-1, &mut status, libc::WNOHANG) };
        if pid == 0 {
            return Ok(false);
        }
        if pid < 0 {
            let e = io::Error::last_os_error();
            if e.kind() == io::ErrorKind::Interrupted {
                continue;
            }
            if e.raw_os_error() == Some(libc::ECHILD) {
                return Ok(true);
            }
            return Err(e);
        }
        if pid == runner {
            *result = Some(if libc::WIFEXITED(status) {
                libc::WEXITSTATUS(status) as u8
            } else {
                1
            });
        }
    }
}

// Enumerate only the subtree, including children started by secondary
// threads. Linux reparents double-forked descendants to this subreaper.
fn descendants() -> Vec<i32> {
    let root = std::process::id() as i32;
    let mut todo = vec![root];
    let mut seen = HashSet::from([root]);
    let mut found = Vec::new();
    while let Some(pid) = todo.pop() {
        let Ok(tasks) = fs::read_dir(format!("/proc/{pid}/task")) else {
            continue;
        };
        for task in tasks.flatten() {
            let Ok(list) = fs::read_to_string(task.path().join("children")) else {
                continue;
            };
            for child in list
                .split_ascii_whitespace()
                .filter_map(|v| v.parse::<i32>().ok())
            {
                if child > 1 && seen.insert(child) {
                    todo.push(child);
                    found.push(child);
                }
            }
        }
    }
    found.reverse();
    found
}

fn belongs(mut pid: i32) -> bool {
    let root = std::process::id() as i32;
    for _ in 0..256 {
        if pid <= 1 || pid == root {
            return false;
        }
        let Ok(status) = fs::read(format!("/proc/{pid}/status")) else {
            return false;
        };
        let Some(parent) = String::from_utf8_lossy(&status)
            .lines()
            .find_map(|s| s.strip_prefix("PPid:")?.trim().parse().ok())
        else {
            return false;
        };
        if parent == root {
            return true;
        }
        pid = parent;
    }
    false
}

fn process_name(pid: i32) -> Option<Vec<u8>> {
    let mut name = fs::read(format!("/proc/{pid}/comm")).ok()?;
    if name.last() == Some(&b'\n') {
        name.pop();
    }
    Some(name)
}

fn matches_exe(name: &[u8], exe: &OsStr) -> bool {
    let exe = exe.as_bytes();
    name.eq_ignore_ascii_case(&exe[..exe.len().min(15)])
}

fn is_target(pid: i32, exe: &OsStr) -> bool {
    process_name(pid).is_some_and(|name| matches_exe(&name, exe))
}

fn only_wine_services(exe: &OsStr) -> bool {
    let children = descendants();
    !children.is_empty()
        && children.into_iter().all(|pid| {
            process_name(pid).is_some_and(|name| {
                !matches_exe(&name, exe)
                    && matches!(
                        name.as_slice(),
                        b"wineserver"
                            | b"wineserver64"
                            | b"services.exe"
                            | b"winedevice.exe"
                            | b"plugplay.exe"
                            | b"svchost.exe"
                            | b"rpcss.exe"
                            | b"explorer.exe"
                            | b"conhost.exe"
                            | b"wineboot.exe"
                            | b"tabtip.exe"
                    )
            })
        })
}

// Pin before checking ancestry, then signal the same kernel object. An
// exited/recycled PID cannot redirect a stop to a different running game.
fn send(pid: i32, signal: i32, only: Option<&OsStr>) -> io::Result<()> {
    // SAFETY: pidfd_open accepts an integer PID and zero flags.
    let raw = unsafe { libc::syscall(libc::SYS_pidfd_open, pid, 0u32) };
    if raw < 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: the successful syscall returned a new descriptor owned here.
    let fd = unsafe { OwnedFd::from_raw_fd(raw as i32) };
    if !belongs(pid) || only.is_some_and(|exe| !is_target(pid, exe)) {
        return Err(io::Error::other("进程归属发生变化"));
    }
    // SAFETY: live pidfd and no user-supplied siginfo.
    if unsafe {
        libc::syscall(
            libc::SYS_pidfd_send_signal,
            fd.as_raw_fd(),
            signal,
            std::ptr::null::<libc::siginfo_t>(),
            0u32,
        )
    } < 0
    {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

struct Stop {
    since: Instant,
    force: bool,
    shared: bool,
    target_seen: bool,
    term_sent: HashSet<i32>,
}
impl Stop {
    fn new(action: u8) -> Option<Self> {
        matches!(action, b'S' | b'K' | b's' | b'k').then(|| Self {
            since: Instant::now(),
            force: action.eq_ignore_ascii_case(&b'K'),
            shared: action.is_ascii_lowercase(),
            target_seen: false,
            term_sent: HashSet::new(),
        })
    }
    fn tick(&mut self, target: &OsStr) {
        let elapsed = self.since.elapsed();
        // Give Wine/Proton a chance to flush and exit when the game dies.
        // Never tear down supporting services on a shared prefix.
        let children = descendants();
        if !target.is_empty() && !self.target_seen {
            self.target_seen = children.iter().any(|&pid| is_target(pid, target));
        }
        let force = self.force || elapsed >= GRACE;
        let delay = if self.force { Duration::ZERO } else { GRACE };
        let target_only =
            self.shared || (self.target_seen && elapsed < delay + Duration::from_secs(2));
        for pid in children {
            if target_only && !is_target(pid, target) {
                continue;
            }
            if !force && self.term_sent.contains(&pid) {
                continue;
            }
            let signal = if force { libc::SIGKILL } else { libc::SIGTERM };
            if send(pid, signal, target_only.then_some(target)).is_ok() && !force {
                self.term_sent.insert(pid);
            }
        }
    }
}
