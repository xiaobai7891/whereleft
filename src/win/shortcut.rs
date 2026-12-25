//! What a shortcut leads to.

use std::ffi::OsString;
use std::os::windows::ffi::OsStringExt;
use std::path::{Path, PathBuf};

use windows::Win32::Foundation::HWND;
use windows::Win32::System::Com::{CLSCTX_INPROC_SERVER, CoCreateInstance, IPersistFile, STGM_READ};
use windows::Win32::System::Environment::ExpandEnvironmentStringsW;
use windows::Win32::UI::Shell::{
    IShellLinkDataList, IShellLinkW, SLDF_RUNAS_USER, SLR_NO_UI, SLR_NOSEARCH, SLR_NOTRACK, SLR_NOUPDATE,
    ShellLink,
};
use windows::core::{HSTRING, Interface};

use crate::history::path_key;

#[derive(Debug, PartialEq)]
pub struct Shortcut {
    pub target: PathBuf,
    pub args: String,
    /// Empty when it says nothing about that.
    pub dir: PathBuf,
    /// When it has one of its own: from which file, and which one in it.
    pub icon: Option<(PathBuf, i32)>,
    pub as_admin: bool,
}

/// `None` when it leads to something that has no path, such as an app from the store. The calling thread needs
/// COM.
pub fn read(link: &Path) -> Option<Shortcut> {
    unsafe {
        let shortcut: IShellLinkW = CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER).ok()?;
        shortcut.cast::<IPersistFile>().ok()?.Load(&HSTRING::from(link.as_os_str()), STGM_READ).ok()?;

        // it may have been moved together with the program. Nothing is searched for, changed or asked
        const FOR_A_SECOND: u32 = 1_000 << 16;
        let how = SLR_NO_UI.0 | SLR_NOUPDATE.0 | SLR_NOSEARCH.0 | SLR_NOTRACK.0;
        let _ = shortcut.Resolve(HWND::default(), FOR_A_SECOND | how as u32);

        // longer than anything Windows puts into a shortcut
        let mut buffer = vec![0u16; 32_768];
        shortcut.GetPath(&mut buffer, std::ptr::null_mut(), 0).ok()?;
        let target = PathBuf::from(text(&buffer));
        if target.as_os_str().is_empty() || is_a_picture_only(&target) {
            return None;
        }
        buffer.fill(0);
        shortcut.GetArguments(&mut buffer).ok()?;
        let args = text(&buffer).to_string_lossy().into_owned();
        buffer.fill(0);
        let dir = shortcut.GetWorkingDirectory(&mut buffer).map(|()| expand(&text(&buffer)));
        buffer.fill(0);
        let mut index = 0;
        let icon = shortcut.GetIconLocation(&mut buffer, &mut index).map(|()| expand(&text(&buffer)));
        let flags = shortcut.cast::<IShellLinkDataList>().and_then(|data| data.GetFlags());
        Some(Shortcut {
            args,
            dir: dir.unwrap_or_default(),
            icon: icon
                .ok()
                .filter(|icon| !icon.as_os_str().is_empty() && (*icon != target || index != 0))
                .map(|icon| (icon, index)),
            as_admin: flags.is_ok_and(|flags| flags & SLDF_RUNAS_USER.0 as u32 != 0),
            target,
        })
    }
}

/// Some installers put the picture of a program there and let Windows find the program itself.
fn is_a_picture_only(target: &Path) -> bool {
    let windows = PathBuf::from(std::env::var_os("windir").unwrap_or_default());
    let pictures = path_key(&windows.join("Installer"));
    target.ancestors().any(|folder| path_key(folder) == pictures)
}

fn text(buffer: &[u16]) -> OsString {
    OsString::from_wide(buffer.split(|unit| *unit == 0).next().unwrap_or_default())
}

