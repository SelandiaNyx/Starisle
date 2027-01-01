//! One view of system, third-party, custom and Starisle runners. Ownership
//! is derived from the installation root, never from the name of a build.
use super::{Family, Kind, ALL};
use crate::{launch, model::*};
use std::{
    collections::HashMap,
    path::{Path, PathBuf},
};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Local {
    pub family: Family,
    pub label: String,
    pub path: PathBuf,
    pub source: &'static str,
    pub owned: Option<Kind>,
}
fn identity(p: &Path) -> PathBuf {
    p.canonicalize().unwrap_or_else(|_| p.to_owned())
}
fn name(p: &Path) -> String {
    p.file_name()
        .unwrap_or_default()
        .to_string_lossy()
        .into_owned()
}
fn valid(f: Family, path: &Path) -> bool {
    if f == Family::Proton {
        launch::executable(&path.join("proton"))
    } else {
        launch::executable(path)
    }
}
pub fn proton_dirs() -> Vec<(&'static str, PathBuf)> {
    let data = gtk::glib::user_data_dir();
    let home = gtk::glib::home_dir();
    vec![
        ("Steam", data.join("Steam/compatibilitytools.d")),
        ("UMU", data.join("umu/compatibilitytools")),
        ("Steam", data.join("Steam/steamapps/common")),
        ("Steam", home.join(".steam/root/compatibilitytools.d")),
        (
            "Flatpak",
            home.join(".var/app/com.valvesoftware.Steam/data/Steam/compatibilitytools.d"),
        ),
        (
            "Flatpak",
            home.join(".var/app/com.valvesoftware.Steam/data/Steam/steamapps/common"),
        ),
        ("Lutris", data.join("lutris/runners/proton")),
        ("Heroic", home.join(".config/heroic/tools/proton")),
        (
            "系统",
            PathBuf::from("/usr/share/steam/compatibilitytools.d"),
        ),
    ]
}
pub fn proton_choices(root: &Path) -> Vec<Local> {
    let mut rows = Vec::new();
    for (source, dir) in proton_dirs() {
        for p in launch::installed_in(&dir, "proton") {
            push(&mut rows, Family::Proton, &p, name(&p), source, None)
        }
    }
    for kind in ALL
        .into_iter()
        .chain([Kind::Local])
        .filter(|k| k.family() == Family::Proton)
    {
        for p in kind.installed(root) {
            push(
                &mut rows,
                Family::Proton,
                &p,
                name(&p),
                if kind == Kind::Local {
                    "本地导入"
                } else {
                    "星屿"
                },
                Some(kind),
            )
        }
    }
    rows
}
fn push(
    rows: &mut Vec<Local>,
    family: Family,
    path: &Path,
    label: String,
    source: &'static str,
    owned: Option<Kind>,
) {
    if !path.is_absolute() || !valid(family, path) {
        return;
    }
    let key = identity(path);
    if let Some(row) = rows
        .iter_mut()
        .find(|x| x.family == family && identity(&x.path) == key)
    {
        if owned.is_some() {
            row.owned = owned;
            row.source = source;
            row.path = path.to_owned();
            row.label = label
        }
        return;
    }
    rows.push(Local {
        family,
        path: path.to_owned(),
        source,
        label,
        owned,
    });
}
pub fn discover(root: &Path, db: &Library) -> Vec<Local> {
    let mut rows = proton_choices(root);
    for kind in ALL.into_iter().filter(|k| k.family() != Family::Proton) {
        for dir in kind.installed(root) {
            let family = kind.family();
            push(
                &mut rows,
                family,
                &family.setting(&dir),
                name(&dir),
                "星屿",
                Some(kind),
            );
        }
    }
    let data = gtk::glib::user_data_dir();
    for (src, parent) in [
        ("Lutris", data.join("lutris/runners/wine")),
        (
            "Heroic",
            gtk::glib::home_dir().join(".config/heroic/tools/wine"),
        ),
    ] {
        for dir in launch::installed_in(&parent, "bin/wine") {
            push(
                &mut rows,
                Family::Wine,
                &dir.join("bin/wine"),
                name(&dir),
                src,
                None,
            );
        }
    }
    push(
        &mut rows,
        Family::Umu,
        &data.join("lutris/runtime/umu/umu-run"),
        "umu-run".into(),
        "Lutris",
        None,
    );
    for (family, bin) in [(Family::Wine, "wine"), (Family::Umu, "umu-run")] {
        if let Some(p) = launch::find(bin) {
            push(&mut rows, family, &p, bin.to_string(), "系统", None)
        }
    }
    for f in [Family::Proton, Family::Wine, Family::Umu] {
        let values =
            std::iter::once(f.configured(&db.config)).chain(db.games.iter().map(|g| match f {
                Family::Proton => &g.proton[..],
                Family::Wine => &g.wine[..],
                Family::Umu => &g.umu[..],
            }));
        for raw in values.filter(|v| v.starts_with('/')) {
            let p = Path::new(raw);
            push(&mut rows, f, p, name(p), "自定义", None)
        }
    }
    rows
}

