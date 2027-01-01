//! One outer package, one level of inner game archives. No recursive unpacking.
//! The private outer extraction is held only through launcher selection.
use super::*;
use crate::{
    catalog, sharing,
    storage::managed::{stamp, Stamp},
};

pub struct Bundle {
    pub file: PathBuf,
    pub members: Vec<PathBuf>,
    pub extras: bool,
    original: Stamp,
    incoming: Option<Source>,
}
pub struct Selection {
    pub split: bool,
    pub indices: Vec<usize>,
}
pub type Ready = BTreeMap<PathBuf, Prepared>;
struct Member {
    path: PathBuf,
    original: Stamp,
}
pub struct Prepared {
    source: Bundle,
    scratch: Staging,
    folders: BTreeMap<PathBuf, Member>,
    remaining: archive::Budget,
}
impl Prepared {
    pub fn extras(&self) -> bool {
        self.source.extras
    }
    pub fn member(&self, game: &Game) -> Option<&Path> {
        self.folders
            .get(&game.package_member.as_ref()?.0)
            .map(|m| m.path.as_path())
    }
    fn check(&self) -> Res<()> {
        self.source.check()?;
        if !self.scratch.current() {
            return Err("外层解压目录发生变化，请重新扫描。".into());
        }
        Ok(())
    }
    // Rebuild only selected installations on the final disk. No inner
    // compressed copies or scratch paths are committed to the game library.
    pub(super) fn expand(
        self,
        keys: &mut archive::Passwords,
        base: &Path,
        games: &mut Vec<Game>,
        incoming: &mut Option<Source>,
        errors: &mut Vec<String>,
    ) -> Res<Staging> {
        self.check()?;
        let file = &self.source.file;
        let target = if let Some(src) = incoming.as_ref() {
            src.before_extract(file)?;
            src.target().path.as_path()
        } else {
            base
        };
        let stage = archive::staging(file, target, incoming.is_some())?;
        let mut remaining = self.remaining;
        let mut accepted = vec![];
        for game in games.drain(..) {
            let (folder, count) = game.package_member.as_ref().ok_or("内层包信息缺失。")?;
            let member = self.folders.get(folder).ok_or("未知内层包。")?;
            let path = self.scratch.path.join(&member.path);
            let (outer, rel) = game.origin.as_ref().ok_or("内层包缺少来源。")?;
            let entry = rel.strip_prefix(folder).map_err(err)?;
            if outer != file
                || *count != self.source.members.len()
                || !catalog::safe(&self.scratch.path, &member.path)
                || stamp(&path)? != member.original
            {
                return Err("内层包已变化，请重新扫描。".into());
            }
            let mut inner = match keys.extract_with_budget(&path, &stage.path, true, &mut remaining)
            {
                Ok(stage) => stage,
                Err(e) if keys.cancelled => return Err(e),
                Err(e) => {
                    errors.push(format!("{} › {} · {e}", name(file), member.path.display()));
                    continue;
                }
            };
            if stamp(&path)? != member.original || !catalog::safe(&inner.path, entry) {
                return Err("内层包或启动程序发生变化，请重新扫描。".into());
            }
            sharing::rename(
                &inner.path,
                &stage.path.join(folder),
                libc::RENAME_NOREPLACE,
            )?;
            inner.keep();
            accepted.push(game);
        }
        if accepted.is_empty() {
            return Err("没有成功解压的内层游戏。".into());
        }
        self.check()?;
        if let Some(src) = incoming {
            if self.source.extras || accepted.len() != self.source.members.len() {
                src.preserve();
            }
            src.extracted(&stage)?;
        }
        *games = accepted;
        Ok(stage)
    }
}

impl Pending {
    // Do not expand the outer archive while listing a batch. Ordinary
    // launchers take precedence over zipped assets shipped with a game.
    pub(super) fn inspect_package(
        &mut self,
        file: &Path,
        incoming: &Option<Source>,
    ) -> Res<Option<Vec<Game>>> {
        let original = stamp(file)?;
        let entries = self.passwords.entries(file)?;
        let games = packed_games(file, &entries)?;
        if !games.is_empty() {
            return Ok(Some(games));
        }
        let mut members = entries
            .iter()
            .filter(|(p, _)| {
                is_pack(p)
                    && !p.iter().any(|s| {
                        s.to_string_lossy().starts_with('.') || s.eq_ignore_ascii_case("__MACOSX")
                    })
            })
            .map(|(p, _)| p.clone())
            .collect::<Vec<_>>();
        if members.is_empty() {
            return Ok(Some(games));
        }
        if members.len() > 5000 {
            return Err("内层包超过 5000 个，请分批导入。".into());
        }
        members.sort();
        let bundle = Bundle {
            file: file.to_owned(),
            extras: members.len() != entries.len(),
            members,
            original,
            incoming: incoming.clone(),
        };
        bundle.check()?;
        self.bundles.push(bundle);
        Ok(None)
    }

