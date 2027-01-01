//! 组件清单和启动时文件映射接口。
use crate::model::{Game, Res};
use serde::{Deserialize, Serialize};
use std::path::PathBuf;

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ComponentPin {
    pub name: String,
    pub version: String,
    pub platform: String,
    pub arch: String,
    pub manifest_id: String,
}
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Integration {
    pub components: Vec<ComponentPin>,
    pub detected: Vec<ComponentPin>,
    pub scanned: bool,
    pub probe_revision: u8,
    pub storage_manifest: Option<String>,
}
pub struct Resolved {
    pub paths: Vec<(PathBuf, PathBuf)>,
}
pub struct Prepared {
    pub entry: PathBuf,
    pub mounts: Vec<(PathBuf, PathBuf)>,
    pub cwd: PathBuf,
    pub control: Option<std::os::unix::net::UnixStream>,
    // Keep session-only configuration alive until the child exits.
    pub _lease: Option<Box<dyn Send>>,
}
pub trait ComponentProvider {
    fn resolve(&self, game: &Game) -> Res<Resolved>;
}
pub trait SharedStorage {
    fn prepare(&self, game: &Game, components: &Resolved) -> Res<Prepared>;
}
pub struct Local;
#[cfg(test)]
impl ComponentProvider for Local {
    fn resolve(&self, game: &Game) -> Res<Resolved> {
        if !game.integration.components.is_empty() {
            return Err("请使用组件仓库解析已指定的版本。".into());
        }
        Ok(Resolved { paths: vec![] })
    }
}
impl SharedStorage for Local {
    fn prepare(&self, game: &Game, c: &Resolved) -> Res<Prepared> {
        if game.integration.storage_manifest.is_some() {
            return Err("暂不支持整款游戏的存储清单。".into());
        }
        let cwd = if game.workdir.as_os_str().is_empty() {
            game.exe.parent().ok_or("启动文件路径无效")?.to_owned()
        } else {
            game.workdir.clone()
        };
        Ok(Prepared {
            entry: game.exe.clone(),
            mounts: c.paths.clone(),
            cwd,
            control: None,
            _lease: None,
        })
    }
}
