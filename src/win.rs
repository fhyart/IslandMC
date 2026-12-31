//! Windows: выбор файлов, корзина, ярлыки, открытие папок.
use crate::net::Res;
use std::path::{Path, PathBuf};
use windows::core::{w, Interface, HSTRING, PCWSTR};
use windows::Win32::System::Com::*;
use windows::Win32::UI::Shell::Common::COMDLG_FILTERSPEC;
use windows::Win32::UI::Shell::*;
use windows::Win32::UI::WindowsAndMessaging::{SW_SHOWMINNOACTIVE, SW_SHOWNORMAL};

/// Диалоги живут в потоке команды: ему нужен свой COM.
pub struct Com;
impl Com {
    pub fn new() -> Self {
        unsafe { let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED); }
        Com
    }
}
impl Drop for Com {
    fn drop(&mut self) {
        unsafe { CoUninitialize() }
    }
}

pub enum Ask<'a> {
    Dir,
    Open { name: &'a str, ext: &'a str, many: bool },
    Save { name: &'a str, ext: &'a str, file: &'a str },
}
fn path(i: &IShellItem) -> Option<PathBuf> {
    unsafe {
        let p = i.GetDisplayName(SIGDN_FILESYSPATH).ok()?;
        let s = p.to_string().ok();
        CoTaskMemFree(Some(p.0 as _));
        s.map(PathBuf::from)
    }
}
/// Пустой список: человек передумал.
pub fn ask(a: Ask) -> Vec<PathBuf> {
    let _c = Com::new();
    let own = Some(crate::main_window());
    let mut out = vec![];
    let _ = (|| -> windows::core::Result<()> {
        unsafe {
            if let Ask::Save { name, ext, file } = a {
                let d: IFileSaveDialog = CoCreateInstance(&FileSaveDialog, None, CLSCTX_ALL)?;
                let (n, e) = (HSTRING::from(name), HSTRING::from(format!("*.{ext}")));
                d.SetFileTypes(&[COMDLG_FILTERSPEC { pszName: PCWSTR(n.as_ptr()), pszSpec: PCWSTR(e.as_ptr()) }])?;
                d.SetDefaultExtension(&HSTRING::from(ext))?;
                d.SetFileName(&HSTRING::from(file))?;
                d.Show(own)?;
                out.extend(path(&d.GetResult()?));
                return Ok(());
            }
            let d: IFileOpenDialog = CoCreateInstance(&FileOpenDialog, None, CLSCTX_ALL)?;
            let mut o = d.GetOptions()? | FOS_FORCEFILESYSTEM;
            if let Ask::Open { name, ext, many } = a {
                let (n, e) = (HSTRING::from(name), HSTRING::from(ext));
                d.SetFileTypes(&[COMDLG_FILTERSPEC { pszName: PCWSTR(n.as_ptr()), pszSpec: PCWSTR(e.as_ptr()) }])?;
                if many {
                    o |= FOS_ALLOWMULTISELECT;
                }
            } else {
                o |= FOS_PICKFOLDERS;
            }
            d.SetOptions(o)?;
            d.Show(own)?;
            let l = d.GetResults()?;
            for k in 0..l.GetCount()? {
                out.extend(path(&l.GetItemAt(k)?));
            }
        }
        Ok(())
    })();
    out
}

/// Удаление всегда через корзину.
pub fn recycle(p: &Path) -> Res<()> {
    if !p.exists() {
        return Ok(());
    }
    let mut f: Vec<u16> = p.to_string_lossy().encode_utf16().collect();
    f.extend([0, 0]);
    let mut o = SHFILEOPSTRUCTW { wFunc: FO_DELETE, pFrom: PCWSTR(f.as_ptr()), fFlags: (FOF_ALLOWUNDO | FOF_NOCONFIRMATION | FOF_SILENT | FOF_NOERRORUI).0 as u16, ..Default::default() };
    let r = unsafe { SHFileOperationW(&mut o) };
    if r != 0 || o.fAnyOperationsAborted.as_bool() || p.exists() {
        return Err(format!("«{}» не удалось убрать в корзину: возможно, файлы заняты", p.file_name().unwrap_or_default().to_string_lossy()));
    }
    Ok(())
}

pub fn open(p: &Path) {
    let _c = Com::new();
    unsafe { ShellExecuteW(None, w!("open"), &HSTRING::from(p.as_os_str()), None, None, SW_SHOWNORMAL) };
}
pub fn browse(u: &str) -> Res<()> {
    if !u.starts_with("https://") {
        return Err("Открываются только адреса https".into());
    }
    let _c = Com::new();
    unsafe { ShellExecuteW(None, w!("open"), &HSTRING::from(u), None, None, SW_SHOWNORMAL) };
    Ok(())
}

pub fn desktop() -> Option<PathBuf> {
    unsafe {
        let p = SHGetKnownFolderPath(&FOLDERID_Desktop, KF_FLAG_DEFAULT, None).ok()?;
        let s = p.to_string().ok();
        CoTaskMemFree(Some(p.0 as _));
        s.map(PathBuf::from)
    }
}
pub fn shortcut(to: &Path, args: &str, about: &str) -> Res<()> {
    let _c = Com::new();
    let exe = std::env::current_exe().map_err(|_| "Лаунчер не нашёл сам себя")?;
    (|| -> windows::core::Result<()> {
        unsafe {
            let l: IShellLinkW = CoCreateInstance(&ShellLink, None, CLSCTX_ALL)?;
            l.SetPath(&HSTRING::from(exe.as_os_str()))?;
            l.SetArguments(&HSTRING::from(args))?;
            l.SetDescription(&HSTRING::from(about))?;
            l.SetWorkingDirectory(&HSTRING::from(exe.parent().unwrap_or(Path::new("")).as_os_str()))?;
            l.SetShowCmd(SW_SHOWMINNOACTIVE)?;
            l.cast::<IPersistFile>()?.Save(&HSTRING::from(to.as_os_str()), true)
        }
    })().map_err(|e| format!("Ярлык не создался: {}", e.message()))
}
