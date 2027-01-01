use super::{Budget, Failure, ReadResult, Staging};
use crate::model::Res;
use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    sync::Arc,
};
use zeroize::Zeroizing;

/// No Debug/Serialize implementation. The trailing NUL is for libarchive only.
pub struct Secret(Zeroizing<Vec<u8>>);
impl Secret {
    pub fn new(value: &str) -> Res<Self> {
        if value.is_empty() || value.contains(['\0', '\n', '\r']) || value.len() > 4095 {
            return Err("请输入非空的单行密码，长度最多 4095 字节。".into());
        }
        let mut buf = Zeroizing::new(Vec::with_capacity(value.len() + 1));
        buf.extend_from_slice(value.as_bytes());
        buf.push(0);
        Ok(Self(buf))
    }
    pub(super) fn bytes(&self) -> &[u8] {
        &self.0[..self.0.len() - 1]
    }
}

pub enum Answer {
    Use(Secret),
    Skip,
    Cancel,
}
type Prompt = Box<dyn Fn(&Path, bool) -> Answer + Send>;

/// One instance travels from scan through the selection window to expansion.
/// Never try passwords belonging to other exceptions in the batch.
#[derive(Default)]
pub struct Passwords {
    common: Option<Arc<Secret>>,
    exceptions: HashMap<PathBuf, Arc<Secret>>,
    prompt: Option<Prompt>,
    pub cancelled: bool,
}
impl Passwords {
    pub fn listen(&mut self, prompt: impl Fn(&Path, bool) -> Answer + Send + 'static) {
        self.prompt = Some(Box::new(prompt))
    }
    fn read<T>(
        &mut self,
        file: &Path,
        mut attempt: impl FnMut(Option<&Secret>) -> ReadResult<T>,
    ) -> Res<T> {
        let mut password = self.exceptions.get(file).or(self.common.as_ref()).cloned();
        let mut entered = false;
        loop {
            match attempt(password.as_deref()) {
                Ok(result) => {
                    if entered {
                        if let Some(key) = password {
                            if self.common.is_none() {
                                self.common = Some(key);
                            } else {
                                self.exceptions.insert(file.to_path_buf(), key);
                            }
                        }
                    }
                    return Ok(result);
                }
                Err(Failure::Password) => {
                    let ask = self.prompt.as_ref().ok_or("需要压缩包密码。")?;
                    match ask(file, password.is_some()) {
                        Answer::Use(value) => {
                            password = Some(Arc::new(value));
                            entered = true;
                        }
                        Answer::Skip => return Err("已跳过此加密压缩包。".into()),
                        Answer::Cancel => {
                            self.cancelled = true;
                            return Err("已取消导入。".into());
                        }
                    }
                }
                Err(e) => return Err(e.message()),
            }
        }
    }
    pub fn entries(&mut self, file: &Path) -> Res<Vec<(PathBuf, bool)>> {
        self.read(file, |key| {
            match super::unpack(file, None, false, key, &mut Budget::default()) {
                Err(Failure::Seven) => {
                    super::seven::unpack(file, None, key, &mut Budget::default())
                }
                result => result,
            }
        })
    }
    pub fn extract(&mut self, file: &Path, base: &Path, managed: bool) -> Res<Staging> {
        self.extract_with_budget(file, base, managed, &mut Budget::default())
    }
    pub(crate) fn extract_with_budget(
        &mut self,
        file: &Path,
        base: &Path,
        managed: bool,
        budget: &mut Budget,
    ) -> Res<Staging> {
        let mut external = false;
        self.read(file, |key| {
            // A failed decoder may have created files before reporting an error.
            // Each attempt starts in a new directory, guarded even on cancellation.
            let mut left = *budget;
            let mut stage = super::staging(file, base, managed)?;
            if !external {
                match super::unpack(file, Some(&stage.path), false, key, &mut left) {
                    Ok(_) => {
                        *budget = left;
                        return Ok(stage);
                    }
                    Err(Failure::Seven) => {
                        external = true;
                        drop(stage);
                        stage = super::staging(file, base, managed)?;
                    }
                    Err(e) => return Err(e),
                }
            }
            left = *budget;
            super::seven::unpack(file, Some(&stage.path), key, &mut left)?;
            *budget = left;
            Ok(stage)
        })
    }
}
