use crate::services::Integration;
use serde::{Deserialize, Serialize};
use std::{
    env, fs,
    io::Write,
    path::{Path, PathBuf},
    time::SystemTime,
};
use uuid::Uuid;
pub type Res<T> = Result<T, String>;
pub fn err(e: impl std::fmt::Display) -> String {
    e.to_string()
}
pub fn now() -> u64 {
    SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}
pub fn anchor() -> PathBuf {
    if let Some(dir) = env::var_os("STARISLE_HOME")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
    {
        return dir;
    }
    let base = env::var_os("XDG_DATA_HOME")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .unwrap_or_else(|| gtk::glib::home_dir().join(".local/share"));
    base.join("starisle")
}
#[derive(Default, Clone, Copy, PartialEq, Debug, Serialize, Deserialize)]
pub enum Runner {
    #[default]
    Native,
    Wine,
    Proton,
}
impl Runner {
    pub fn name(self) -> &'static str {
        match self {
            Self::Native => "Linux 原生",
            Self::Wine => "Wine",
            Self::Proton => "Proton",
        }
    }
    pub fn slug(self) -> &'static str {
        match self {
            Self::Native => "linux",
            Self::Wine => "wine",
            Self::Proton => "proton",
        }
    }
}
#[derive(Default, Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct Game {
    pub id: String,
    pub title: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub game_version: Option<crate::game_version::Version>,
    pub exe: PathBuf,
    pub engine: String,
    pub runner: Runner,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub last_good: Option<crate::runtimes::inventory::Choice>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub save_dir: Option<PathBuf>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub auto_keep: Option<u16>,
    pub cover: PathBuf,
    pub workdir: PathBuf,
    pub args: String,
    pub wine: String,
    pub umu: String,
    pub proton: String,
    pub prefix: PathBuf,
    pub favorite: bool,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub tags: Vec<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub collections: Vec<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub past_dirs: Vec<PathBuf>,
    pub last_play: u64,
    pub seconds: u64,
    pub sessions: u64,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub previous: Vec<Game>,
    pub origin: Option<(PathBuf, PathBuf)>,
    // Relative subdirectory and number of titles previewed in a split archive.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub package_member: Option<(PathBuf, usize)>,
    // Preserve the whole game through moves, including outer data directories.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub install_dir: Option<PathBuf>,
    // Only a live import can authorize removing a source. Never deserialize this.
    #[serde(skip)]
    pub incoming: Option<crate::storage::managed::Source>,
    pub integration: Integration,
    pub display: crate::display::Display,
}
impl Game {
    pub fn create(exe: PathBuf, title: String, engine: String, runner: Runner) -> Self {
        Self {
            id: Uuid::new_v4().to_string(),
            title,
            exe,
            engine,
            runner,
            ..Default::default()
        }
    }
    pub fn same_package(&self, other: &Self) -> bool {
        matches!((&self.origin,&other.origin),(Some((a,_)),Some((b,_))) if a==b)
            && !matches!((&self.package_member, &other.package_member), (Some((a,_)),Some((b,_))) if a != b)
    }
    pub fn same(&self, other: &Self) -> bool {
        self.exe == other.exe || self.exe.parent() == other.exe.parent() || self.same_package(other)
    }
}
#[derive(Default, Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub enum Connections {
    One,
    #[default]
    Two,
    Four,
}
impl Connections {
    pub fn count(self) -> u64 {
        match self {
            Self::One => 1,
            Self::Two => 2,
            Self::Four => 4,
        }
    }
}
#[derive(Default, Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct Config {
    pub download_connections: Connections,
    pub mirror: String,
    pub mirror_enabled: bool,
    pub disable_tray: bool,
    pub exit_on_close: bool,
    pub check_launcher_updates: bool,
    pub last_update_check: u64,
    pub last_launcher_version: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_dedup: Option<crate::storage::dedup::Outcome>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_component_change: Option<i64>,
    pub roots: Vec<crate::storage::Root>,
    pub prefer_wine: bool,
    pub wine: String,
    pub umu: String,
    pub proton: String,
    pub archive_dir: PathBuf,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub game_dir: Option<crate::storage::Root>,
}
impl Config {
    pub fn archives(&self, root: &Path) -> PathBuf {
        if let Some(target) = &self.game_dir {
            target.path.clone()
        } else if self.archive_dir.as_os_str().is_empty() {
            root.join("imports")
        } else {
            self.archive_dir.clone()
        }
    }
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct Library {
    pub version: u32,
    pub games: Vec<Game>,
    #[serde(skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub runtime_history: std::collections::BTreeMap<PathBuf, crate::runtimes::manage::History>,
    pub config: Config,
    #[serde(default = "crate::saves::Settings::legacy")]
    pub saves: crate::saves::Settings,
    pub list: bool,
    pub order: u32,
}
impl Default for Library {
    fn default() -> Self {
        Self {
            version: 2,
            games: vec![],
            runtime_history: Default::default(),
            config: Config::default(),
            saves: Default::default(),
            list: false,
            order: 0,
        }
    }
}
impl Library {
    pub fn load(root: &Path) -> Res<Self> {
        let path = root.join("library.json");
        let mut legacy = None;
        let mut lib: Library = match fs::read(&path) {
            Ok(data) => {
                let db = serde_json::from_slice(&data).map_err(err)?;
                if !data
                    .windows(b"\"mirror_enabled\"".len())
                    .any(|w| w == b"\"mirror_enabled\"")
                {
                    legacy = Some(data)
                }
                db
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Self::default(),
            Err(e) => return Err(err(e)),
        };
        let mut ids = std::collections::HashSet::new();
        if !matches!(lib.version, 1..=4)
            || lib
                .games
                .iter()
                .flat_map(|g| std::iter::once(g).chain(&g.previous))
                .any(|g| Uuid::parse_str(&g.id).is_err() || !ids.insert(&g.id))
        {
            return Err("游戏库版本不兼容或编号无效，原文件已保留。".into());
        }
        if let Some(bytes) = legacy {
            let copy = root.join("library.before-1.0.json");
            if !copy.try_exists().map_err(err)? {
                let mut f = fs::File::create_new(copy).map_err(err)?;
                f.write_all(&bytes)
                    .and_then(|_| f.sync_all())
                    .map_err(err)?;
            }
        }
        if lib.version == 1 {
            // Keep a byte-for-byte copy before saving any newly detected metadata.
            let backup = root.join("library.v1.json");
            if !backup.exists() {
                let tmp = root.join(format!("{}.tmp", Uuid::new_v4()));
                fs::copy(&path, &tmp)
                    .and_then(|_| fs::File::open(&tmp)?.sync_all())
                    .and_then(|_| fs::rename(tmp, backup))
                    .map_err(err)?;
            }
            lib.version = 2;
        }
        Ok(lib)
    }
    // Older builds must not rescan or forget a managed game's placeholder files.
    // Only opt in when the user has explicitly confirmed a reclaim operation.
    pub fn enable_sharing(&mut self, root: &Path) -> Res<()> {
        if self.version >= 3 {
            return Ok(());
        }
        let old = root.join("library.json");
        let backup = root.join("library.before-sharing.json");
        if !backup.try_exists().map_err(err)? {
            let mut f = fs::File::create_new(&backup).map_err(err)?;
            f.write_all(&fs::read(old).map_err(err)?)
                .and_then(|_| f.sync_all())
                .map_err(err)?;
        }
        let mut next = self.clone();
        next.version = 3;
        next.save(root)?;
        *self = next;
        fs::File::open(root).and_then(|f| f.sync_all()).map_err(err)
    }
    pub fn save(&self, root: &Path) -> Res<()> {
        crate::storage::data::ensure_active(root)?;
        fs::create_dir_all(root).map_err(err)?;
        let tmp = root.join(format!("{}.tmp", Uuid::new_v4()));
        let mut f = fs::File::create_new(&tmp).map_err(err)?;
        f.write_all(&serde_json::to_vec_pretty(self).map_err(err)?)
            .and_then(|_| f.sync_all())
            .and_then(|_| fs::rename(&tmp, root.join("library.json")))
            .and_then(|_| fs::File::open(root)?.sync_all())
            .map_err(err)
    }
}
