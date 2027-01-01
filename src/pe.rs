//! Read only PE metadata. Resources are bounded and never loaded as code.
use gtk::{
    gdk_pixbuf::{Colorspace, Pixbuf},
    glib,
};
use std::{fs::File, os::unix::fs::FileExt, path::Path};
fn u16at(b: &[u8], i: usize) -> Option<u16> {
    Some(u16::from_le_bytes(b.get(i..i + 2)?.try_into().ok()?))
}
fn val(b: &[u8], i: usize) -> Option<usize> {
    Some(u32::from_le_bytes(b.get(i..i + 4)?.try_into().ok()?) as usize)
}
fn bytes(f: &File, at: usize, n: usize) -> Option<Vec<u8>> {
    if n > 32 * 1024 * 1024 || (at + n) as u64 > f.metadata().ok()?.len() {
        return None;
    }
    let mut b = vec![0; n];
    f.read_exact_at(&mut b, at as u64).ok()?;
    Some(b)
}
pub fn arch(p: &Path) -> String {
    let Some(h) = File::open(p).ok().and_then(|f| bytes(&f, 0, 64)) else {
        return "unknown".into();
    };
    if h.starts_with(b"\x7fELF") {
        return match u16at(&h, 18) {
            Some(62) => "x64",
            Some(3) => "x86",
            Some(183) => "arm64",
            _ => "unknown",
        }
        .into();
    }
    let Some(head) = header(p) else {
        return "unknown".into();
    };
    match u16at(&head, 4) {
        Some(0x14c) => "x86",
        Some(0x8664) => "x64",
        Some(0xaa64) => "arm64",
        _ => "unknown",
    }
    .into()
}
fn header(p: &Path) -> Option<Vec<u8>> {
    let f = File::open(p).ok()?;
    let h = bytes(&f, 0, 64)?;
    if !h.starts_with(b"MZ") {
        return None;
    }
    let off = val(&h, 60)?;
    let hdr = bytes(&f, off, 24)?;
    if !hdr.starts_with(b"PE\0\0") {
        return None;
    }
    let n = u16at(&hdr, 6)? as usize;
    if n > 128 {
        return None;
    }
    bytes(&f, off, 24 + u16at(&hdr, 20)? as usize + n * 40)
}
pub struct Resources {
    buf: Vec<u8>,
    rva: usize,
}
impl Resources {
    pub fn read(p: &Path) -> Option<Self> {
        let h = header(p)?;
        let dir = 24
            + match u16at(&h, 24)? {
                0x10b => 96,
                0x20b => 112,
                _ => return None,
            };
        let rva = val(&h, dir + 16)?;
        let start = 24 + u16at(&h, 20)? as usize;
        for section in h.get(start..)?.as_chunks::<40>().0 {
            let addr = val(section, 12)?;
            let len = val(section, 16)?;
            // Embedded Godot .pck data can be much larger on disk than its
            // virtual section. Raw padding must not shadow a later resource.
            let virtual_len = val(section, 8)?;
            let mapped = if virtual_len == 0 {
                len
            } else {
                len.min(virtual_len)
            };
            if rva >= addr && rva - addr < mapped && len <= 32 * 1024 * 1024 {
                let delta = rva - addr;
                return Some(Self {
                    rva,
                    buf: bytes(&File::open(p).ok()?, val(section, 20)? + delta, len - delta)?,
                });
            }
        }
        None
    }
    fn children(&self, off: usize) -> Option<Vec<(usize, usize)>> {
        let n = u16at(&self.buf, off + 12)? as usize + u16at(&self.buf, off + 14)? as usize;
        if n > 4096 {
            return None;
        }
        self.buf
            .get(off + 16..off + 16 + n * 8)?
            .as_chunks::<8>()
            .0
            .iter()
            .map(|b| Some((val(b, 0)?, val(b, 4)?)))
            .collect()
    }
    fn items(&self, kind: usize) -> Vec<(usize, &[u8])> {
        let mut out = vec![];
        let Some((_, k)) = self
            .children(0)
            .unwrap_or_default()
            .into_iter()
            .find(|e| e.0 == kind)
        else {
            return out;
        };
        for (id, entry) in self.children(k & 0x7fff_ffff).unwrap_or_default() {
            let Some((_, leaf)) = self
                .children(entry & 0x7fff_ffff)
                .and_then(|v| v.first().copied())
            else {
                continue;
            };
            if let Some(s) = val(&self.buf, leaf).and_then(|v| v.checked_sub(self.rva)) {
                if let Some(slice) = self.buf.get(s..s + val(&self.buf, leaf + 4).unwrap_or(0)) {
                    out.push((id, slice))
                }
            }
        }
        out
    }
    pub fn product_release(&self) -> Option<(String, &'static str)> {
        let (_, d) = self.items(16).into_iter().next()?;
        if d.len() > 1024 * 1024 {
            return None;
        }
        let text = String::from_utf16_lossy(
            &d.as_chunks::<2>()
                .0
                .iter()
                .map(|c| u16::from_le_bytes(*c))
                .collect::<Vec<_>>(),
        );
        let lower = text.to_ascii_lowercase();
        if [
            "nw.js",
            "nwjs.exe",
            "electron.exe",
            "unity player",
            "unity technologies",
            "ruby game scripting system",
            "rgss player",
            "rpg maker",
            "wolf rpg editor",
            "kirikiri",
            "吉里吉里",
            "adobe flash",
            "game maker runner",
            "steam client",
            "nw.exe",
            "unreal engine",
            "godot engine",
            "ren'py",
        ]
        .iter()
        .any(|k| lower.contains(k))
        {
            return None;
        }
        for key in ["ProductVersion", "FileVersion"] {
            if let Some((_, value)) = text.split_once(key) {
                let v = value.trim_start_matches('\0').split('\0').next()?.trim();
                if !v.is_empty() && v != "0.0.0.0" && v.len() <= 64 {
                    return Some((v.into(), key));
                }
            }
        }
        let i = d.windows(4).position(|w| w == [0xbd, 0x04, 0xef, 0xfe])?;
        for (key, offset) in [("ProductVersion", 16), ("FileVersion", 8)] {
            let (a, b) = (val(d, i + offset)?, val(d, i + offset + 4)?);
            if a != 0 || b != 0 {
                let mut s = format!("{}.{}.{}", a >> 16, a & 65535, b >> 16);
                if b & 65535 != 0 {
                    s.push_str(&format!(".{}", b & 65535))
                }
                return Some((s, key));
            }
        }
        None
    }
    // Some launchers ship a localized or non-standard VERSIONINFO tree.
    // Restrict the fallback to bounded resource data, never the overlay.
    pub(crate) fn product_strings(&self) -> String {
        let mut words = Vec::new();
        for (_, entry) in self.items(16) {
            words.extend(
                entry
                    .as_chunks::<2>()
                    .0
                    .iter()
                    .take(32768)
                    .map(|b| u16::from_le_bytes(*b)),
            );
            if words.len() >= 32768 {
                break;
            }
        }
        let mut product = String::from_utf16_lossy(&words);
        for part in [
            &self.buf[..self.buf.len().min(4096)],
            &self.buf[self.buf.len().saturating_sub(65536)..],
        ] {
            let letters: Vec<u8> = part
                .as_chunks::<2>()
                .0
                .iter()
                .map(|v| {
                    if v[1] == 0 {
                        v[0].to_ascii_lowercase()
                    } else {
                        0
                    }
                })
                .collect();
            for name in [
                "godot engine",
                "clickteam fusion",
                "pixel game maker",
                "wolf rpg editor",
            ] {
                if letters.windows(name.len()).any(|v| v == name.as_bytes())
                    || part
                        .windows(name.len())
                        .any(|v| v.eq_ignore_ascii_case(name.as_bytes()))
                {
                    product.push_str(name)
                }
            }
        }
        product
    }
    pub fn version(&self) -> Option<String> {
        let (_, d) = self.items(16).into_iter().next()?;
        let words = d
            .as_chunks::<2>()
            .0
            .iter()
            .map(|c| u16::from_le_bytes([c[0], c[1]]))
            .collect::<Vec<_>>();
        let t = String::from_utf16_lossy(&words);
        for key in ["ProductVersion", "FileVersion"] {
            if let Some((_, s)) = t.split_once(key) {
                let text = s.trim_start_matches('\0').split('\0').next()?.trim();
                if text.starts_with(|c: char| c.is_ascii_digit())
                    && text.len() < 64
                    && text.contains('.')
                    && text != "0.0.0.0"
                {
                    return Some(text.to_string());
                }
            }
        }
        let i = d.windows(4).position(|w| w == [0xbd, 0x04, 0xef, 0xfe])?;
        let (a, b) = (val(d, i + 8)?, val(d, i + 12)?);
        (a != 0 || b != 0).then(|| format!("{}.{}.{}.{}", a >> 16, a & 65535, b >> 16, b & 65535))
    }
    pub fn icon(&self) -> Option<Vec<u8>> {
        let mut icons = self.items(3);
        let group = self
            .items(14)
            .into_iter()
            .next()
            .and_then(|(_, d)| d.get(6..))
            .unwrap_or_default();
        let ids: Vec<_> = group
            .as_chunks::<14>()
            .0
            .iter()
            .filter_map(|g| u16at(g, 12))
            .collect();
        icons.sort_by_key(|(id, d)| {
            let n = if d.starts_with(b"\x89PNG") {
                d.get(16..20)
                    .map(|b| u32::from_be_bytes(b.try_into().unwrap()) as usize)
                    .unwrap_or(0)
            } else {
                val(d, 4).unwrap_or(0)
            };
            std::cmp::Reverse((ids.contains(&(*id as u16)), n.min(1024), d.len()))
        });
        for (_, data) in icons.into_iter().take(64) {
            if data.starts_with(b"\x89PNG\r\n\x1a\n") && data.len() >= 24 && data.len() <= 4194304 {
                let size = |off: usize| u32::from_be_bytes(data[off..off + 4].try_into().unwrap());
                if size(16) <= 1024
                    && size(20) <= 1024
                    && Pixbuf::from_read(std::io::Cursor::new(data.to_vec())).is_ok()
                {
                    return Some(data.to_vec());
                }
            } else if let Some(r) = dib(data) {
                return Some(r);
            }
        }
        None
    }
}
fn dib(b: &[u8]) -> Option<Vec<u8>> {
    let (header, w, h, bpp) = (
        val(b, 0)?,
        val(b, 4)?,
        val(b, 8)? / 2,
        u16at(b, 14)? as usize,
    );
    if !(40..=124).contains(&header)
        || !(1..=1024).contains(&w)
        || !(1..=1024).contains(&h)
        || !matches!(bpp, 1 | 4 | 8 | 24 | 32)
        || val(b, 16)? != 0
    {
        return None;
    }
    let colors = if bpp <= 8 {
        match val(b, 32)? {
            0 => 1 << bpp,
            n => n,
        }
    } else {
        0
    };
    let start = header + colors * 4;
    let stride = (w * bpp).div_ceil(32) * 4;
    let masks = start + h * stride;
    if masks > b.len() {
        return None;
    }
    let alpha = bpp == 32 && b[start..masks].as_chunks::<4>().0.iter().any(|p| p[3] != 0);
    let mut pixels = vec![0u8; w * h * 4];
    for y in 0..h {
        for x in 0..w {
            let offset = start + y * stride + x * bpp / 8;
            let color = if bpp > 8 {
                offset
            } else {
                let index = (b[offset] as usize >> (8 - bpp - x * bpp % 8)) & ((1 << bpp) - 1);
                if index >= colors {
                    return None;
                }
                header + index * 4
            };
            let a = if alpha {
                b[color + 3]
            } else if b
                .get(masks + y * w.div_ceil(32) * 4 + x / 8)
                .is_some_and(|v| v & (128 >> (x % 8)) != 0)
            {
                0
            } else {
                255
            };
            let j = ((h - 1 - y) * w + x) * 4;
            pixels[j..j + 4].copy_from_slice(&[b[color + 2], b[color + 1], b[color], a]);
        }
    }
    Pixbuf::from_bytes(
        &glib::Bytes::from_owned(pixels),
        Colorspace::Rgb,
        true,
        8,
        w as i32,
        h as i32,
        (w * 4) as i32,
    )
    .save_to_bufferv("png", &[])
    .ok()
}
#[test]
fn small_dib() {
    let mut x = [0u8; 48];
    x[0] = 40;
    x[4] = 1;
    x[8] = 2;
    x[14] = 32;
    x[42] = 255;
    x[43] = 255;
    assert!(dib(&x).unwrap().starts_with(b"\x89PNG"));
    assert!(dib(&x[..41]).is_none());
}
