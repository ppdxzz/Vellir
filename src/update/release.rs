//! 只有内置公钥签发的版本、平台和摘要全部匹配时才允许自动安装。

use std::io::{self, Write};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, TryRecvError};
use std::time::{Duration, Instant};

use cpui::Waker;
use ed25519_compact::{PublicKey, Signature};

use super::{CURRENT_VERSION, PreparedUpdate, is_newer_version, transport};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Release {
    pub date: String,
    pub notes: Vec<String>,
    pub package: Package,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Package {
    url: String,
    pub size: u64,
    pub(super) digest: [u8; 32],
}

pub enum DownloadEvent {
    Progress(u64),
    Verifying,
    Finished(io::Result<PreparedUpdate>),
}

pub struct DownloadJob {
    events: Receiver<DownloadEvent>,
    cancel: Arc<AtomicBool>,
}

impl DownloadJob {
    /// 按需启动一次性任务，限制进度刷新频率，终态总是唤醒界面。
    pub fn start(package: Package, waker: Waker) -> io::Result<Self> {
        let (tx, events) = mpsc::channel();
        let cancel = Arc::new(AtomicBool::new(false));
        let signal = Arc::clone(&cancel);
        std::thread::Builder::new().name("vellir-download".into()).spawn(move || {
            let result = download(&package, &signal, |event| {
                if tx.send(event).is_ok() {
                    waker.wake();
                }
            });
            if tx.send(DownloadEvent::Finished(result)).is_ok() {
                waker.wake();
            }
        })?;
        Ok(Self { events, cancel })
    }

    /// 合并积压的进度，优先展示最新状态。
    pub fn poll(&self) -> Option<DownloadEvent> {
        let mut latest = None;
        loop {
            match self.events.try_recv() {
                Ok(event @ DownloadEvent::Finished(_)) => return Some(event),
                Ok(event) => latest = Some(event),
                Err(TryRecvError::Empty) => return latest,
                Err(TryRecvError::Disconnected) => return Some(DownloadEvent::Finished(Err(io::ErrorKind::BrokenPipe.into()))),
            }
        }
    }
}

impl Drop for DownloadJob {
    /// 关闭下载或退出时通知工作线程释放临时包，不在界面线程等待网络。
    fn drop(&mut self) {
        self.cancel.store(true, Ordering::Relaxed);
    }
}

/// 旧版发布或未配置公钥的构建保留手动下载，不信任网络下发的公钥。
pub(super) fn fetch_signed_release(version: &str) -> Option<Release> {
    let key = PublicKey::new(decode_hex(option_env!("VELLIR_UPDATE_PUBLIC_KEY")?)?);
    let url = format!("https://github.com/ppdxzz/Vellir/releases/download/v{version}/Vellir-update.txt");
    let mut manifest = Vec::new();
    transport::fetch(&url, 32 * 1024, 10, &AtomicBool::new(false), |chunk| manifest.write_all(chunk)).ok()?;
    verify_manifest(&manifest, version, &key)
}

/// 校验原始字节后再解析清单；下载路径始终由本地平台和版本构造。
fn verify_manifest(manifest: &[u8], version: &str, key: &PublicKey) -> Option<Release> {
    let (sig, body) = std::str::from_utf8(manifest).ok()?.split_once('\n')?;
    key.verify(body.as_bytes(), &Signature::new(decode_hex(sig)?)).ok()?;
    let (header, notes) = body.split_once("\n\n")?;
    let mut lines = header.lines();
    let date = lines.next()?.strip_prefix(&format!("Vellir {version} "))?;
    if date.len() != 10 || !is_newer_version(version, CURRENT_VERSION) {
        return None;
    }
    let suffix = match (std::env::consts::OS, std::env::consts::ARCH) {
        ("macos", "aarch64") => "macos-arm64.tar.gz",
        ("macos", "x86_64") => "macos-x64.tar.gz",
        ("windows", "x86_64") => "windows-x64.exe",
        _ => return None,
    };
    let name = format!("Vellir-v{version}-{suffix}");
    let mut matches = lines.filter_map(|line| line.strip_prefix(&name)?.strip_prefix(' '));
    let (size, hash) = matches.next()?.split_once(' ')?;
    let size = size.parse().ok()?;
    if !(1..=128 * 1024 * 1024).contains(&size) || matches.next().is_some() {
        return None;
    }
    Some(Release {
        date: date.to_owned(),
        notes: notes.lines().take(12).map(str::to_owned).collect(),
        package: Package {
            url: format!("https://github.com/ppdxzz/Vellir/releases/download/v{version}/{name}"),
            size,
            digest: decode_hex(hash)?,
        },
    })
}

/// 解析固定长度的密钥、签名和文件摘要。
fn decode_hex<const N: usize>(text: &str) -> Option<[u8; N]> {
    if text.len() != 2 * N || !text.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    let mut value = [0; N];
    for (i, byte) in value.iter_mut().enumerate() {
        *byte = u8::from_str_radix(&text[2 * i..2 * i + 2], 16).ok()?;
    }
    Some(value)
}

/// 分块写入临时目录，下载完成后核对签名清单中的长度和摘要。
fn download(package: &Package, cancel: &AtomicBool, mut notify: impl FnMut(DownloadEvent)) -> io::Result<PreparedUpdate> {
    let mut staged = PreparedUpdate::new(package.digest)?;
    let mut received = 0;
    let mut last = Instant::now();
    transport::fetch(&package.url, package.size, 180, cancel, |chunk| {
        staged.file.write_all(chunk)?;
        received += chunk.len() as u64;
        if last.elapsed() >= Duration::from_millis(100) {
            notify(DownloadEvent::Progress(received));
            last = Instant::now();
        }
        Ok(())
    })?;
    notify(DownloadEvent::Verifying);
    if received != package.size {
        return Err(io::ErrorKind::InvalidData.into());
    }
    staged.verify()?;
    Ok(staged)
}

#[cfg(test)]
mod tests {
    use super::*;
    use ed25519_compact::{KeyPair, Seed};

    /// 只有签名、版本、平台和大小均有效的清单可以驱动安装。
    #[test]
    #[cfg(any(target_os = "macos", windows))]
    fn signed_manifest_binds_release_to_platform() {
        let pair = KeyPair::from_seed(Seed::new([42; 32]));
        let sign = |body: &str| {
            let signature = pair.sk.sign(body.as_bytes(), None);
            let hex: String = signature.iter().map(|byte| format!("{byte:02x}")).collect();
            format!("{hex}\n{body}")
        };
        let hash = "ab".repeat(32);
        let body = format!("Vellir 999.0.0 2026-12-29\nVellir-v999.0.0-macos-arm64.tar.gz 101 {hash}\nVellir-v999.0.0-macos-x64.tar.gz 102 {hash}\nVellir-v999.0.0-windows-x64.exe 103 {hash}\n\n修复：保留草稿。\n");
        let signed = sign(&body);
        let release = verify_manifest(signed.as_bytes(), "999.0.0", &pair.pk).unwrap();
        assert_eq!(release.notes, ["修复：保留草稿。"]);
        assert_eq!(release.date, "2026-12-29");
        assert_eq!(release.package.digest, [0xab; 32]);
        assert_eq!(release.package.size, if cfg!(windows) { 103 } else if cfg!(target_arch = "aarch64") { 101 } else { 102 });
        assert!(verify_manifest(signed.as_bytes(), "999.1.0", &pair.pk).is_none());
        assert!(verify_manifest(signed.replace("草稿", "文档").as_bytes(), "999.0.0", &pair.pk).is_none());
        assert!(verify_manifest(signed.as_bytes(), "999.0.0", &KeyPair::from_seed(Seed::new([43; 32])).pk).is_none());
        for malformed in [body.replace(" 10", " 100000000"), body.replace("Vellir-v", "../Vellir-v"), body.replace(&hash, "invalid")] {
            assert!(verify_manifest(sign(&malformed).as_bytes(), "999.0.0", &pair.pk).is_none());
        }
    }
}
