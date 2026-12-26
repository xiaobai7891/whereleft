//! Where programs of another account have their windows: at a place of their own, or on the desktop of the user
//! together with everything else. What the account is given there lasts until the user signs out.

use std::fs::File;
use std::io;
use std::os::windows::io::FromRawHandle;
use std::ptr::null_mut;

use windows::Wdk::Foundation::OBJECT_ATTRIBUTES;
use windows::Wdk::Storage::FileSystem::NtOpenDirectoryObject;
use windows::Win32::Foundation::{HANDLE, HLOCAL, LocalFree, UNICODE_STRING};
use windows::Win32::Security::Authorization::{
    EXPLICIT_ACCESS_W, GetSecurityInfo, REVOKE_ACCESS, SE_WINDOW_OBJECT, SET_ACCESS, SetEntriesInAclW,
    SetSecurityInfo, TRUSTEE_IS_SID, TRUSTEE_W,
};
use windows::Win32::Security::{
    ACL, DACL_SECURITY_INFORMATION, NO_INHERITANCE, PSECURITY_DESCRIPTOR, SetUserObjectSecurity,
};
use windows::Win32::Storage::FileSystem::{READ_CONTROL, WRITE_DAC};
use windows::Win32::System::RemoteDesktop::ProcessIdToSessionId;
use windows::Win32::System::StationsAndDesktops::{
    CloseDesktop, CloseWindowStation, CreateDesktopW, CreateWindowStationW, DESKTOP_CONTROL_FLAGS,
    DESKTOP_CREATEMENU, DESKTOP_CREATEWINDOW, DESKTOP_ENUMERATE, DESKTOP_READOBJECTS, DESKTOP_WRITEOBJECTS,
    GetProcessWindowStation, GetUserObjectInformationW, HDESK, HWINSTA, OpenDesktopW, OpenWindowStationW,
    SetProcessWindowStation, UOI_NAME,
};
use windows::Win32::System::SystemServices::MAXIMUM_ALLOWED;
use windows::Win32::UI::WindowsAndMessaging::{
    WINSTA_ACCESSCLIPBOARD, WINSTA_ACCESSGLOBALATOMS, WINSTA_ENUMDESKTOPS, WINSTA_ENUMERATE,
    WINSTA_EXITWINDOWS, WINSTA_READATTRIBUTES, WINSTA_READSCREEN,
};
use windows::core::{HSTRING, PCWSTR, PWSTR, w};

use super::acl::{self, Descriptor, sid};

/// Not among them: listening to keys everywhere. Without the right to take pictures of the screen windows stay black,
/// and without the right to sign out no program starts that has to do with windows; the job it is in keeps it from
/// using that.
const STATION: i32 = WINSTA_READSCREEN
    | WINSTA_ENUMDESKTOPS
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

/// `to_desktop`: to that of the user. Otherwise what it was given there before is taken back.
pub fn admit(account: &str, to_desktop: bool) -> io::Result<()> {
    let change = (READ_CONTROL | WRITE_DAC).0;
    let mask = |rights| to_desktop.then_some(rights | READ_CONTROL.0);
    unsafe {
        let station = OpenWindowStationW(w!("WinSta0"), false, change)?;
        let given = give(HANDLE(station.0), account, mask(STATION as u32));
        let _ = CloseWindowStation(station);
        given?;
        let desktop = OpenDesktopW(w!("Default"), DESKTOP_CONTROL_FLAGS(0), false, change)?;
        let given = give(HANDLE(desktop.0), account, mask(DESKTOP));
        let _ = CloseDesktop(desktop);
        given?;
    }
    acl::admit(named_objects()?, account, NAMES | READ_CONTROL.0)
}

/// A window station of its own. Nobody sees the windows in there, and the windows, the clipboard, the screen and the
/// keys of the user are out of reach. It is gone when the last program in it has ended.
pub struct Elsewhere {
    station: HWINSTA,
    desktop: HDESK,
    /// For programs that are to start there.
    pub name: String,
}

// handles are numbers
unsafe impl Send for Elsewhere {}
unsafe impl Sync for Elsewhere {}

impl Elsewhere {
    /// For the accounts `who`, and ours has to be among them. Only administrators can give it a name. Otherwise it is
    /// the one that belongs to the sign-in, which may be there already.
    pub fn new(name: Option<&str>, who: &[&str]) -> io::Result<Self> {
        let name = name.map(HSTRING::from);
        let who: String = who.iter().map(|who| format!("(A;;GA;;;{who})")).collect();
        let descriptor = Descriptor::parse(&format!("D:P{who}(A;;GA;;;SY)"))?;
        let security = descriptor.attributes();
        let security = Some(&raw const security);
        unsafe {
            let name = name.as_ref().map_or(PCWSTR::null(), |name| PCWSTR(name.as_ptr()));
            let station = CreateWindowStationW(name, 0, MAXIMUM_ALLOWED, security)?;
            let mut elsewhere = Self { station, desktop: HDESK::default(), name: String::new() };
            let what = DACL_SECURITY_INFORMATION;
            SetUserObjectSecurity(HANDLE(station.0), &what, descriptor.as_ptr())?;
            // a desktop is made where the program itself is
            let before = GetProcessWindowStation()?;
            SetProcessWindowStation(station)?;
            let desktop =
                CreateDesktopW(w!("Default"), None, None, DESKTOP_CONTROL_FLAGS(0), DESKTOP, security);
            let is_back = SetProcessWindowStation(before);
            elsewhere.desktop = desktop?;
            is_back?;
            let mut name = [0u16; 256];
            let size = size_of_val(&name) as u32;
            let handle = HANDLE(station.0);
            GetUserObjectInformationW(handle, UOI_NAME, Some(name.as_mut_ptr().cast()), size, None)?;
            let end = name.iter().position(|unit| *unit == 0).unwrap_or_default();
            elsewhere.name = format!(r"{}\Default", String::from_utf16_lossy(&name[..end]));
            Ok(elsewhere)
        }
    }
}

impl Drop for Elsewhere {
    fn drop(&mut self) {
        unsafe {
            let _ = CloseDesktop(self.desktop);
            let _ = CloseWindowStation(self.station);
        }
    }
}

/// Where programs of this session find each other, by events and memory with a name.
fn named_objects() -> io::Result<File> {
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
        Ok(File::from_raw_handle(directory.0))
    }
}

/// In place of what the account had there before.
unsafe fn give(object: HANDLE, account: &str, mask: Option<u32>) -> io::Result<()> {
    let mut account = sid(account)?;
    let name = PWSTR(account.as_mut_ptr().cast());
    let entry = EXPLICIT_ACCESS_W {
        grfAccessPermissions: mask.unwrap_or_default(),
        grfAccessMode: if mask.is_some() { SET_ACCESS } else { REVOKE_ACCESS },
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