/// Such as `%SystemRoot%`.
fn expand(path: &OsString) -> PathBuf {
    let mut expanded = vec![0u16; 32_768];
    let length = unsafe { ExpandEnvironmentStringsW(&HSTRING::from(path.as_os_str()), Some(&mut expanded)) };
    if length == 0 || length as usize > expanded.len() { path.into() } else { text(&expanded).into() }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::win::Com;
    use windows::core::PCWSTR;

    /// Path, arguments, folder and icon of a shortcut that is made for the test.
    fn round_trip(
        target: &str,
        args: &str,
        dir: &str,
        icon: (&str, i32),
        as_admin: bool,
    ) -> Option<Shortcut> {
        let folder = tempfile::tempdir().unwrap();
        let file = folder.path().join("快捷 方式.lnk");
        make(&file, target, args, dir, icon, as_admin);
        read(&file)
    }

    fn make(file: &Path, target: &str, args: &str, dir: &str, icon: (&str, i32), as_admin: bool) {
        unsafe {
            let link: IShellLinkW = CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER).unwrap();
            if !target.is_empty() {
                link.SetPath(&HSTRING::from(target)).unwrap();
            }
            link.SetArguments(&HSTRING::from(args)).unwrap();
            link.SetWorkingDirectory(&HSTRING::from(dir)).unwrap();
            link.SetIconLocation(&HSTRING::from(icon.0), icon.1).unwrap();
            if as_admin {
                let data: IShellLinkDataList = link.cast().unwrap();
                data.SetFlags(data.GetFlags().unwrap() | SLDF_RUNAS_USER.0 as u32).unwrap();
            }
            let path = HSTRING::from(file.as_os_str());
            link.cast::<IPersistFile>().unwrap().Save(PCWSTR(path.as_ptr()), true).unwrap();
        }
    }

    #[test]
    fn a_shortcut_says_how_the_program_is_started() {
        const NOTEPAD: &str = r"C:\Windows\System32\notepad.exe";
        let _com = Com::start();
        let plain = Shortcut {
            target: NOTEPAD.into(),
            args: String::new(),
            dir: PathBuf::new(),
            icon: None,
            as_admin: false,
        };
        assert_eq!(round_trip(NOTEPAD, "", "", ("", 0), false).as_ref(), Some(&plain));
        assert_eq!(round_trip(NOTEPAD, "", "", (NOTEPAD, 0), false), Some(plain));

        let long = format!(r#"--profile "a b" {}"#, "长".repeat(3_000));
        let full = round_trip(NOTEPAD, &long, r"E:\工作", (r"%SystemRoot%\System32\shell32.dll", -16), true);
        let windows = std::env::var("SystemRoot").unwrap();
        let expected = Shortcut {
            target: NOTEPAD.into(),
            args: long,
            dir: r"E:\工作".into(),
            icon: Some((format!(r"{windows}\System32\shell32.dll").into(), -16)),
            as_admin: true,
        };
        assert_eq!(full, Some(expected));
    }

    #[test]
    fn it_can_be_moved_together_with_the_program() {
        const TOOL: &str = r"bin\tool.exe";
        let _com = Com::start();
        let dir = tempfile::tempdir().unwrap();
        let [before, after] = ["before", "after"].map(|name| dir.path().join(name));
        std::fs::create_dir_all(before.join("bin")).unwrap();
        std::fs::write(before.join(TOOL), "").unwrap();
        make(&before.join("tool.lnk"), before.join(TOOL).to_str().unwrap(), "", "", ("", 0), false);
        std::fs::rename(&before, &after).unwrap();
        let target = || read(&after.join("tool.lnk")).unwrap().target;
        // Windows may write the folder in another way
        assert_eq!(target().canonicalize().unwrap(), after.join(TOOL).canonicalize().unwrap());
        // without the program it still says where that was
        std::fs::remove_file(after.join(TOOL)).unwrap();
        assert!(target().ends_with(TOOL));
    }

    #[test]
    fn what_has_no_path_is_left_alone() {
        let _com = Com::start();
        assert_eq!(round_trip("", "", "", ("", 0), false), None);
        assert_eq!(round_trip(r"C:\Windows\Installer\{1-2}\icon.exe", "", "", ("", 0), false), None);
        assert_eq!(read(Path::new(r"C:\nope.lnk")), None);
        let dir = tempfile::tempdir().unwrap();
        let broken = dir.path().join("broken.lnk");
        std::fs::write(&broken, "this is no shortcut").unwrap();
        assert_eq!(read(&broken), None);
    }
}
