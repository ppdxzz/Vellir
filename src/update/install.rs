//! 编辑器确认退出后再交换同卷的程序文件，不提权，也不注册后台服务。

use std::fs::{self, File};
use std::io::{self, Read, Seek};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::Duration;

use sha2::{Digest, Sha256};
use tempfile::TempDir;

pub struct PreparedUpdate {
    pub(super) file: File,
    digest: [u8; 32],
}

pub struct Restart {
    pub staged: PreparedUpdate,
    pub paths: Vec<PathBuf>,
}

impl PreparedUpdate {
    /// 匿名临时文件由系统在最后一个句柄关闭时回收，取消下载或直接退出均不留半包。
    pub(super) fn new(digest: [u8; 32]) -> io::Result<Self> {
        let target = install_target()?;
        let file = tempfile::tempfile_in(target.parent().ok_or(io::ErrorKind::InvalidInput)?)?;
        Ok(Self { file, digest })
    }

    /// 回读实际写入的文件，核对清单摘要后一直持有该句柄至安装。
    pub(super) fn verify(&mut self) -> io::Result<()> {
        self.file.rewind()?;
        let mut hash = Sha256::new();
        let mut buf = [0u8; 64 * 1024];
        loop {
            let count = self.file.read(&mut buf)?;
            if count == 0 {
                break;
            }
            hash.update(&buf[..count]);
        }
        if hash.finalize().as_slice() != self.digest {
            return Err(io::ErrorKind::InvalidData.into());
        }
        self.file.rewind()
    }

    /// 仅展开已验证的包，macOS 另行确认应用签名及可执行文件。
    fn unpack(&mut self, dir: &Path) -> io::Result<PathBuf> {
        #[cfg(target_os = "macos")]
        {
            let status = Command::new("/usr/bin/tar").args(["-xzf", "-", "-C"]).arg(dir).stdin(self.file.try_clone()?).status()?;
            let bundle = dir.join("Vellir.app");
            if !status.success() || !bundle.join("Contents/MacOS/vellir").is_file() || !Command::new("/usr/bin/codesign").args(["--verify", "--strict"]).arg(&bundle).status()?.success() {
                return Err(io::ErrorKind::InvalidData.into());
            }
            Ok(bundle)
        }
        #[cfg(not(target_os = "macos"))]
        {
            let next = dir.join("Vellir.exe");
            let mut exe = File::create_new(&next)?;
            io::copy(&mut self.file, &mut exe)?;
            exe.sync_all()?;
            Ok(next)
        }
    }
}

impl Restart {
    /// 窗口退出后交接启动路径，旧进程等待新窗口首次就绪再结束。
    pub fn install(mut self) -> io::Result<()> {
        let target = install_target()?;
        let mut command = Command::new(std::env::current_exe()?);
        command.args(&self.paths).stdin(Stdio::null()).env_remove("VELLIR_UPDATE_FAILED");
        let mut builder = tempfile::Builder::new();
        builder.prefix(".vellir-update-");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            builder.permissions(fs::Permissions::from_mode(0o700));
        }
        let stage = builder.tempdir_in(target.parent().unwrap()).and_then(|dir| {
            let next = self.staged.unpack(dir.path())?;
            Ok((dir, next))
        });
        if let Ok((mut dir, next)) = stage && replace_and_start(&target, &next, &mut dir, &mut command, self.staged.digest)? {
            return Ok(());
        }
        // 只有未替换或已成功回滚才重新打开旧版。启动路径过长时仍允许打开应用。
        command.env_remove("VELLIR_UPDATE_STAGE").env("VELLIR_UPDATE_FAILED", "1");
        if command.spawn().is_err() {
            Command::new(std::env::current_exe()?).env_remove("VELLIR_UPDATE_STAGE").env("VELLIR_UPDATE_FAILED", "1").spawn()?;
        }
        Ok(())
    }
}

