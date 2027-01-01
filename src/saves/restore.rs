//! All bytes are staged beside their eventual targets before the first swap.
//! Exchange keeps the old file available for rollback until the whole set passes.
use super::*;
use crate::sharing::rename;
use std::collections::HashMap;

struct Swap {
    target: PathBuf,
    stage: PathBuf,
    previous: Option<Blob>,
    replacement: Blob,
    applied: bool,
}
#[derive(Default)]
struct Restore {
    swaps: Vec<Swap>,
    dirs: Vec<PathBuf>,
    committed: bool,
}
impl Drop for Restore {
    fn drop(&mut self) {
        for item in self.swaps.iter().rev() {
            if item.applied && !self.committed {
                if catalog::check_blob(&item.target, &item.replacement).is_err() {
                    continue;
                }
                if item.previous.is_some() {
                    if rename(&item.stage, &item.target, libc::RENAME_EXCHANGE).is_err() {
                        continue;
                    }
                } else {
                    let _ = fs::remove_file(&item.target);
                }
            }
            let _ = fs::remove_file(&item.stage);
        }
        if !self.committed {
            for d in self.dirs.iter().rev() {
                let _ = fs::remove_dir(d);
            }
        }
    }
}
fn check_target(path: &Path, expected: Option<&Blob>) -> Res<()> {
    match fs::symlink_metadata(path) {
        Ok(m) if m.is_file() && m.nlink() == 1 => {
            let b = expected.ok_or("发现新的同名文件，请重新扫描。")?;
            catalog::check_blob(path, b)
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound && expected.is_none() => Ok(()),
        _ => Err(format!("存档目标已改变、含链接或不可写 {}", path.display())),
    }
}
impl Restore {
    fn prepare(&mut self, s: &Snapshot, current: &[SavedFile]) -> Res<()> {
        let existing: HashMap<_, _> = current
            .iter()
            .map(|f| (f.dir.join(&f.relative), &f.blob))
            .collect();
        for (n, f) in s.files.iter().enumerate() {
            if !f.base.is_dir() || f.base.canonicalize().map_err(err)? != f.base {
                return Err(format!(
                    "原存档所在目录不可用，请检查硬盘或前缀 {}",
                    f.base.display()
                ));
            }
            let target = f.dir.join(&f.relative);
            let parent = target.parent().ok_or("存档路径无效。")?;
            let mut dir = f.base.clone();
            for part in parent.strip_prefix(&f.base).map_err(err)?.components() {
                let Component::Normal(name) = part else {
                    return Err("备份包含非法路径。".into());
                };
                dir.push(name);
                if dir.is_symlink() {
                    return Err("存档目录中出现符号链接。".into());
                }
                if !dir.try_exists().map_err(err)? {
                    mkdir(&dir)?;
                    self.dirs.push(dir.clone())
                }
                if !dir.is_dir() {
                    return Err("存档子目录不可用。".into());
                }
            }
            let old = existing.get(&target).copied();
            check_target(&target, old)?;
            if old == Some(&f.blob) {
                continue;
            }
            let stage = parent.join(format!(".starisle-save-{}", Uuid::new_v4()));
            self.swaps.push(Swap {
                target,
                stage: stage.clone(),
                previous: old.cloned(),
                replacement: f.blob.clone(),
                applied: false,
            });
            if stream(&stored(&s.dir(), n), Some(&stage))? != f.blob {
                return Err("备份在恢复期间发生改变。".into());
            }
            catalog::check_blob(&stage, &f.blob)?;
        }
        Ok(())
    }
    fn apply(mut self) -> Res<()> {
        for item in &mut self.swaps {
            let parent = item.target.parent().ok_or("路径无效")?;
            if parent.canonicalize().map_err(err)? != parent {
                return Err("存档目录已被替换。".into());
            }
            check_target(&item.target, item.previous.as_ref())?;
            let mode = if item.previous.is_some() {
                libc::RENAME_EXCHANGE
            } else {
                libc::RENAME_NOREPLACE
            };
            rename(&item.stage, &item.target, mode)?;
            item.applied = true;
            if let Some(old) = &item.previous {
                catalog::check_blob(&item.stage, old)?
            }
            catalog::check_blob(&item.target, &item.replacement)?;
            sync(parent)?;
        }
        self.committed = true;
        Ok(())
    }
}
pub fn restore(root: &Path, game: &Game, settings: &Settings, key: &str) -> Res<String> {
    let (s, manifest) = load(root, game, key)?;
    if s.exe.parent() != game.exe.parent() || s.custom != game.save_dir {
        return Err("当前游戏或存档位置已改变，请先切回备份时的位置。".into());
    }
    s.verify(&manifest)?;
    let current = capture(&sources(root, game, settings)?)?;
    let mut plan = Restore::default();
    plan.prepare(&s, &current)?;
    if plan.swaps.is_empty() {
        return Ok("当前存档已与所选版本一致。".into());
    }
    let protected = !current.is_empty();
    if protected {
        save(root, game, settings, Reason::BeforeRestore, current)
            .map_err(|e| format!("恢复前备份失败，原存档未替换。{e}"))?;
    }
    plan.apply()?;
    Ok(if protected {
        "恢复完成，原存档已保存到历史记录。"
    } else {
        "已补回缺失的存档。"
    }
    .into())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn change_to_later_target_rolls_back_earlier_exchange() {
        let tmp = Temp(std::env::temp_dir().join(format!("starisle-swap-{}", Uuid::new_v4())));
        mkdir(&tmp.0).unwrap();
        let mut plan = Restore::default();
        for i in 0..2 {
            let target = tmp.0.join(format!("slot{i}"));
            let stage = tmp.0.join(format!("stage{i}"));
            fs::write(&target, b"current").unwrap();
            fs::write(&stage, b"saved").unwrap();
            plan.swaps.push(Swap {
                previous: Some(stream(&target, None).unwrap()),
                replacement: stream(&stage, None).unwrap(),
                target,
                stage,
                applied: false,
            });
        }
        fs::write(tmp.0.join("slot1"), b"concurrent write").unwrap();
        assert!(plan.apply().is_err());
        assert_eq!(fs::read(tmp.0.join("slot0")).unwrap(), b"current");
        assert_eq!(fs::read(tmp.0.join("slot1")).unwrap(), b"concurrent write");
        assert_eq!(fs::read_dir(&tmp.0).unwrap().count(), 2);
    }
}
