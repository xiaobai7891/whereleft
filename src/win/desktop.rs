//! Lets programs of another account take part in the session of the user: show windows, and give things names
//! under which others find them. Until the user signs out.

use std::io;
use std::ptr::null_mut;

use windows::Wdk::Foundation::OBJECT_ATTRIBUTES;
use windows::Wdk::Storage::FileSystem::NtOpenDirectoryObject;
use windows::Win32::Foundation::{HANDLE, HLOCAL, LocalFree, UNICODE_STRING};
use windows::Win32::Security::Authorization::{
    EXPLICIT_ACCESS_W, GetSecurityInfo, SE_WINDOW_OBJECT, SET_ACCESS, SetEntriesInAclW, SetSecurityInfo,
    TRUSTEE_IS_SID, TRUSTEE_W,
};
use windows::Win32::Security::{ACL, DACL_SECURITY_INFORMATION, NO_INHERITANCE, PSECURITY_DESCRIPTOR};
use windows::Win32::Storage::FileSystem::{READ_CONTROL, WRITE_DAC};
use windows::Win32::System::RemoteDesktop::ProcessIdToSessionId;
use windows::Win32::System::StationsAndDesktops::{
    CloseDesktop, CloseWindowStation, DESKTOP_CONTROL_FLAGS, DESKTOP_CREATEMENU, DESKTOP_CREATEWINDOW,
    DESKTOP_ENUMERATE, DESKTOP_READOBJECTS, DESKTOP_WRITEOBJECTS, OpenDesktopW, OpenWindowStationW,
};
use windows::Win32::UI::WindowsAndMessaging::{
    WINSTA_ACCESSCLIPBOARD, WINSTA_ACCESSGLOBALATOMS, WINSTA_ENUMDESKTOPS, WINSTA_ENUMERATE,
    WINSTA_EXITWINDOWS, WINSTA_READATTRIBUTES, WINSTA_READSCREEN,
};
use windows::core::{HSTRING, Owned, PWSTR, w};

use super::acl::{self, sid};

/// Not among them: listening to keys everywhere, and pictures of the screen. Without the right to sign out no
/// program starts that has to do with windows; the job it is in keeps it from using that.
const STATION: i32 = WINSTA_ENUMDESKTOPS
    | WINSTA_READATTRIBUTES
    | WINSTA_ACCESSCLIPBOARD
    | WINSTA_ACCESSGLOBALATOMS
    | WINSTA_ENUMERATE
    | WINSTA_EXITWINDOWS;
const DESKTOP: u32 = DESKTOP_READOBJECTS.0
    | DESKTOP_CREATEWINDOW.0
    | DESKTOP_CREATEMENU.0
    | DESKTOP_ENUMERATE.0
    | DESKTOP_WRITEOBJECTS.0;

/// To look for a name, to go through, and to make objects and folders of them.
const NAMES: u32 = 0xf;

/// `shows_windows`: without the right to take pictures of the screen, windows stay black.
pub fn admit(account: &str, shows_windows: bool) -> io::Result<()> {
    let change = (READ_CONTROL | WRITE_DAC).0;
    let screen = if shows_windows { WINSTA_READSCREEN } else { 0 };
    unsafe {
        let station = OpenWindowStationW(w!("WinSta0"), false, change)?;
        let given = give(HANDLE(station.0), account, (STATION | screen) as u32 | READ_CONTROL.0);
        let _ = CloseWindowStation(station);
        given?;
        let desktop = OpenDesktopW(w!("Default"), DESKTOP_CONTROL_FLAGS(0), false, change)?;
        let given = give(HANDLE(desktop.0), account, DESKTOP | READ_CONTROL.0);
        let _ = CloseDesktop(desktop);
        given?;
    }
    acl::admit(named_objects()?, account, NAMES | READ_CONTROL.0)
}

/// Where programs of this session find each other, by events and memory with a name.
fn named_objects() -> io::Result<Owned<HANDLE>> {
    let mut session = 0;
    unsafe { ProcessIdToSessionId(std::process::id(), &mut session) }?;
    let path = HSTRING::from(format!(r"\Sessions\{session}\BaseNamedObjects"));
    let size = (path.len() * size_of::<u16>()) as u16;
    let name = UNICODE_STRING { Length: size, MaximumLength: size, Buffer: PWSTR(path.as_ptr().cast_mut()) };
    let attributes = OBJECT_ATTRIBUTES {
        Length: size_of::<OBJECT_ATTRIBUTES>() as u32,
        ObjectName: &name,
        ..Default::default()
    };
    let mut directory = HANDLE::default();
    unsafe {
        NtOpenDirectoryObject(&mut directory, (READ_CONTROL | WRITE_DAC).0, &attributes).ok()?;
        Ok(Owned::new(directory))
    }
}

/// In place of what the account had there before.
unsafe fn give(object: HANDLE, account: &str, mask: u32) -> io::Result<()> {
    let mut account = sid(account)?;
    let name = PWSTR(account.as_mut_ptr().cast());
    let entry = EXPLICIT_ACCESS_W {
        grfAccessPermissions: mask,
        grfAccessMode: SET_ACCESS,
        grfInheritance: NO_INHERITANCE,
        Trustee: TRUSTEE_W { TrusteeForm: TRUSTEE_IS_SID, ptstrName: name, ..Default::default() },
    };
    let list = DACL_SECURITY_INFORMATION;
    let (mut old, mut new): (*mut ACL, *mut ACL) = (null_mut(), null_mut());
    let mut descriptor = PSECURITY_DESCRIPTOR::default();
    unsafe {
        let read = GetSecurityInfo(
            object,
            SE_WINDOW_OBJECT,
            list,
            None,
            None,
            Some(&mut old),
            None,
            Some(&mut descriptor),
        );
        read.ok()?;
        let mut result = SetEntriesInAclW(Some(&[entry]), Some(old), &mut new);
        if result.is_ok() {
            result = SetSecurityInfo(object, SE_WINDOW_OBJECT, list, None, None, Some(new), None);
        }
        LocalFree(Some(HLOCAL(new.cast())));
        LocalFree(Some(HLOCAL(descriptor.0)));
        Ok(result.ok()?)
    }
}
