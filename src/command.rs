use std::{
    io::Read,
    os::windows::process::CommandExt,
    process::{Command, Stdio},
    thread,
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
fn pipe(mut stream: impl Read + Send + 'static) -> thread::JoinHandle<Outcome<String>> {
    thread::spawn(move || {
        let mut b = Vec::new();
        stream.read_to_end(&mut b).map_err(|e| e.to_string())?;
        Ok(String::from_utf8_lossy(&b).into_owned())
    })
}
pub(crate) fn run(cmd: Command, secs: u64) -> Outcome<String> {
    run_with_deadline(cmd, secs)?
        .ok_or_else(|| "命令超时，操作结果未确认。请检查设备提示并刷新。".into())
}
pub(crate) fn run_with_deadline(mut cmd: Command, secs: u64) -> Outcome<Option<String>> {
    let mut child = cmd
        .creation_flags(0x08000000)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| format!("调试工具启动失败，{e}"))?;
    let out = pipe(child.stdout.take().ok_or("无法读取调试工具输出")?);
    let err = pipe(child.stderr.take().ok_or("无法读取调试工具错误")?);
    let Some(status) = child
        .wait_timeout(Duration::from_secs(secs))
        .map_err(|e| e.to_string())?
    else {
        drop(child.kill());
        drop(child.wait());
        return Ok(None);
    };
    let out = out.join().map_err(|_| "输出线程退出")??;
    let err = err.join().map_err(|_| "错误线程退出")??;
    handle_output(status.success(), &out, &err).map(Some)
}
