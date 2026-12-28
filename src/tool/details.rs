use std::{mem::size_of, os::windows::ffi::OsStrExt, path::Path, ptr};
use windows_sys::Win32::{Security::WinTrust::*, Storage::FileSystem::*};

// Inspect the pinned executable without running it. Do not fetch certificates or show system UI.
pub(super) fn describe(path: &Path) -> String {
    let wide: Vec<u16> = path.as_os_str().encode_wide().chain([0]).collect();
    let mut file = WINTRUST_FILE_INFO {
        cbStruct: size_of::<WINTRUST_FILE_INFO>() as u32,
        pcwszFilePath: wide.as_ptr(),
        ..Default::default()
    };
    let mut data = WINTRUST_DATA {
        cbStruct: size_of::<WINTRUST_DATA>() as u32,
        dwUIChoice: WTD_UI_NONE,
        dwUnionChoice: WTD_CHOICE_FILE,
        Anonymous: WINTRUST_DATA_0 { pFile: &mut file },
        dwProvFlags: WTD_CACHE_ONLY_URL_RETRIEVAL,
        ..Default::default()
    };
    let mut action = WINTRUST_ACTION_GENERIC_VERIFY_V2;
    // SAFETY: the file info, UTF-16 path and provider arguments live until the call returns.
    let status = unsafe {
        WinVerifyTrust(
            ptr::null_mut(),
            &mut action,
            ptr::from_mut(&mut data).cast(),
        )
    };
    let signature = if status == 0 {
        "离线验证通过"
    } else {
        "未签名或未能验证"
    };
    let version = version(&wide).unwrap_or_else(|| "未知".into());
    format!("文件版本 {version} · 签名{signature}")
}

fn version(path: &[u16]) -> Option<String> {
    // SAFETY: path is NUL terminated, the resource is read into an owned bounded buffer.
    unsafe {
        let n = GetFileVersionInfoSizeW(path.as_ptr(), ptr::null_mut());
        if n == 0 || n > 1024 * 1024 {
            return None;
        }
        let mut bytes = vec![0u8; n as usize];
        if GetFileVersionInfoW(path.as_ptr(), 0, n, bytes.as_mut_ptr().cast()) == 0 {
            return None;
        }
        let mut p = ptr::null_mut();
        let mut length = 0;
        if VerQueryValueW(
            bytes.as_ptr().cast(),
            windows_sys::core::w!("\\"),
            &mut p,
            &mut length,
        ) == 0
            || (length as usize) < size_of::<VS_FIXEDFILEINFO>()
        {
            return None;
        }
        let offset = (p as usize).checked_sub(bytes.as_ptr() as usize)?;
        let info = bytes.get(offset..offset.checked_add(size_of::<VS_FIXEDFILEINFO>())?)?;
        let data = ptr::read_unaligned(info.as_ptr().cast::<VS_FIXEDFILEINFO>());
        if data.dwSignature != 0xfeef04bd {
            return None;
        }
        let (hi, lo) = (data.dwFileVersionMS, data.dwFileVersionLS);
        Some(format!(
            "{}.{}.{}.{}",
            hi >> 16,
            hi & 65535,
            lo >> 16,
            lo & 65535
        ))
    }
}