/// 确认当前运行的是正式安装包且安装目录可写，提前避免无效的「立即更新」提示。
pub fn can_install() -> bool {
    let Ok(target) = install_target() else {
        return false;
    };
    let Some(parent) = target.parent() else {
        return false;
    };
    #[cfg(target_os = "macos")]
    {
        use std::ffi::CString;
        use std::os::unix::ffi::OsStrExt;
        CString::new(parent.as_os_str().as_bytes())
            .is_ok_and(|path| unsafe { libc::access(path.as_ptr(), libc::W_OK) == 0 })
    }
    #[cfg(windows)]
    {
        tempfile::tempfile_in(parent).is_ok()
    }
    #[cfg(not(any(target_os = "macos", windows)))]
    {
        let _ = parent;
        false
    }
}

/// 定位正式安装包，禁止替换开发构建或网络位置的程序。
fn install_target() -> io::Result<PathBuf> {
    #[cfg(any(target_os = "macos", windows))]
    let exe = std::env::current_exe()?;
    #[cfg(target_os = "macos")]
    if exe.ends_with("Vellir.app/Contents/MacOS/vellir") {
        return Ok(exe.ancestors().nth(3).unwrap().to_owned());
    }
    #[cfg(windows)]
    if exe.file_name().is_some_and(|name| name.eq_ignore_ascii_case("Vellir.exe")) && crate::workspace::is_local_path(&exe) {
        return Ok(exe);
    }
    Err(io::ErrorKind::Unsupported.into())
}

