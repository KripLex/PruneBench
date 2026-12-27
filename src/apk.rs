//! Read the unqualified package attribute of the root Android binary XML node.
//! No APK extraction, executable content, or dependency on Android build-tools.
use std::{fs::File, io::Read, path::Path};
const LIMIT: u64 = 4 * 1024 * 1024;

fn word(b: &[u8], p: usize) -> Option<usize> {
    Some(u16::from_le_bytes(b.get(p..p + 2)?.try_into().ok()?) as usize)
}
fn dword(b: &[u8], p: usize) -> Option<usize> {
    Some(u32::from_le_bytes(b.get(p..p + 4)?.try_into().ok()?) as usize)
}

fn pool_string(b: &[u8], i: usize) -> Option<String> {
    if i >= dword(b, 8)? {
        return None;
    }
    let mut p = dword(b, 20)? + dword(b, word(b, 2)? + i * 4)?;
    if dword(b, 16)? & 0x100 != 0 {
        let mut len = || {
            let a = *b.get(p)? as usize;
            p += 1;
            if a < 128 {
                Some(a)
            } else {
                p += 1;
                Some(((a & 127) << 8) | *b.get(p - 1)? as usize)
            }
        };
        len()?;
        let n = len()?;
        if n > 1024 {
            return None;
        }
        String::from_utf8(b.get(p..p + n)?.to_vec()).ok()
    } else {
        let n = word(b, p)?;
        if n > 1024 {
            return None;
        }
        p += 2;
        let units: Vec<_> = b
            .get(p..p + n * 2)?
            .as_chunks::<2>()
            .0
            .iter()
            .map(|v| u16::from_le_bytes([v[0], v[1]]))
            .collect();
        String::from_utf16(&units).ok()
    }
}

fn manifest(b: &[u8]) -> Option<String> {
    if word(b, 0)? != 3 {
        return None;
    }
    let mut at = word(b, 2)?;
    let mut pool = None;
    while at < b.len() {
        let n = dword(b, at + 4)?;
        if n < 8 {
            return None;
        }
        let chunk = b.get(at..at + n)?;
        match word(chunk, 0)? {
            1 => pool = Some(chunk),
            0x102 => {
                let pool = pool?;
                let ext = word(chunk, 2)?;
                if pool_string(pool, dword(chunk, ext + 4)?)? != "manifest" {
                    return None;
                }
                let start = ext + word(chunk, ext + 8)?;
                let step = word(chunk, ext + 10)?;
                if step < 20 {
                    return None;
                }
                for ix in 0..word(chunk, ext + 12)? {
                    let a = start + ix * step;
                    if dword(chunk, a)? == 0xffff_ffff
                        && pool_string(pool, dword(chunk, a + 4)?)? == "package"
                        && *chunk.get(a + 15)? == 3
                    {
                        return pool_string(pool, dword(chunk, a + 16)?);
                    }
                }
                return None;
            }
            _ => {}
        }
        at += n;
    }
    None
}

pub(crate) fn inspect(path: &Path) -> Result<String, String> {
    if !path
        .extension()
        .is_some_and(|s| s.eq_ignore_ascii_case("apk"))
    {
        return Err("请选择单个 .apk 文件。".into());
    }
    let file = File::open(path).map_err(|e| format!("无法读取 APK，{e}"))?;
    let mut zip = zip::ZipArchive::new(file).map_err(|_| "文件不是有效的 APK 压缩包。")?;
    let entry = zip
        .by_name("AndroidManifest.xml")
        .map_err(|_| "APK 缺少 AndroidManifest.xml。")?;
    let mut xml = Vec::new();
    entry
        .take(LIMIT + 1)
        .read_to_end(&mut xml)
        .map_err(|_| "无法解压 APK 清单。")?;
    if xml.len() as u64 > LIMIT {
        return Err("APK 清单超过 4 MiB。".into());
    }
    manifest(&xml)
        .filter(|s| super::adb::valid_package(s))
        .ok_or_else(|| "无法确认 APK 包名，请检查文件。".into())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn truncated_and_oversized_offsets() {
        for n in 0..256 {
            let mut b = vec![255; n + 4];
            b[..4].copy_from_slice(&[3, 0, 4, 0]);
            assert_eq!(manifest(&b), None);
        }
    }
    #[test]
    fn utf8_pool() {
        let mut p = [0u8; 40];
        p[2] = 28;
        p[8] = 1;
        p[17] = 1;
        p[20] = 32;
        p[32..37].copy_from_slice(&[3, 3, 97, 98, 99]);
        assert_eq!(pool_string(&p, 0).as_deref(), Some("abc"));
        assert_eq!(pool_string(&p, 1), None);
    }
}
