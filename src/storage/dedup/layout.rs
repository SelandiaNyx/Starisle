//! Read-only Linux FIEMAP queries. Only contiguous, allocated data can
//! become a destination. Ignore unwritten, inline, sparse or unstable ranges.
use super::*;
use std::os::fd::AsRawFd;

#[derive(Clone, Copy, Default)]
#[repr(C)]
struct Extent {
    logical: u64,
    physical: u64,
    length: u64,
    reserved: [u64; 2],
    flags: u32,
    padding: [u32; 3],
}
#[repr(C)]
struct Query {
    start: u64,
    length: u64,
    flags: u32,
    mapped: u32,
    count: u32,
    reserved: u32,
    extents: [Extent; 64],
}
const SHARED: u32 = 0x2000;
const LAST: u32 = 1;
const ENCODED: u32 = 8;

#[derive(Default, Clone)]
pub(super) struct Map(Vec<Extent>);
impl Map {
    pub fn read(f: &File, size: u64) -> Res<Self> {
        let mut result = Vec::new();
        let mut start = 0;
        while start < size {
            let mut q = Query {
                start,
                length: size - start,
                flags: 0,
                mapped: 0,
                count: 64,
                reserved: 0,
                extents: [Extent::default(); 64],
            };
            // SAFETY: FS_IOC_FIEMAP encodes the 32-byte header. The structure
            // has space for exactly count kernel extent records after it.
            let query = |q: &mut Query| unsafe { libc::ioctl(f.as_raw_fd(), 0xc020660b, q) };
            if query(&mut q) < 0 {
                return Err(err(std::io::Error::last_os_error()));
            }
            if q.mapped > q.count {
                return Err("区段信息无效".into());
            }
            if q.extents[..q.mapped as usize]
                .iter()
                .any(|e| e.flags & 6 != 0)
            {
                q.flags = 1; // FIEMAP_FLAG_SYNC only for pending allocation
                q.mapped = 0;
                if query(&mut q) < 0 || q.mapped > q.count {
                    return Err("无法读取已分配区段".into());
                }
            }
            if q.mapped == 0 {
                break;
            }
            result.extend_from_slice(&q.extents[..q.mapped as usize]);
            let last = result.last().unwrap();
            let next = last.logical.saturating_add(last.length);
            if next <= start || result.len() > 65536 {
                return Err("区段过多或无效".into());
            }
            if last.flags & LAST != 0 {
                break;
            }
            start = next;
        }
        Ok(Self(result))
    }
    fn at(&self, pos: u64) -> Option<&Extent> {
        self.0
            .get(
                self.0
                    .partition_point(|e| e.logical <= pos)
                    .checked_sub(1)?,
            )
            .filter(|e| {
                e.logical.saturating_add(e.length) > pos
                    && e.flags & !(SHARED | LAST | ENCODED) == 0
                    && e.physical != 0
            })
    }
    pub fn shared(&self, offset: u64, len: u64) -> u64 {
        let end = offset + len;
        let start = self
            .0
            .partition_point(|e| e.logical.saturating_add(e.length) <= offset);
        self.0[start..]
            .iter()
            .take_while(|e| e.logical < end)
            .filter(|e| e.flags & SHARED != 0)
            .map(|e| {
                (e.logical.saturating_add(e.length).min(end)).saturating_sub(e.logical.max(offset))
            })
            .sum()
    }
    pub fn allocated(&self, offset: u64, len: u64) -> bool {
        let mut pos = offset;
        while pos < offset + len {
            let Some(e) = self.at(pos) else { return false };
            pos = e.logical.saturating_add(e.length);
        }
        true
    }
    // Count a saving once per additional reference. A snapshot or an
    // unrelated reflink also sets SHARED but cannot prove a match by itself.
    pub fn common(&self, a: u64, other: &Self, b: u64, len: u64) -> u64 {
        let mut seen = 0;
        let mut n = 0;
        while n < len {
            let (Some(x), Some(y)) = (self.at(a + n), other.at(b + n)) else {
                break;
            };
            let dx = a + n - x.logical;
            let dy = b + n - y.logical;
            let step = (x.length - dx).min(y.length - dy).min(len - n);
            let same = if (x.flags | y.flags) & ENCODED != 0 {
                x.physical == y.physical && dx == dy
            } else {
                x.physical.saturating_add(dx) == y.physical.saturating_add(dy)
            };
            if x.flags & y.flags & SHARED != 0 && same {
                seen += step;
            }
            n += step;
        }
        seen
    }
    pub fn available(&self, offset: u64, len: u64) -> Vec<(u64, u64)> {
        let mut ranges: Vec<(u64, u64)> = vec![];
        let end = offset + len;
        let mut pos = offset;
        while pos < end {
            let Some(e) = self.at(pos) else { return vec![] };
            let next = (e.logical + e.length).min(end);
            if e.flags & SHARED == 0 {
                if let Some((start, n)) = ranges.last_mut().filter(|(s, n)| *s + *n == pos) {
                    *n = next - *start;
                } else {
                    ranges.push((pos, next - pos))
                }
            }
            pos = next;
        }
        ranges
    }
}