    pub fn open_bundles(mut self, selections: Vec<Selection>, base: &Path) -> Res<Self> {
        if selections.len() != self.bundles.len() {
            return Err("压缩包选择与预览不一致。".into());
        }
        self.batch = true;
        let mut count = self.groups.iter().map(|g| g.choices.len()).sum::<usize>();
        for (bundle, selection) in std::mem::take(&mut self.bundles)
            .into_iter()
            .zip(selections)
        {
            if selection.indices.is_empty() {
                self.skipped += 1;
                continue;
            }
            let filename = name(&bundle.file);
            let prepared = match bundle.open(&selection, base, &mut self.passwords) {
                Ok(p) => p,
                Err(e) if self.passwords.cancelled => return Err(e),
                Err(e) => {
                    self.errors.push(format!("{filename} · {e}"));
                    self.skipped += 1;
                    continue;
                }
            };
            let file = prepared.source.file.clone();
            let before = self.groups.len();
            for (folder, member) in &prepared.folders {
                let path = prepared.scratch.path.join(&member.path);
                let read = self.passwords.entries(&path).and_then(|entries| {
                    let games = packed_games(&path, &entries)?;
                    if games.is_empty() {
                        return Err(if entries.iter().any(|(p, _)| is_pack(p)) {
                            "内层包还包含压缩包。请解开一层后再导入。"
                        } else {
                            "未找到可用的启动程序。"
                        }
                        .into());
                    }
                    Ok(games)
                });
                let mut choices = match read {
                    Ok(games) => games,
                    Err(e) if self.passwords.cancelled => return Err(e),
                    Err(e) => {
                        self.errors
                            .push(format!("{filename} › {} · {e}", member.path.display()));
                        self.skipped += 1;
                        continue;
                    }
                };
                count += choices.len();
                if count > 5000 {
                    return Err("启动文件超过 5000 个，请分批扫描。".into());
                }
                for game in &mut choices {
                    let rel = folder.join(&game.origin.as_ref().unwrap().1);
                    game.exe = file.join(&rel);
                    game.origin = Some((file.clone(), rel));
                    game.package_member = Some((folder.clone(), prepared.source.members.len()));
                    if selection.split {
                        game.title = name(folder);
                        game.collections.push(stem(&file));
                    } else {
                        game.title = stem(&file);
                    }
                }
                self.add(file.clone(), choices, prepared.source.incoming.clone());
            }
            if self.groups.len() > before {
                self.prepared.insert(file, prepared);
            }
        }
        if self.groups.is_empty() {
            return Err(if self.errors.is_empty() {
                "没有选择游戏。".into()
            } else {
                self.errors.join("\n")
            });
        }
        self.groups
            .sort_by_cached_key(|g| (!g.multiple(), g.title().to_lowercase(), g.source.clone()));
        Ok(self)
    }
}

impl Bundle {
    fn check(&self) -> Res<()> {
        if stamp(&self.file)? != self.original
            || self.file.canonicalize().map_err(err)? != self.file
        {
            return Err("外层压缩包已更改，请重新扫描。".into());
        }
        if let Some(src) = &self.incoming {
            src.before_extract(&self.file)?;
        }
        Ok(())
    }
    fn open(
        self,
        selection: &Selection,
        base: &Path,
        keys: &mut archive::Passwords,
    ) -> Res<Prepared> {
        self.check()?;
        let selected = selection.indices.iter().copied().collect::<HashSet<_>>();
        if selected.len() != selection.indices.len()
            || selected.iter().any(|&i| i >= self.members.len())
            || !selection.split && selected.len() != 1
        {
            return Err("请重新选择要导入的内层包。".into());
        }
        let target = if let Some(src) = &self.incoming {
            src.target().path.as_path()
        } else {
            fs::create_dir_all(base).map_err(err)?;
            base
        };
        let mut remaining = archive::Budget::default();
        let scratch = keys.extract_with_budget(&self.file, target, true, &mut remaining)?;
        self.check()?;
        let mut folders = BTreeMap::new();
        let mut used = HashSet::new();
        for (idx, path) in self.members.iter().enumerate() {
            if !catalog::safe(&scratch.path, path) {
                return Err("找不到预览中的内层包。".into());
            }
            // Use a single normal component even for archives in different
            // folders with identical names. Stable across partial imports.
            let mut title = stem(path);
            if title.is_empty() || title.starts_with('.') {
                title = format!("游戏 {}", idx + 1);
            }
            while title.len() > 225 {
                title.pop();
            }
            let mut folder = title.clone();
            let mut suffix = 1;
            while !used.insert(folder.to_lowercase()) {
                suffix += 1;
                folder = format!("{title} ({suffix})");
            }
            if selected.contains(&idx) {
                folders.insert(
                    PathBuf::from(folder),
                    Member {
                        path: path.clone(),
                        original: stamp(&scratch.path.join(path))?,
                    },
                );
            }
        }
        Ok(Prepared {
            source: self,
            scratch,
            folders,
            remaining,
        })
    }
}
