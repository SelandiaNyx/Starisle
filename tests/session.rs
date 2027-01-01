//! Exercise the installed binary's private, per-game control channel on Linux.
use std::{
    fs,
    io::{Read, Write},
    os::{fd::OwnedFd, unix::net::UnixStream},
    path::PathBuf,
    process::{Child, Command, ExitStatus, Stdio},
    thread::sleep,
    time::{Duration, Instant},
};

const STEP: Duration = Duration::from_millis(25);

struct Game {
    dir: PathBuf,
    child: Child,
    control: UnixStream,
}

impl Game {
    fn start(exe: &str, script: &str) -> Self {
        let dir = std::env::temp_dir().join(uuid::Uuid::new_v4().to_string());
        fs::create_dir(&dir).unwrap();
        let (control, peer) = UnixStream::pair().unwrap();
        let child = Command::new(env!("CARGO_BIN_EXE_starisle"))
            .args(["--starisle-game-session", exe, "/bin/bash", "-c", script])
            .current_dir(&dir)
            .stdin(Stdio::from(OwnedFd::from(peer)))
            .stdout(Stdio::null())
            .spawn()
            .unwrap();
        let mut game = Self {
            dir,
            control,
            child,
        };
        game.control
            .set_read_timeout(Some(Duration::from_secs(4)))
            .unwrap();
        let mut ack = [0];
        game.control.read_exact(&mut ack).unwrap();
        assert_eq!(ack, [b'R']);
        game
    }
    fn send(&mut self, action: u8) {
        self.control.write_all(&[action]).unwrap();
    }
    fn read(&mut self, file: &str) -> String {
        let start = Instant::now();
        loop {
            if let Ok(content) = fs::read_to_string(self.dir.join(file)) {
                if !content.trim().is_empty() {
                    return content.trim().into();
                }
            }
            assert!(start.elapsed().as_secs() < 5, "no {file} from test session");
            sleep(STEP);
        }
    }
    fn running(&mut self) -> bool {
        self.child.try_wait().unwrap().is_none()
    }
    fn wait(&mut self) -> ExitStatus {
        let start = Instant::now();
        loop {
            if let Some(status) = self.child.try_wait().unwrap() {
                return status;
            }
            assert!(start.elapsed().as_secs() < 8, "test session hung");
            sleep(STEP);
        }
    }
}

impl Drop for Game {
    fn drop(&mut self) {
        let _ = self.control.write_all(b"K");
        let _ = self.child.wait();
        let _ = fs::remove_dir_all(&self.dir);
    }
}

const STUCK: &str = "trap '' TERM; echo $$ > pid; exec sleep 20";

#[test]
fn force_is_limited_to_one_of_two_identical_games() {
    let mut a = Game::start("", STUCK);
    let mut b = Game::start("", STUCK);
    let p = a.read("pid");
    let q = b.read("pid");
    a.send(b'K');
    assert!(!a.wait().success());
    assert!(!std::path::Path::new(&format!("/proc/{p}")).exists());
    assert!(b.running() && std::path::Path::new(&format!("/proc/{q}")).exists());
    b.send(b'K');
    b.wait();
}

#[test]
fn graceful_stop_allows_final_write() {
    let mut game = Game::start("", "trap 'echo done > save; exit 0' TERM; echo yes > ready; for i in {1..200}; do sleep 0.1; done");
    game.read("ready");
    game.send(b'S');
    assert!(game.wait().success());
    assert_eq!(game.read("save"), "done");
}

#[test]
fn escalates_only_after_grace_period() {
    let mut game = Game::start("", STUCK);
    game.read("pid");
    let start = Instant::now();
    game.send(b'S');
    assert!(!game.wait().success());
    assert!(start.elapsed() >= Duration::from_secs(3));
}

#[test]
fn follows_orphan_after_setsid_and_wrapper_exit() {
    let mut game = Game::start(
        "",
        "setsid /bin/sh -c 'echo $$ > pid; exec sleep 20' & exit 0",
    );
    let pid = game.read("pid");
    sleep(Duration::from_millis(300));
    assert!(game.running());
    game.send(b'K');
    assert!(game.wait().success());
    assert!(!std::path::Path::new(&format!("/proc/{pid}")).exists());
}

#[test]
fn shared_prefix_preserves_other_services() {
    let mut game = Game::start("Game.exe", "cp /usr/bin/sleep Game.exe; ./Game.exe 20 & g=$!; sleep 20 & s=$!; echo $s > service; wait $g; echo gone > result; wait $s");
    let service = game.read("service");
    game.send(b'k');
    assert_eq!(game.read("result"), "gone");
    assert!(game.running() && std::path::Path::new(&format!("/proc/{service}")).exists());
    game.send(b'K');
    game.wait();
}

#[test]
fn losing_gui_does_not_stop_game_or_mask_exit_code() {
    let mut game = Game::start("", "sleep 0.4; exit 23");
    game.control.shutdown(std::net::Shutdown::Both).unwrap();
    assert_eq!(game.wait().code(), Some(23));
}

#[test]
fn shared_server_does_not_extend_play_time() {
    let mut game = Game::start(
        "Game.exe",
        "cp /usr/bin/sleep wineserver; ./wineserver 2 & echo $! > service; exit 0",
    );
    let service = game.read("service");
    assert!(game.wait().success());
    assert!(std::path::Path::new(&format!("/proc/{service}")).exists());
}