#[derive(Clone, Debug, Default, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct Choice {
    pub runner: Runner,
    pub proton: String,
    pub wine: String,
    pub umu: String,
}
fn resolve_program(raw: &str, default: &str) -> String {
    let bin = if raw.trim().is_empty() {
        default
    } else {
        raw.trim()
    };
    launch::find(bin)
        .map(|p| p.to_string_lossy().into_owned())
        .unwrap_or_else(|| bin.to_string())
}
fn proton(raw: &str) -> String {
    if raw.trim().is_empty() {
        launch::installed_proton()
            .first()
            .map(|p| p.to_string_lossy().into_owned())
            .unwrap_or_default()
    } else {
        raw.trim().into()
    }
}
impl Choice {
    pub fn defaults(c: &Config) -> Self {
        Self {
            runner: Runner::Native,
            proton: proton(&c.proton),
            wine: resolve_program(&c.wine, "wine"),
            umu: resolve_program(&c.umu, "umu-run"),
        }
    }
    pub fn for_game(g: &Game, defaults: &Self) -> Self {
        let mut selected = Self {
            runner: g.runner,
            ..Default::default()
        };
        match g.runner {
            Runner::Native => {}
            Runner::Wine => {
                selected.wine = if g.wine.trim().is_empty() {
                    defaults.wine.clone()
                } else {
                    resolve_program(&g.wine, "wine")
                }
            }
            Runner::Proton => {
                selected.proton = if g.proton.trim().is_empty() {
                    defaults.proton.clone()
                } else {
                    g.proton.trim().into()
                };
                selected.umu = if g.umu.trim().is_empty() {
                    defaults.umu.clone()
                } else {
                    resolve_program(&g.umu, "umu-run")
                }
            }
        }
        selected
    }
    pub fn get(&self, f: Family) -> &str {
        match f {
            Family::Proton => &self.proton,
            Family::Wine => &self.wine,
            Family::Umu => &self.umu,
        }
    }
    pub fn apply(&self, g: &mut Game) {
        g.runner = self.runner;
        match self.runner {
            Runner::Proton => {
                g.proton = self.proton.clone();
                g.umu = self.umu.clone()
            }
            Runner::Wine => g.wine = self.wine.clone(),
            Runner::Native => {}
        }
    }
    pub fn available(&self) -> bool {
        match self.runner {
            Runner::Native => false,
            Runner::Wine => launch::find(&self.wine).is_some(),
            Runner::Proton => {
                launch::find(&self.umu).is_some()
                    && Path::new(&self.proton).is_absolute()
                    && launch::executable(&Path::new(&self.proton).join("proton"))
            }
        }
    }
}
#[derive(Default)]
pub struct Usage {
    pub default: bool,
    pub games: Vec<String>,
    pub pinned: usize,
    pub protected: usize,
    pub running: usize,
}
impl Usage {
    pub fn blocked(&self) -> bool {
        self.default || !self.games.is_empty() || self.protected > 0 || self.running > 0
    }
}
impl Local {
    pub(super) fn matches(&self, raw: &str) -> bool {
        let raw = raw.trim();
        if raw.is_empty() {
            return false;
        }
        let p = Path::new(raw);
        if !p.is_absolute() {
            return if self.family == Family::Proton {
                raw == self.label
            } else {
                launch::find(raw).is_some_and(|bin| identity(&bin) == identity(&self.path))
            };
        }
        p == self.path
            || identity(p) == identity(&self.path)
            || self.owned.is_some()
                && self
                    .bundle_root()
                    .is_some_and(|dir| p.starts_with(dir) || identity(p).starts_with(identity(dir)))
    }
    pub fn is_default(&self, defaults: &Choice) -> bool {
        self.matches(defaults.get(self.family))
    }
    pub fn usage(&self, db: &Library, defaults: &Choice, live: &HashMap<String, Choice>) -> Usage {
        let mut u = Usage {
            default: self.is_default(defaults),
            ..Usage::default()
        };
        for g in &db.games {
            let chosen = Choice::for_game(g, defaults);
            let explicit = |g: &Game| {
                self.matches(match self.family {
                    Family::Proton => &g.proton,
                    Family::Wine => &g.wine,
                    Family::Umu => &g.umu,
                })
            };
            if self.matches(chosen.get(self.family)) {
                u.games.push(g.display_title());
                u.pinned += usize::from(explicit(g));
            } else if explicit(g) {
                u.protected += 1
            }
            for prev in std::iter::once(g).chain(&g.previous) {
                if prev
                    .last_good
                    .as_ref()
                    .is_some_and(|c| self.matches(c.get(self.family)))
                {
                    u.protected += 1
                }
            }
            u.protected += g.previous.iter().filter(|old| explicit(old)).count()
        }
        u.running = live
            .values()
            .filter(|c| self.matches(c.get(self.family)))
            .count();
        u
    }
    pub fn same_release(&self, kind: Kind, label: &str) -> bool {
        self.family == kind.family()
            && self
                .label
                .trim_end_matches("-x86_64")
                .eq_ignore_ascii_case(label)
    }
    pub fn removable_dir(
        &self,
        root: &Path,
        db: &Library,
        live: &HashMap<String, Choice>,
    ) -> Res<PathBuf> {
        let k = self.owned.ok_or("只能移除星屿安装的版本。")?;
        if self
            .usage(db, &Choice::defaults(&db.config), live)
            .blocked()
        {
            return Err("仍被默认设置、游戏、历史版本或运行中的会话使用。".into());
        }
        let path = k.folder(root).join(&self.label);
        if k.family() != self.family
            || path.parent() != Some(k.folder(root).as_path())
            || k.family().setting(&path) != self.path
            || !k.installed(root).contains(&path)
            || path.canonicalize().map_err(err)?
                != root
                    .canonicalize()
                    .map_err(err)?
                    .join("runners")
                    .join(k.name())
                    .join(&self.label)
        {
            return Err("目录发生变化或包含链接，已停止移除。".into());
        }
        Ok(path)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::runtimes::Stage;
    use std::{
        fs,
        os::unix::fs::{symlink, PermissionsExt},
    };
    fn fixture() -> (Stage, Local) {
        let root = Stage(
            std::env::temp_dir().join(format!("starisle-inventory-{}", uuid::Uuid::new_v4())),
        );
        let path = Kind::Dw.folder(&root.0).join("dwproton-11.0-2");
        fs::create_dir_all(&path).unwrap();
        for name in ["proton", "umu-run"] {
            let file = path.join(name);
            fs::write(&file, b"fixture").unwrap();
            fs::set_permissions(file, fs::Permissions::from_mode(0o755)).unwrap()
        }
        (
            root,
            Local {
                family: Family::Proton,
                label: name(&path),
                path,
                source: "星屿",
                owned: Some(Kind::Dw),
            },
        )
    }
    #[test]
    fn usage_respects_default_overrides_and_aliases() {
        let (root, item) = fixture();
        let alias = root.0.join("alias");
        symlink(&item.path, &alias).unwrap();
        let pin = alias.display().to_string();
        let mut db = Library::default();
        db.config.proton = item.path.display().to_string();
        db.games = vec![
            Game {
                runner: Runner::Proton,
                title: "follow".into(),
                ..Default::default()
            },
            Game {
                runner: Runner::Proton,
                title: "pinned".into(),
                proton: pin,
                ..Default::default()
            },
            Game {
                runner: Runner::Wine,
                title: "wine".into(),
                ..Default::default()
            },
        ];
        let live = HashMap::new();
        let u = item.usage(&db, &Choice::defaults(&db.config), &live);
        assert_eq!(u.games, ["follow", "pinned"]);
        assert_eq!(u.pinned, 1);
        assert!(u.default);
        db.config.proton = "/another-build".into();
        let u = item.usage(&db, &Choice::defaults(&db.config), &live);
        assert_eq!(u.games, ["pinned"]);
        assert!(!u.default);
        assert!(item.removable_dir(&root.0, &db, &live).is_err());
        let mut rows = vec![];
        push(
            &mut rows,
            Family::Proton,
            &alias,
            "alias".into(),
            "Steam",
            None,
        );
        push(
            &mut rows,
            Family::Proton,
            &item.path,
            item.label.clone(),
            "星屿",
            item.owned,
        );
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].owned, item.owned);
    }
    #[test]
    fn guard_checks_references_before_trash_and_rejects_links() {
        let (root, mut item) = fixture();
        let mut db = Library::default();
        let mut live = HashMap::new();
        let path = item.path.display().to_string();
        db.config.proton = path.clone();
        assert!(item.removable_dir(&root.0, &db, &live).is_err());
        db.config.proton = "/other".into();
        assert_eq!(item.removable_dir(&root.0, &db, &live).unwrap(), item.path);
        let g = Game {
            runner: Runner::Proton,
            proton: path.clone(),
            ..Default::default()
        };
        let snapshot = Choice::for_game(&g, &Choice::defaults(&db.config));
        live.insert("active".to_string(), snapshot.clone());
        assert!(item.removable_dir(&root.0, &db, &live).is_err());
        live.clear();
        db.games.push(Game {
            previous: vec![g],
            ..Default::default()
        });
        assert!(item.removable_dir(&root.0, &db, &live).is_err());
        db.games[0].previous.clear();
        db.games[0].last_good = Some(snapshot);
        assert!(item.removable_dir(&root.0, &db, &live).is_err());
        db.games.clear();
        item.owned = None;
        assert!(item.removable_dir(&root.0, &db, &live).is_err());
        item.owned = Some(Kind::Dw);
        let other = root.0.join("moved");
        fs::rename(&item.path, &other).unwrap();
        symlink(&other, &item.path).unwrap();
        assert!(item.removable_dir(&root.0, &db, &live).is_err());
        assert!(other.join("proton").is_file());
    }
    #[test]
    fn snapshot_pins_both_proton_and_launcher() {
        let (_root, item) = fixture();
        let defaults = Choice {
            proton: item.path.display().to_string(),
            umu: item.path.join("umu-run").display().to_string(),
            ..Default::default()
        };
        let mut g = Game {
            runner: Runner::Proton,
            ..Default::default()
        };
        let chosen = Choice::for_game(&g, &defaults);
        assert!(chosen.available());
        chosen.apply(&mut g);
        assert_eq!(g.proton, defaults.proton);
        assert_eq!(g.umu, defaults.umu);
        fs::remove_file(&g.umu).unwrap();
        assert!(!chosen.available());
    }
}
