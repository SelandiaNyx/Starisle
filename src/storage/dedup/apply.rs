use super::*;
use std::os::fd::AsRawFd;

// linux/fs.h: file_dedupe_range followed by one file_dedupe_range_info.
#[repr(C)]
#[derive(Default)]
struct Request {
    offset: u64,
    length: u64,
    count: u16,
    reserved: u16,
    zero: u32,
    fd: i64,
    at: u64,
    bytes: u64,
    status: i32,
    pad: u32,
}
#[derive(Clone, Default, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct Outcome {
    pub done: usize,
    pub failed: usize,
    pub verified: u64,
    pub processed: u64,
    pub change: Option<i64>,
    pub last_error: Option<String>,
}
impl Outcome {
    pub fn message(&self) -> String {
        format!(
            "已处理 {} 个区段，跳过 {} 个。{}",
            self.done,
            self.failed,
            self.last_error.as_deref().unwrap_or_default()
        )
    }
}

fn validate(pair: &Pair, src: &File, dst: &File, buf: &mut [u8], pr: &Progress) -> Res<()> {
    if pair.src.dev != pair.dst.dev
        || pair.src.ino == pair.dst.ino
        || pair.len == 0
        || pair
            .first
            .checked_add(pair.len)
            .is_none_or(|n| n > pair.src.len)
        || pair
            .second
            .checked_add(pair.len)
            .is_none_or(|n| n > pair.dst.len)
    {
        return Err("去重区段已失效。".into());
    }
    let mut off = 0;
    for proof in &pair.proof {
        let n = if pair.block {
            BLOCK.min(pair.len - off)
        } else {
            pair.len
        };
        if digest(src, pair.first + off, n, buf, pr)? != *proof
            || digest(dst, pair.second + off, n, buf, pr)? != *proof
        {
            return Err("文件内容已更改，请重新扫描。".into());
        }
        off += n
    }
    if off != pair.len {
        return Err("去重范围与预览不一致。".into());
    }
    pair.src.check(src)?;
    pair.dst.check(dst)?;
    let map = Map::read(dst, pair.dst.len)?;
    if !map.allocated(pair.second, pair.len) || map.shared(pair.second, pair.len) > 0 {
        return Err("区段已共享或布局改变，请重新扫描。".into());
    }
    Ok(())
}
fn one(pair: &Pair, buf: &mut [u8], pr: &Progress, out: &mut Outcome) -> Res<()> {
    let src = pair.src.open(false)?;
    let dst = pair.dst.open(true)?;
    validate(pair, &src, &dst, buf, pr)?;
    let mut off = 0;
    while off < pair.len {
        let mut req = Request {
            offset: pair.first + off,
            length: (pair.len - off).min(MAX_RANGE),
            count: 1,
            fd: dst.as_raw_fd().into(),
            at: pair.second + off,
            ..Default::default()
        };
        // SAFETY: FIDEDUPERANGE encodes the 24-byte header; one trailing
        // record is allocated. The kernel verifies equality before remapping.
        if unsafe { libc::ioctl(src.as_raw_fd(), 0xc0189436, &mut req) } < 0 {
            return Err(err(std::io::Error::last_os_error()));
        }
        if req.status < 0 {
            return Err(err(std::io::Error::from_raw_os_error(-req.status)));
        }
        if req.status != 0 || req.bytes == 0 || req.bytes > req.length {
            return Err("区段内容发生变化或文件系统不支持去重。".into());
        }
        off += req.bytes;
        out.processed += req.bytes;
    }
    let a = Map::read(&src, pair.src.len)?;
    let b = Map::read(&dst, pair.dst.len)?;
    out.verified += a.common(pair.first, &b, pair.second, pair.len);
    Ok(())
}
pub fn run(plan: &Plan, pr: &Progress) -> Outcome {
    let mut out = Outcome::default();
    let meter = Meter::start(plan.pairs.iter().map(|p| p.dst.path.as_path()));
    let mut buf = vec![0; BLOCK as usize];
    for (i, pair) in plan.pairs.iter().enumerate() {
        if i % 16 == 0 {
            pr.show(format!("正在复核并共享   {} / {}", i + 1, plan.pairs.len()));
        }
        let check = plan
            .roots
            .iter()
            .filter(|r| pair.src.path.starts_with(&r.path) || pair.dst.path.starts_with(&r.path))
            .try_for_each(Root::check);
        match check.and_then(|_| one(pair, &mut buf, pr, &mut out)) {
            Ok(()) => out.done += 1,
            Err(e) => {
                out.failed += 1;
                out.last_error = Some(e);
            }
        }
    }
    out.change = meter.change();
    out
}
