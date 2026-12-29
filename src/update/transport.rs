//! 在更新工作线程中分块接收发布文件，安装前由调用方验证签名和内容。

use std::io::{self, Error, ErrorKind};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

/// 只从 GitHub 发起请求，允许发布站点跳转到 HTTPS 文件服务器。
pub(super) fn fetch(url: &str, limit: u64, connect_secs: u64, timeout_secs: u64, cancel: &AtomicBool, consume: impl FnMut(&[u8]) -> io::Result<()>) -> io::Result<()> {
    if !url.starts_with("https://github.com/") {
        return Err(ErrorKind::InvalidInput.into());
    }
    if cancel.load(Ordering::Relaxed) {
        return Err(ErrorKind::Interrupted.into());
    }
    download(url, limit, connect_secs, timeout_secs, cancel, consume)?;
    if cancel.load(Ordering::Relaxed) {
        return Err(ErrorKind::Interrupted.into());
    }
    Ok(())
}

/// 按实际接收字节数检查大小，在写入超出上限的分块前终止请求。
fn read_body(mut limit: u64, timeout_secs: u64, cancel: &AtomicBool, mut consume: impl FnMut(&[u8]) -> io::Result<()>, mut read: impl FnMut(&mut [u8]) -> io::Result<usize>) -> io::Result<()> {
    let started = Instant::now();
    let mut buf = [0u8; 32 * 1024];
    loop {
        if cancel.load(Ordering::Relaxed) {
            return Err(ErrorKind::Interrupted.into());
        }
        if started.elapsed() > Duration::from_secs(timeout_secs) {
            return Err(ErrorKind::TimedOut.into());
        }
        let count = match read(&mut buf) {
            Ok(0) => return Ok(()),
            Ok(count) => count,
            Err(err) if err.kind() == ErrorKind::WouldBlock => continue,
            Err(err) => return Err(err),
        };
        limit = limit.checked_sub(count as u64).ok_or(ErrorKind::InvalidData)?;
        consume(&buf[..count])?;
    }
}

/// 用可超时的本地流接收 curl 正文，断流时也能响应取消并回收子进程。
#[cfg(unix)]
fn download(url: &str, limit: u64, connect_secs: u64, timeout_secs: u64, cancel: &AtomicBool, consume: impl FnMut(&[u8]) -> io::Result<()>) -> io::Result<()> {
    use std::io::Read;
    use std::os::fd::OwnedFd;
    use std::os::unix::net::UnixStream;
    use std::process::{Command, Stdio};

    let (mut reader, writer) = UnixStream::pair()?;
    reader.set_read_timeout(Some(Duration::from_millis(200)))?;
    let speed_time = timeout_secs.min(12);
    // 禁用用户 curl 配置，最终状态码单独写到 stderr，避免混入二进制正文。
    let mut child = Command::new("/usr/bin/curl")
        .args([
            "-q", "-fsL", "--proto", "=https", "--max-redirs", "5",
            "--connect-timeout", &connect_secs.to_string(), "--max-time", &timeout_secs.to_string(), "--speed-limit", "1", "--speed-time", &speed_time.to_string(),
            "-A", concat!("Vellir/", env!("CARGO_PKG_VERSION")), "-w", "%{stderr}%{http_code}", url,
        ])
        .stdin(Stdio::null())
        .stdout(OwnedFd::from(writer))
        .stderr(Stdio::piped())
        .spawn()?;
    let result = read_body(limit, timeout_secs, cancel, consume, |buf| reader.read(buf));
    if result.is_err() {
        let _ = child.kill();
    }
    let output = child.wait_with_output()?;
    result?;
    if !output.status.success() || output.stderr != b"200" {
        return Err(Error::other("更新文件下载失败"));
    }
    Ok(())
}

/// 复用版本检查的 WinHTTP 会话配置和句柄管理，按用途设置连接与收包超时。
#[cfg(windows)]
fn download(url: &str, limit: u64, connect_secs: u64, timeout_secs: u64, cancel: &AtomicBool, consume: impl FnMut(&[u8]) -> io::Result<()>) -> io::Result<()> {
    use std::ptr::{null, null_mut};
    use windows_sys::Win32::Networking::WinHttp::*;
    use super::winhttp::{Handle, open_session, to_wide};

    let host = to_wide(super::GITHUB_HOST);
    let path = to_wide(&url["https://github.com".len()..]);
    let connect_ms = (connect_secs.min(60) * 1_000) as i32;
    let receive_ms = (timeout_secs.min(12) * 1_000) as i32;
    unsafe {
        let session = open_session(connect_ms, receive_ms).map_err(|_| Error::last_os_error())?;
        let connect = Handle::new(WinHttpConnect(session.0, host.as_ptr(), INTERNET_DEFAULT_HTTPS_PORT, 0)).ok_or_else(Error::last_os_error)?;
        let request = Handle::new(WinHttpOpenRequest(connect.0, null(), path.as_ptr(), null(), null(), null(), WINHTTP_FLAG_SECURE)).ok_or_else(Error::last_os_error)?;
        if WinHttpSendRequest(request.0, null(), 0, null(), 0, 0, 0) == 0 || WinHttpReceiveResponse(request.0, null_mut()) == 0 {
            return Err(Error::last_os_error());
        }
        let mut status = 0u32;
        let mut size = size_of::<u32>() as u32;
        if WinHttpQueryHeaders(request.0, WINHTTP_QUERY_STATUS_CODE | WINHTTP_QUERY_FLAG_NUMBER, null(), (&raw mut status).cast(), &mut size, null_mut()) == 0 {
            return Err(Error::last_os_error());
        }
        if status != 200 {
            return Err(Error::other(format!("更新文件下载失败，HTTP={status}")));
        }
        read_body(limit, timeout_secs, cancel, consume, |buf| {
            let mut count = 0;
            if WinHttpReadData(request.0, buf.as_mut_ptr().cast(), buf.len() as u32, &mut count) == 0 {
                return Err(Error::last_os_error());
            }
            Ok(count as usize)
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Read;

    /// 确认超限数据不会写入，取消后不再读取，写入失败原样返回。
    #[test]
    fn stream_limits_and_cancellation() {
        let cancel = AtomicBool::new(false);
        let mut source = b"abcd".as_slice();
        let overflow = read_body(3, 1, &cancel, |_| panic!(), |buf| source.read(buf));
        assert_eq!(overflow.unwrap_err().kind(), ErrorKind::InvalidData);
        let mut source = b"abcd".as_slice();
        let failed = read_body(4, 1, &cancel, |_| Err(ErrorKind::WriteZero.into()), |buf| source.read(buf));
        assert_eq!(failed.unwrap_err().kind(), ErrorKind::WriteZero);
        let mut source = b"abcd".as_slice();
        let cancelled = read_body(4, 1, &cancel, |chunk| {
            assert_eq!(chunk, b"ab");
            cancel.store(true, Ordering::Relaxed);
            Ok(())
        }, |buf| source.read(&mut buf[..2]));
        assert_eq!(cancelled.unwrap_err().kind(), ErrorKind::Interrupted);
        assert_eq!(source, b"cd");
    }
}
