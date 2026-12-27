//! 将系统关联程序、文件定位和打印预览与编辑器命令分开。

use std::io;
use std::path::Path;

pub enum Target<'a> {
    Url(&'a str),
    Attachment(&'a Path),
    Folder(&'a Path),
    Reveal(&'a Path),
    PrintPreview(&'a Path),
}

/// 沿用 macOS 系统打开方式，仅打印任务在导出线程等待启动结果。
#[cfg(not(windows))]
pub fn open(target: Target<'_>) -> io::Result<()> {
    let mut command = std::process::Command::new("/usr/bin/open");
    match target {
        Target::Url(url) => command.arg(url),
        Target::Attachment(path) | Target::Folder(path) => command.arg(path),
        Target::Reveal(path) => command.arg("-R").arg(path),
        Target::PrintPreview(path) => {
            let status = command.arg(path).status()?;
            if !status.success() {
                return Err(io::Error::other(format!("打开打印预览失败（{status}）")));
            }
            return Ok(());
        }
    };
    command.spawn().map(|_| ())
}

/// 将本地路径或受支持的链接直接交给 Windows 外壳，不拼接命令行。
#[cfg(windows)]
pub fn open(target: Target<'_>) -> io::Result<()> {
    use std::ffi::OsStr;
    use std::os::windows::ffi::OsStrExt;
    use std::ptr::null;
    use windows_sys::Win32::System::Com::{COINIT_APARTMENTTHREADED, COINIT_DISABLE_OLE1DDE, CoInitializeEx, CoTaskMemFree, CoUninitialize};
    use windows_sys::Win32::UI::Shell::{ILCreateFromPathW, SEE_MASK_FLAG_NO_UI, SEE_MASK_NOASYNC, SHELLEXECUTEINFOW, SHOpenFolderAndSelectItems, ShellExecuteExW};
    use windows_sys::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;

    let (value, reveal) = match target {
        Target::Url(url) => (OsStr::new(url), false),
        Target::Attachment(path) => (path.as_os_str(), !can_open_attachment(path)),
        Target::Folder(path) | Target::PrintPreview(path) => (path.as_os_str(), false),
        Target::Reveal(path) => (path.as_os_str(), true),
    };
    let mut wide: Vec<u16> = value.encode_wide().collect();
    if wide.contains(&0) {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    wide.push(0);

    // 路径缓冲在调用期间有效，两个分支都在退出前释放本次初始化和外壳分配的资源。
    unsafe {
        let hr = CoInitializeEx(null(), (COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE) as u32);
        if hr < 0 {
            return Err(io::Error::from_raw_os_error(hr));
        }
        let result = if reveal {
            let item = ILCreateFromPathW(wide.as_ptr());
            if item.is_null() {
                Err(io::ErrorKind::NotFound.into())
            } else {
                let hr = SHOpenFolderAndSelectItems(item, 0, null(), 0);
                CoTaskMemFree(item.cast());
                if hr < 0 {
                    Err(io::Error::from_raw_os_error(hr))
                } else {
                    Ok(())
                }
            }
        } else {
            let mut info = SHELLEXECUTEINFOW {
                cbSize: size_of::<SHELLEXECUTEINFOW>() as u32,
                fMask: SEE_MASK_NOASYNC | SEE_MASK_FLAG_NO_UI,
                lpVerb: windows_sys::w!("open"),
                lpFile: wide.as_ptr(),
                nShow: SW_SHOWNORMAL,
                ..std::mem::zeroed()
            };
            if ShellExecuteExW(&mut info) == 0 {
                Err(io::Error::last_os_error())
            } else {
                Ok(())
            }
        };
        CoUninitialize();
        result
    }
}

/// 文稿中的程序、脚本、快捷方式和未知附件只在资源管理器中定位。
#[cfg(any(windows, test))]
fn can_open_attachment(path: &Path) -> bool {
    path.extension().and_then(|ext| ext.to_str()).is_some_and(|ext| {
        ["pdf", "png", "jpg", "jpeg", "gif", "webp", "bmp", "mp3", "mp4", "wav", "mov"].iter().any(|allowed| ext.eq_ignore_ascii_case(allowed))
    })
}

/// 避免双扩展名伪装的程序被当作普通图片启动。
#[test]
fn attachment_types_are_explicit() {
    for name in ["记录.PDF", "image.JpG", "a & b.png", "v1.2.webp"] {
        assert!(can_open_attachment(Path::new(name)));
    }
    for name in ["run.exe", "run.cmd", "icon.png.lnk", "link.url", "script.bat", "view.html", "file"] {
        assert!(!can_open_attachment(Path::new(name)));
    }
}
