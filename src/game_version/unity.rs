//! Read the PlayerSettings object, never the Unity build number at the start
//! of the file. Unsupported layouts and ambiguous fields produce no version.
use super::{metadata_file, parse_value};
use std::{
    fs::File,
    io::{Read, Seek, SeekFrom},
    path::Path,
};

const LIMIT: usize = 16 * 1024 * 1024;
struct Cursor<'a>(&'a [u8]);
impl<'a> Cursor<'a> {
    fn take(&mut self, n: usize) -> Option<&'a [u8]> {
        let (head, tail) = self.0.split_at_checked(n)?;
        self.0 = tail;
        Some(head)
    }
    fn bytes<const N: usize>(&mut self) -> Option<[u8; N]> {
        self.take(N)?.try_into().ok()
    }
    fn le(&mut self) -> Option<usize> {
        Some(u32::from_le_bytes(self.bytes()?) as usize)
    }
    fn be(&mut self) -> Option<usize> {
        Some(u32::from_be_bytes(self.bytes()?) as usize)
    }
    fn cstr(&mut self) -> Option<&'a str> {
        let n = self.0.iter().take(1024).position(|b| *b == 0)?;
        std::str::from_utf8(&self.take(n + 1)?[..n]).ok()
    }
}
fn block(file: &mut File, packed: usize, size: usize, codec: u16) -> Option<Vec<u8>> {
    if packed > LIMIT || size > LIMIT || packed == 0 || size == 0 {
        return None;
    }
    let mut raw = vec![0; packed];
    file.read_exact(&mut raw).ok()?;
    match codec & 63 {
        0 if size == packed => Some(raw),
        2 | 3 => {
            let mut out = vec![0; size];
            (lz4_flex::block::decompress_into(&raw, &mut out).ok()? == size).then_some(out)
        }
        _ => None,
    }
}
fn bundle(mut file: File) -> Option<Vec<u8>> {
    let mut head = [0; 128];
    file.read_exact(&mut head).ok()?;
    let mut reader = Cursor(&head);
    if reader.cstr()? != "UnityFS" {
        return None;
    }
    let format = reader.be()?;
    if !(6..=8).contains(&format) {
        return None;
    }
    reader.cstr()?;
    reader.cstr()?;
    let size = u64::from_be_bytes(reader.bytes()?);
    if size != file.metadata().ok()?.len() {
        return None;
    }
    let packed = reader.be()?;
    let plain = reader.be()?;
    let flags = reader.be()?;
    let mut start = (head.len() - reader.0.len()) as u64;
    if format >= 7 {
        start = start.next_multiple_of(16)
    }
    let meta = if flags & 128 != 0 {
        size.checked_sub(packed as u64)?
    } else {
        start
    };
    file.seek(SeekFrom::Start(meta)).ok()?;
    let table = block(&mut file, packed, plain, flags as u16)?;
    if flags & 128 == 0 {
        start += packed as u64
    }
    if flags & 512 != 0 {
        start = start.next_multiple_of(16)
    }
    let mut reader = Cursor(&table);
    reader.take(16)?;
    let count = reader.be()?;
    let mut blocks = Cursor(reader.take(count.checked_mul(10)?)?);
    let mut target = None;
    for _ in 0..reader.be()?.min(65536) {
        let pos = u64::from_be_bytes(reader.bytes()?);
        let len = u64::from_be_bytes(reader.bytes()?);
        reader.take(4)?;
        if reader.cstr()? == "globalgamemanagers" {
            if len == 0 || len > LIMIT as u64 {
                return None;
            }
            target = Some(pos..pos.checked_add(len)?);
            break;
        }
    }
    let region = target?;
    let mut result = Vec::with_capacity((region.end - region.start) as usize);
    let mut pos = 0u64;
    let mut read_cost = 0u64;
    // Only read the blocks containing globalgamemanagers. A raw block may
    // describe several GiB, so seek directly to the selected portion.
    for _ in 0..count {
        let size = blocks.be()?;
        let compressed = blocks.be()?;
        let codec = u16::from_be_bytes(blocks.bytes()?);
        let next = pos.checked_add(size as u64)?;
        let left = region.start.max(pos);
        let right = region.end.min(next);
        if left < right {
            let offset = left - pos;
            let n = (right - left) as usize;
            if codec & 63 == 0 && size == compressed {
                file.seek(SeekFrom::Start(start.checked_add(offset)?))
                    .ok()?;
                let old = result.len();
                result.resize(old + n, 0);
                file.read_exact(&mut result[old..]).ok()?;
            } else {
                read_cost += compressed.max(size) as u64;
                if read_cost > 2 * LIMIT as u64 {
                    return None;
                }
                file.seek(SeekFrom::Start(start)).ok()?;
                let data = block(&mut file, compressed, size, codec)?;
                result.extend_from_slice(data.get(offset as usize..offset as usize + n)?);
            }
        }
        if next >= region.end {
            return Some(result);
        }
        pos = next;
        start = start.checked_add(compressed as u64)?;
    }
    None
}
fn player(data: &[u8]) -> Option<(&[u8], u32)> {
    let mut r = Cursor(data);
    r.take(8)?;
    let layout = r.be()?;
    if !(17..=22).contains(&layout) {
        return None;
    }
    let mut start = r.be()?;
    if r.take(4)?[0] != 0 {
        return None;
    }
    if layout >= 22 {
        r.take(12)?;
        start = u64::from_be_bytes(r.bytes()?).try_into().ok()?;
        r.take(8)?;
    }
    let year = r.cstr()?.split('.').next()?.parse().ok()?;
    r.take(4)?;
    if r.take(1)?[0] != 0 {
        return None;
    } // builds with type trees require a different layout
    let types = r.le()?;
    if types > 4096 {
        return None;
    }
    let mut ids = Vec::with_capacity(types);
    for _ in 0..types {
        let id = r.le()?;
        ids.push(id);
        r.take(if id == 114 { 35 } else { 19 })?;
    }
    let count = r.le()?;
    if count > 65536 {
        return None;
    }
    for _ in 0..count {
        let offset = data.len() - r.0.len();
        r.take(offset.next_multiple_of(4) - offset + 8)?;
        let pos = if layout >= 22 {
            usize::try_from(u64::from_le_bytes(r.bytes()?)).ok()?
        } else {
            r.le()?
        };
        let len = r.le()?;
        let class = *ids.get(r.le()?)?;
        if class == 129 {
            let base = start.checked_add(pos)?;
            if len > 1024 * 1024 || start < data.len() - r.0.len() {
                return None;
            }
            return Some((data.get(base..base.checked_add(len)?)?, year));
        }
    }
    None
}
fn aligned_text(data: &[u8]) -> Option<(&str, &[u8])> {
    let mut r = Cursor(data);
    let n = r.le()?;
    if !(1..=48).contains(&n) {
        return None;
    }
    let text = std::str::from_utf8(r.take(n)?).ok()?;
    r.take(n.next_multiple_of(4) - n)?;
    Some((text, r.0))
}
fn numeric(s: &str) -> bool {
    s.contains('.') && s.split('.').all(|v| v.parse::<u32>().is_ok())
}
fn settings(data: &[u8]) -> Option<String> {
    let (obj, year) = player(data)?;
    // Some builds of 2022 use either layout. When platform version fields
    // are present, never fall back to either of those numbers as the release.
    let mut candidates = Vec::new();
    let mut singles = Vec::new();
    let mut has_platform_fields = false;
    for i in (256..obj.len().min(16384)).step_by(4) {
        let Some((first, rest)) = aligned_text(&obj[i..]) else {
            continue;
        };
        if year >= 2021 && numeric(first) {
            if let Some((second, following)) = aligned_text(rest) {
                if numeric(second) {
                    has_platform_fields = true;
                    if let Some(v) = aligned_text(following).and_then(|(s, _)| parse_value(s)) {
                        candidates.push(v)
                    }
                }
            }
        }
        // The older layout has one version followed by an array of
        // serialized references. Restrict this fallback to one plausible match.
        if (2017..=2022).contains(&year)
            && rest.get(4..12) == Some(&[0; 8])
            && Cursor(rest)
                .le()
                .is_some_and(|n| n <= (rest.len() - 4) / 12)
        {
            if let Some(v) = parse_value(first) {
                singles.push(v)
            }
        }
    }
    if !has_platform_fields {
        candidates = singles
    }
    candidates.dedup();
    (candidates.len() == 1).then(|| candidates.remove(0))
}
pub(super) fn read(dir: &Path, stem: &str) -> Option<(String, &'static str)> {
    let data = format!("{stem}_Data");
    for name in ["globalgamemanagers", "data.unity3d"] {
        let Some(mut file) = metadata_file(dir, &format!("{data}/{name}")) else {
            continue;
        };
        let content = if name == "data.unity3d" {
            bundle(file)?
        } else {
            if file.metadata().ok()?.len() > LIMIT as u64 {
                continue;
            }
            let mut b = vec![];
            (&mut file).take(LIMIT as u64).read_to_end(&mut b).ok()?;
            b
        };
        if let Some(value) = settings(&content) {
            return Some((value, name));
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    fn fixture(class: u32, ver: &str) -> Vec<u8> {
        let mut body = vec![0; 360];
        for s in ["1.0", "1.0", ver] {
            body.extend_from_slice(&(s.len() as u32).to_le_bytes());
            body.extend_from_slice(s.as_bytes());
            body.resize(body.len().next_multiple_of(4), 0)
        }
        let mut data = vec![0; 48];
        data[8..12].copy_from_slice(&22u32.to_be_bytes());
        data[32..40].copy_from_slice(&256u64.to_be_bytes());
        data.extend_from_slice(b"2022.3.62f2\0");
        data.extend([0; 5]);
        data.extend(1u32.to_le_bytes());
        data.extend(class.to_le_bytes());
        data.extend([0; 19]);
        data.extend(1u32.to_le_bytes());
        data.resize(data.len().next_multiple_of(4) + 16, 0);
        data.extend((body.len() as u32).to_le_bytes());
        data.extend(0u32.to_le_bytes());
        data.resize(256, 0);
        data.extend(body);
        data
    }
    #[test]
    fn only_use_release_from_player_settings() {
        let bytes = fixture(129, "V1.2.10");
        assert_eq!(settings(&bytes).as_deref(), Some("1.2.10"));
        assert_eq!(
            settings(&fixture(129, "Beta0.60.1")).as_deref(),
            Some("0.60.1-beta")
        );
        assert_eq!(settings(&fixture(129, "2022.3.62f2")), None);
        assert_eq!(settings(&fixture(1, "1.2.10")), None);
        for end in 0..bytes.len() {
            assert_eq!(settings(&bytes[..end]), None)
        }
    }
    #[test]
    fn earlier_settings_layout_and_platform_defaults() {
        let mut bytes = fixture(129, "0.44e");
        let idx = 256 + 360;
        bytes[idx..idx + 16].fill(0);
        bytes.extend([0; 16]);
        let size = bytes.len() - 256;
        let field = bytes[..256]
            .windows(4)
            .position(|w| w == ((size - 16) as u32).to_le_bytes())
            .unwrap();
        bytes[field..field + 4].copy_from_slice(&(size as u32).to_le_bytes());
        assert_eq!(settings(&bytes).as_deref(), Some("0.44e"));
        bytes[idx..idx + 16].copy_from_slice(&fixture(129, "0.44e")[idx..idx + 16]);
        bytes[idx + 16..idx + 20].fill(0);
        assert!(settings(&bytes).is_none())
    }
    #[test]
    fn packed_metadata_lz4_with_offset() {
        let body = fixture(129, "1.3");
        let mut raw = vec![5; 17];
        raw.extend(&body);
        let packed = lz4_flex::block::compress(&raw);
        let mut table = vec![0; 16];
        table.extend(1u32.to_be_bytes());
        table.extend((raw.len() as u32).to_be_bytes());
        table.extend((packed.len() as u32).to_be_bytes());
        table.extend(3u16.to_be_bytes());
        table.extend(1u32.to_be_bytes());
        table.extend(17u64.to_be_bytes());
        table.extend((body.len() as u64).to_be_bytes());
        table.extend([0; 4]);
        table.extend(b"globalgamemanagers\0");
        let meta = lz4_flex::block::compress(&table);
        let mut header = b"UnityFS\0\0\0\0\x085.x.x\x002022.3.62f2\x00".to_vec();
        let full = (header.len() + 20).next_multiple_of(16);
        let size = (full + meta.len()).next_multiple_of(16) + packed.len();
        header.extend((size as u64).to_be_bytes());
        header.extend((meta.len() as u32).to_be_bytes());
        header.extend((table.len() as u32).to_be_bytes());
        header.extend(0x243u32.to_be_bytes());
        header.resize(full, 0);
        header.extend(meta);
        header.resize(size - packed.len(), 0);
        header.extend(packed);
        let path = std::env::temp_dir().join(format!("{}.unity3d", uuid::Uuid::new_v4()));
        std::fs::write(&path, header).unwrap();
        let data = bundle(File::open(&path).unwrap());
        std::fs::remove_file(path).unwrap();
        assert_eq!(settings(&data.unwrap()).as_deref(), Some("1.3"))
    }
}
