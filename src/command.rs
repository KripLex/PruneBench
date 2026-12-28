use std::{
    io::Read,
    os::windows::io::AsRawHandle,
    os::windows::process::CommandExt,
    process::{Command, Stdio},
    time::Duration,
};
use wait_timeout::ChildExt;
pub(crate) type Outcome<T> = Result<T, String>;
pub(crate) fn handle_output(ok: bool, out: &str, err: &str) -> Outcome<String> {
    let text = out.trim();
    if !ok
        || text.lines().any(|s| {
            s.starts_with("Failure")
                || s.starts_with("Error:")
                || s.starts_with("Exception occurred")
        })
    {
        let msg = format!("{} {}", err.trim(), text);
        return Err(if msg.trim().is_empty() {
            "调试命令失败，请刷新后检查设备。".into()
        } else {
            msg.trim().chars().take(600).collect()
        });
    }
    Ok(text.to_string())
}
const MIB: usize = 1024 * 1024;

// One reader per pipe. Polling avoids blocking joins on inherited output handles.
fn drain(
    stream: &mut (impl Read + AsRawHandle),
    bytes: &mut Vec<u8>,
    limit: usize,
    label: &str,
) -> Outcome<bool> {
    use std::ptr::null_mut;
    let mut available = 0;
    // SAFETY: stream owns a live pipe, available points to writable storage.
    if unsafe {
        windows_sys::Win32::System::Pipes::PeekNamedPipe(
            stream.as_raw_handle(),
            null_mut(),
            0,
            null_mut(),
            &mut available,
            null_mut(),
        )
    } == 0
    {
        let e = std::io::Error::last_os_error();
        if e.kind() == std::io::ErrorKind::BrokenPipe {
            return Ok(true);
        }
        return Err(format!("无法读取{label}。{e}"));
    }
    if available == 0 {
        return Ok(false);
    }
    if available as usize > limit - bytes.len() {
        return Err(format!(
            "{label}超过 {} MiB，已中止命令，请刷新核实。",
            limit / MIB
        ));
    }
    let mut buf = [0; 16384];
    let n = stream
        .read(&mut buf[..(available as usize).min(16384)])
        .map_err(|e| e.to_string())?;
    bytes.extend_from_slice(&buf[..n]);
    Ok(n == 0)
}

pub(crate) fn run(cmd: Command, secs: u64) -> Outcome<String> {
    run_with_deadline(cmd, secs)?
        .ok_or_else(|| "命令超时，操作结果未确认。请检查设备提示并刷新。".into())
}
pub(crate) fn run_with_deadline(mut cmd: Command, secs: u64) -> Outcome<Option<String>> {
    let large = cmd.get_args().any(|s| s == "shell");
    let limit = if large { 32 * MIB } else { 2 * MIB };
    let deadline = std::time::Instant::now() + Duration::from_secs(secs);
    let mut child = cmd
        .creation_flags(0x08000000)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| format!("调试工具启动失败，{e}"))?;
    let result = (|| {
        let mut stdout = child.stdout.take().ok_or("无法读取调试工具输出")?;
        let mut stderr = child.stderr.take().ok_or("无法读取调试工具错误")?;
        let (mut out, mut err) = (Vec::new(), Vec::new());
        let (mut eof, mut err_eof) = (false, false);
        let mut status = None;
        loop {
            let remaining = deadline.saturating_duration_since(std::time::Instant::now());
            if remaining.is_zero() {
                return Ok(None);
            }
            let before = out.len() + err.len();
            if !eof {
                eof = drain(&mut stdout, &mut out, limit, "标准输出")?;
            }
            if !err_eof {
                err_eof = drain(&mut stderr, &mut err, MIB, "错误输出")?;
            }
            if status.is_none() {
                status = child.try_wait().map_err(|e| e.to_string())?;
            }
            if let Some(exit) = status
                && eof
                && err_eof
            {
                return handle_output(
                    exit.success(),
                    &String::from_utf8_lossy(&out),
                    &String::from_utf8_lossy(&err),
                )
                .map(Some);
            }
            if before == out.len() + err.len() {
                let pause = remaining.min(Duration::from_millis(4));
                if status.is_some() {
                    std::thread::sleep(pause);
                } else {
                    status = child.wait_timeout(pause).map_err(|e| e.to_string())?;
                }
            }
        }
    })();
    if !matches!(result, Ok(Some(_))) {
        let _ = child.kill();
        let _ = child.wait();
    }
    result
}
