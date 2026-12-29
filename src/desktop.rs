//! 将系统关联程序、文件定位和打印预览与编辑器命令分开。

use std::io;
use std::path::Path;

pub enum Target<'a> {
    Url(&'a str),
    Attachment(&'a Path),
    ExportedFile(&'a Path),
    Folder(&'a Path),
    Reveal(&'a Path),
}

/// 沿用 macOS 系统打开方式，并异步回收子进程避免僵尸进程累积。
#[cfg(not(windows))]
pub fn open(target: Target<'_>) -> io::Result<()> {
    let mut command = std::process::Command::new("/usr/bin/open");
    match target {
        Target::Url(url) => command.arg(url),
        Target::Attachment(path) | Target::ExportedFile(path) | Target::Folder(path) => {
            command.arg(path)
        }
        Target::Reveal(path) => command.arg("-R").arg(path),
    };
    let mut child = command.spawn()?;
    let _ = std::thread::Builder::new()
        .name("vellir-open-reaper".to_owned())
        .spawn(move || {
            let _ = child.wait();
        });
    Ok(())
}

/// 将本地路径或受支持的链接直接交给 Windows 外壳，不拼接命令行。
#[cfg(windows)]
pub fn open(target: Target<'_>) -> io::Result<()> {
    use std::ffi::OsStr;
    use std::os::windows::ffi::OsStrExt;
    use std::ptr::null;
    use windows_sys::Win32::System::Com::{COINIT_APARTMENTTHREADED, COINIT_DISABLE_OLE1DDE, CoInitializeEx, CoTaskMemFree, CoUninitialize};
    use windows_sys::Win32::UI::Shell::{ILCreateFromPathW, SEE_MASK_FLAG_NO_UI, SHELLEXECUTEINFOW, SHOpenFolderAndSelectItems, ShellExecuteExW};
    use windows_sys::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;

    let (value, reveal) = match target {
        Target::Url(url) => (OsStr::new(url), false),
        Target::Attachment(path) => (path.as_os_str(), !can_open_attachment(path)),
        Target::ExportedFile(path) => (path.as_os_str(), false),
        Target::Folder(path) => (path.as_os_str(), false),
        Target::Reveal(path) => (path.as_os_str(), true),
    };
    let mut wide: Vec<u16> = value.encode_wide().collect();
    if wide.contains(&0) {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    wide.push(0);

    // 路径缓冲在调用期间有效，按 COM 初始化结果成对释放资源（兼容调用线程已为 MTA 的场景）。
    unsafe {
        const RPC_E_CHANGED_MODE: i32 = 0x80010106u32 as i32;
        let hr = CoInitializeEx(null(), (COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE) as u32);
        let should_uninit = hr >= 0;
        if hr < 0 && hr != RPC_E_CHANGED_MODE {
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
                fMask: SEE_MASK_FLAG_NO_UI,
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
        if should_uninit {
            CoUninitialize();
        }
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