/// macOS 原子交换两个完整应用包，失败时原位置不变。
#[cfg(target_os = "macos")]
fn swap_bundles(target: &Path, next: &Path) -> io::Result<()> {
    use std::ffi::CString;
    use std::os::unix::ffi::OsStrExt;
    let target = CString::new(target.as_os_str().as_bytes())?;
    let next = CString::new(next.as_os_str().as_bytes())?;
    // 两个路径在调用期间保持有效，且都在同一个文件系统内。
    if unsafe { libc::renamex_np(target.as_ptr(), next.as_ptr(), libc::RENAME_SWAP) } != 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

/// 仅在新窗口就绪后清理备份，恢复失败则保留完整目录。返回 false 表示原程序可重启。
fn replace_and_start(target: &Path, next: &Path, dir: &mut TempDir, command: &mut Command, _digest: [u8; 32]) -> io::Result<bool> {
    #[cfg(target_os = "macos")]
    if swap_bundles(target, next).is_err() {
        return Ok(false);
    }
    #[cfg(not(target_os = "macos"))]
    let previous = dir.path().join("previous");
    #[cfg(not(target_os = "macos"))]
    {
        if fs::rename(target, &previous).is_err() {
            return Ok(false);
        }
        dir.disable_cleanup(true);
        if fs::rename(next, target).is_err() {
            fs::rename(&previous, target)?;
            dir.disable_cleanup(false);
            return Ok(false);
        }
    }
    dir.disable_cleanup(true);
    let marker = dir.path().join("ready");
    command.env("VELLIR_UPDATE_STAGE", dir.path().file_name().unwrap());
    #[cfg(windows)]
    let launched = launch_verified(target, _digest, command);
    #[cfg(not(windows))]
    let launched = command.spawn();
    if let Ok(mut child) = launched {
        for _ in 0..300 {
            if marker.exists() {
                // Windows 旧程序仍在运行，由新进程稍后清理。
                dir.disable_cleanup(cfg!(windows));
                return Ok(true);
            }
            if child.try_wait()?.is_some() {
                break;
            }
            std::thread::sleep(Duration::from_millis(100));
        }
        // 大型工作区启动可能较慢，不强杀仍在运行的编辑器，也不销毁备份。
        if child.try_wait()?.is_none() {
            return Ok(true);
        }
    }
    #[cfg(target_os = "macos")]
    swap_bundles(target, next)?;
    #[cfg(not(target_os = "macos"))]
    {
        fs::rename(target, next)?;
        fs::rename(previous, target)?;
    }
    dir.disable_cleanup(false);
    Ok(false)
}

/// 新版首次构建窗口后通知旧进程。只允许访问程序旁本次更新生成的目录。
pub fn confirm_startup() {
    let Some(folder) = std::env::var_os("VELLIR_UPDATE_STAGE") else {
        return;
    };
    let Ok(target) = install_target() else {
        return;
    };
    if Path::new(&folder).file_name() != Some(folder.as_os_str()) || !folder.to_string_lossy().starts_with(".vellir-update-") {
        return;
    }
    let dir = target.with_file_name(folder);
    if !fs::symlink_metadata(&dir).is_ok_and(|meta| meta.is_dir()) {
        return;
    }
    let Ok(_ready) = File::create_new(dir.join("ready")) else {
        return;
    };
    #[cfg(windows)]
    let _ = std::thread::Builder::new().name("vellir-cleanup".into()).spawn(move || {
        for _ in 0..20 {
            std::thread::sleep(Duration::from_millis(300));
            if fs::remove_file(dir.join("previous")).is_ok() {
                let _ = fs::remove_file(dir.join("ready"));
                let _ = fs::remove_dir(&dir);
                break;
            }
        }
    });
}

/// Windows 会把临时文件复制成可执行文件，启动时锁住最终路径并复核副本。
#[cfg(windows)]
fn launch_verified(target: &Path, digest: [u8; 32], command: &mut Command) -> io::Result<std::process::Child> {
    use std::os::windows::fs::OpenOptionsExt;
    use windows_sys::Win32::Storage::FileSystem::FILE_SHARE_READ;
    let file = File::options().read(true).share_mode(FILE_SHARE_READ).open(target)?;
    let mut installed = PreparedUpdate { file, digest };
    installed.verify()?;
    command.spawn()
}

#[cfg(test)]
impl PreparedUpdate {
    /// 只用于离屏确认流程，不接触实际程序安装目录。
    pub(crate) fn for_dialog_test() -> Self {
        Self { file: tempfile::tempfile().unwrap(), digest: [0; 32] }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    /// 安装只使用完成校验的文件句柄，完整性错误必须在替换前终止。
    #[test]
    fn update_digest_and_rewind() {
        let mut staged = PreparedUpdate { file: tempfile::tempfile().unwrap(), digest: Sha256::digest(b"update").into() };
        staged.file.write_all(b"updat").unwrap();
        assert_eq!(staged.verify().unwrap_err().kind(), io::ErrorKind::InvalidData);
        staged.file.write_all(b"e").unwrap();
        staged.verify().unwrap();
        assert_eq!(staged.file.stream_position().unwrap(), 0);
    }

    /// 仅在测试目录内交换模拟程序，确认无法启动时原程序恢复。
    #[test]
    fn update_rollback_on_spawn_failure() {
        let root = tempfile::tempdir().unwrap();
        let mut dir = TempDir::new_in(root.path()).unwrap();
        let target = root.path().join("Vellir");
        let next = dir.path().join("new");
        fs::write(&target, b"old").unwrap();
        fs::write(&next, b"new").unwrap();
        let mut command = Command::new(root.path().join("missing"));
        assert!(!replace_and_start(&target, &next, &mut dir, &mut command, Sha256::digest(b"new").into()).unwrap());
        assert_eq!(fs::read(&target).unwrap(), b"old");
        assert_eq!(fs::read(&next).unwrap(), b"new");
    }

    /// 模拟新程序提前退出和正常报告就绪，确保只在收到确认时保留新版本。
    #[cfg(target_os = "macos")]
    #[test]
    fn update_waits_for_first_window() {
        let root = tempfile::tempdir().unwrap();
        let target = root.path().join("Vellir.app");
        fs::create_dir(&target).unwrap();
        fs::write(target.join("version"), b"old").unwrap();
        for ready in [false, true] {
            let mut dir = TempDir::new_in(root.path()).unwrap();
            let next = dir.path().join("Vellir.app");
            fs::create_dir(&next).unwrap();
            fs::write(next.join("version"), b"new").unwrap();
            let mut command = Command::new(if ready { "/usr/bin/touch" } else { "/usr/bin/false" });
            command.arg(dir.path().join("ready"));
            assert_eq!(replace_and_start(&target, &next, &mut dir, &mut command, Sha256::digest(b"new").into()).unwrap(), ready);
            assert_eq!(fs::read(target.join("version")).unwrap(), if ready { b"new" } else { b"old" });
        }
    }
}
