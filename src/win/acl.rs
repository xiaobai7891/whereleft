//! Who may do what with a folder: entries of our own in its access list, added and taken out again. The entries
//! of others stay as they are. The functions Windows has for this do more: they work out again what every file
//! inherits, and folders that were set apart from the one around them begin to inherit from it.

use std::ffi::c_void;
use std::fs;
use std::io;
use std::os::windows::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::ptr::null_mut;

use windows::Win32::Foundation::{ERROR_CANCELLED, ERROR_INSUFFICIENT_BUFFER, HANDLE, HLOCAL, LocalFree};
use windows::Win32::Security::Authorization::{
    ConvertSidToStringSidW, ConvertStringSecurityDescriptorToSecurityDescriptorW, ConvertStringSidToSidW,
};
use windows::Win32::Security::{
    ACL, CONTAINER_INHERIT_ACE, DACL_SECURITY_INFORMATION, GetKernelObjectSecurity, GetLengthSid,
    GetSecurityDescriptorControl, GetSecurityDescriptorDacl, GetSecurityDescriptorOwner, INHERIT_ONLY_ACE,
    INHERITED_ACE, InitializeSecurityDescriptor, IsValidAcl, OBJECT_INHERIT_ACE, OBJECT_SECURITY_INFORMATION,
    OWNER_SECURITY_INFORMATION, PSECURITY_DESCRIPTOR, PSID, SE_DACL_AUTO_INHERIT_REQ, SE_DACL_AUTO_INHERITED,
    SE_DACL_PROTECTED, SECURITY_DESCRIPTOR, SECURITY_DESCRIPTOR_CONTROL, SetKernelObjectSecurity,
    SetSecurityDescriptorControl, SetSecurityDescriptorDacl, SetSecurityDescriptorOwner,
};
use windows::Win32::Storage::FileSystem::{
    CreateFileW, DELETE, FILE_ACCESS_RIGHTS, FILE_APPEND_DATA, FILE_DELETE_CHILD, FILE_EXECUTE,
    FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT, FILE_GENERIC_EXECUTE, FILE_GENERIC_READ,
    FILE_GENERIC_WRITE, FILE_READ_ATTRIBUTES, FILE_READ_DATA, FILE_READ_EA, FILE_SHARE_DELETE,
    FILE_SHARE_READ, FILE_SHARE_WRITE, FILE_TRAVERSE, FILE_WRITE_ATTRIBUTES, FILE_WRITE_DATA, FILE_WRITE_EA,
    GetVolumeInformationW, GetVolumePathNameW, OPEN_EXISTING, READ_CONTROL, SYNCHRONIZE, WRITE_DAC,
    WRITE_OWNER,
};
use windows::Win32::System::SystemServices::{
    ACCESS_ALLOWED_ACE_TYPE, ACCESS_DENIED_ACE_TYPE, FILE_PERSISTENT_ACLS, SECURITY_DESCRIPTOR_REVISION,
};
use windows::core::{HSTRING, Owned, PCWSTR, PWSTR};

use crate::isolation::{Access, Entry};

/// Everyone, signed in users, users of this computer, and whoever sits in front of it.
const ANYBODY: [&str; 4] = ["S-1-1-0", "S-1-5-11", "S-1-5-32-545", "S-1-5-4"];

/// How many files pass between two reports.
const REPORT_EVERY: u64 = 200;

/// The bytes of a security identifier.
pub(super) fn sid(text: &str) -> io::Result<Vec<u8>> {
    let mut sid = PSID::default();
    unsafe {
        ConvertStringSidToSidW(&HSTRING::from(text), &mut sid)?;
        let bytes = bytes_of(sid);
        LocalFree(Some(HLOCAL(sid.0)));
        Ok(bytes)
    }
}

unsafe fn bytes_of(sid: PSID) -> Vec<u8> {
    unsafe { std::slice::from_raw_parts(sid.0.cast::<u8>(), GetLengthSid(sid) as usize) }.to_vec()
}

/// In the form that starts with `S-1-`.
pub fn to_text(sid: PSID) -> io::Result<String> {
    let mut text = PWSTR::null();
    unsafe {
        ConvertSidToStringSidW(sid, &mut text)?;
        let copy = String::from_utf16_lossy(text.as_wide());
        LocalFree(Some(HLOCAL(text.0.cast())));
        Ok(copy)
    }
}

impl Access {
    fn kind(self) -> u8 {
        let kind = match self {
            Self::Look | Self::Read | Self::Change => ACCESS_ALLOWED_ACE_TYPE,
            Self::Keep | Self::Hide => ACCESS_DENIED_ACE_TYPE,
        };
        kind as u8
    }

    fn mask(self) -> u32 {
        // never deny the two that every kind of access asks for along with its own
        let write = FILE_WRITE_DATA | FILE_APPEND_DATA | FILE_WRITE_EA | FILE_WRITE_ATTRIBUTES;
        let mask = match self {
            Self::Look => READ_CONTROL | SYNCHRONIZE | FILE_READ_ATTRIBUTES | FILE_TRAVERSE,
            Self::Read => FILE_GENERIC_READ | FILE_GENERIC_EXECUTE,
            Self::Change => FILE_GENERIC_READ | FILE_GENERIC_EXECUTE | FILE_GENERIC_WRITE | DELETE,
            Self::Keep => write | DELETE | FILE_DELETE_CHILD | WRITE_DAC | WRITE_OWNER,
            Self::Hide => FILE_READ_DATA | FILE_READ_EA | FILE_EXECUTE,
        };
        mask.0
    }

    /// Whether it is for everything inside as well.
    fn goes_down(self) -> bool {
        self != Self::Look
    }
}

const GOES_DOWN: u8 = (OBJECT_INHERIT_ACE.0 | CONTAINER_INHERIT_ACE.0) as u8;
const INHERITED: u8 = INHERITED_ACE.0 as u8;

/// One line of an access list, as it lies in memory.
#[derive(Clone, Debug, PartialEq)]
struct Ace {
    kind: u8,
    flags: u8,
    /// What it is about, followed by who, for the kinds that are of interest here.
    body: Vec<u8>,
}

impl Ace {
    fn new(entry: &Entry, is_folder: bool) -> io::Result<Self> {
        let flags = if is_folder && entry.access.goes_down() { GOES_DOWN } else { 0 };
        let body = [entry.access.mask().to_le_bytes().to_vec(), sid(&entry.who)?].concat();
        Ok(Self { kind: entry.access.kind(), flags, body })
    }

    fn is_inherited(&self) -> bool {
        self.flags & INHERITED != 0
    }

    fn is_for(&self, sids: &[Vec<u8>]) -> bool {
        let is_plain = [ACCESS_ALLOWED_ACE_TYPE, ACCESS_DENIED_ACE_TYPE].contains(&u32::from(self.kind));
        is_plain && self.body.get(4..).is_some_and(|sid| sids.iter().any(|other| other == sid))
    }

    fn mask(&self) -> u32 {
        self.body.first_chunk().map_or(0, |mask| u32::from_le_bytes(*mask))
    }

    /// The same for something inside.
    fn inherited(&self, is_folder: bool) -> Self {
        let flags = if is_folder { self.flags & GOES_DOWN } else { 0 };
        Self { flags: flags | INHERITED, ..self.clone() }
    }
}

/// Puts `new` in the place of all entries for `sids`, either of the inherited ones or of the others. First comes
/// what is not inherited, and in both parts what is denied.
fn replace(aces: &[Ace], sids: &[Vec<u8>], new: Vec<Ace>, inherited: bool) -> Vec<Ace> {
    let is_replaced = |ace: &&Ace| ace.is_inherited() == inherited && ace.is_for(sids);
    let kept: Vec<Ace> = aces.iter().filter(|ace| !is_replaced(ace)).cloned().collect();
    let split = kept.iter().position(Ace::is_inherited).unwrap_or(kept.len());
    let (own, from_above) = kept.split_at(split);
    let (denied, allowed): (Vec<_>, Vec<_>) =
        new.into_iter().partition(|ace| u32::from(ace.kind) == ACCESS_DENIED_ACE_TYPE);
    if inherited {
        [own, &denied, from_above, &allowed].concat()
    } else {
        [&denied, own, &allowed, from_above].concat()
    }
}

/// A file or a folder, opened for looking at its access list and changing it. A link is opened itself.
struct Object(Owned<HANDLE>);

struct List {
    aces: Vec<Ace>,
    revision: u8,
    control: SECURITY_DESCRIPTOR_CONTROL,
}

impl Object {
    fn open(path: &Path, access: FILE_ACCESS_RIGHTS) -> io::Result<Self> {
        let handle = unsafe {
            Owned::new(CreateFileW(
                &long(path),
                access.0,
                FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
                None,
                OPEN_EXISTING,
                FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT,
                None,
            )?)
        };
        Ok(Self(handle))
    }

    fn security(&self, what: OBJECT_SECURITY_INFORMATION) -> io::Result<Vec<u64>> {
        // enough for nearly all of them
        let mut buffer = vec![0u64; 128];
        loop {
            let mut needed = 0;
            let size = (buffer.len() * size_of::<u64>()) as u32;
            let descriptor = PSECURITY_DESCRIPTOR(buffer.as_mut_ptr().cast());
            match unsafe { GetKernelObjectSecurity(*self.0, what.0, Some(descriptor), size, &mut needed) } {
                Ok(()) => return Ok(buffer),
                Err(error) if error.code() == ERROR_INSUFFICIENT_BUFFER.to_hresult() && needed > size => {
                    buffer.resize((needed as usize).div_ceil(size_of::<u64>()), 0);
                }
                Err(error) => return Err(error.into()),
            }
        }
    }

    /// `None` without a list: then everybody may do everything.
    fn list(&self) -> io::Result<Option<List>> {
        let mut buffer = self.security(DACL_SECURITY_INFORMATION)?;
        let descriptor = PSECURITY_DESCRIPTOR(buffer.as_mut_ptr().cast());
        let (mut is_there, mut is_default) = Default::default();
        let (mut control, mut revision) = (0, 0);
        let mut acl: *mut ACL = null_mut();
        unsafe {
            GetSecurityDescriptorDacl(descriptor, &mut is_there, &mut acl, &mut is_default)?;
            GetSecurityDescriptorControl(descriptor, &mut control, &mut revision)?;
            if !is_there.as_bool() || acl.is_null() {
                return Ok(None);
            }
            let bytes = std::slice::from_raw_parts(acl.cast::<u8>(), usize::from((*acl).AclSize));
            let aces = split(&bytes[size_of::<ACL>()..], (*acl).AceCount);
            let control = SECURITY_DESCRIPTOR_CONTROL(control);
            Ok(Some(List { aces, revision: (*acl).AclRevision, control }))
        }
    }

    fn set_list(&self, list: &List) -> io::Result<()> {
        let mut bytes = join(&list.aces, list.revision)?;
        let acl: *mut ACL = bytes.as_mut_ptr().cast();
        let mut keep = list.control & SE_DACL_PROTECTED;
        if list.control.contains(SE_DACL_AUTO_INHERITED) {
            keep |= SE_DACL_AUTO_INHERITED | SE_DACL_AUTO_INHERIT_REQ;
        }
        let all = SE_DACL_PROTECTED | SE_DACL_AUTO_INHERITED | SE_DACL_AUTO_INHERIT_REQ;
        self.set(DACL_SECURITY_INFORMATION, |descriptor| unsafe {
            if !IsValidAcl(acl).as_bool() {
                return Err(windows::core::Error::from(windows::Win32::Foundation::ERROR_INVALID_ACL));
            }
            SetSecurityDescriptorDacl(descriptor, true, Some(acl), false)?;
            SetSecurityDescriptorControl(descriptor, all, keep)
        })
    }

    fn set(
        &self,
        what: OBJECT_SECURITY_INFORMATION,
        fill: impl FnOnce(PSECURITY_DESCRIPTOR) -> windows::core::Result<()>,
    ) -> io::Result<()> {
        let mut descriptor = SECURITY_DESCRIPTOR::default();
        let descriptor = PSECURITY_DESCRIPTOR((&raw mut descriptor).cast::<c_void>());
        unsafe {
            InitializeSecurityDescriptor(descriptor, SECURITY_DESCRIPTOR_REVISION)?;
            fill(descriptor)?;
            Ok(SetKernelObjectSecurity(*self.0, what, descriptor)?)
        }
    }

    fn owner(&self) -> io::Result<Vec<u8>> {
        let mut buffer = self.security(OWNER_SECURITY_INFORMATION)?;
        let mut owner = PSID::default();
        let mut is_default = Default::default();
        unsafe {
            let descriptor = PSECURITY_DESCRIPTOR(buffer.as_mut_ptr().cast());
            GetSecurityDescriptorOwner(descriptor, &mut owner, &mut is_default)?;
            Ok(if owner.is_invalid() { vec![] } else { bytes_of(owner) })
        }
    }

    fn set_owner(&self, sid: &[u8]) -> io::Result<()> {
        let owner = PSID(sid.as_ptr().cast_mut().cast());
        self.set(OWNER_SECURITY_INFORMATION, |descriptor| unsafe {
            SetSecurityDescriptorOwner(descriptor, Some(owner), false)
        })
    }
}

const ACE_HEADER: usize = 4;

fn split(mut bytes: &[u8], count: u16) -> Vec<Ace> {
    let mut aces = Vec::with_capacity(usize::from(count));
    for _ in 0..count {
        let [kind, flags, low, high, ..] = *bytes else { break };
        let size = usize::from(u16::from_le_bytes([low, high]));
        let Some(body) = bytes.get(ACE_HEADER..size) else { break };
        aces.push(Ace { kind, flags, body: body.to_vec() });
        bytes = &bytes[size..];
    }
    aces
}

/// In whole numbers, because Windows wants the beginning at an even address.
fn join(aces: &[Ace], revision: u8) -> io::Result<Vec<u64>> {
    let mut bytes = vec![0; size_of::<ACL>()];
    for ace in aces {
        bytes.extend([ace.kind, ace.flags]);
        bytes.extend(((ACE_HEADER + ace.body.len()) as u16).to_le_bytes());
        bytes.extend(&ace.body);
    }
    let size = u16::try_from(bytes.len()).map_err(|_| io::ErrorKind::FileTooLarge)?;
    let header = ACL { AclRevision: revision, AclSize: size, AceCount: aces.len() as u16, ..ACL::default() };
    let mut numbers = vec![0u64; bytes.len().div_ceil(size_of::<u64>())];
    unsafe {
        numbers.as_mut_ptr().cast::<u8>().copy_from_nonoverlapping(bytes.as_ptr(), bytes.len());
        numbers.as_mut_ptr().cast::<ACL>().write(header);
    }
    Ok(numbers)
}

/// Who may do what, in the form Windows writes it down.
pub(super) struct Descriptor(PSECURITY_DESCRIPTOR);

impl Descriptor {
    pub fn parse(text: &str) -> io::Result<Self> {
        let mut descriptor = PSECURITY_DESCRIPTOR::default();
        let text = HSTRING::from(text);
        unsafe {
            ConvertStringSecurityDescriptorToSecurityDescriptorW(
                &text,
                SECURITY_DESCRIPTOR_REVISION,
                &mut descriptor,
                None,
            )
        }?;
        Ok(Self(descriptor))
    }

    pub fn as_ptr(&self) -> PSECURITY_DESCRIPTOR {
        self.0
    }

    /// Lives as long as this.
    pub fn acl(&self) -> io::Result<*mut ACL> {
        let (mut is_there, mut is_default) = Default::default();
        let mut acl = null_mut();
        unsafe { GetSecurityDescriptorDacl(self.0, &mut is_there, &mut acl, &mut is_default) }?;
        Ok(acl)
    }
}

impl Drop for Descriptor {
    fn drop(&mut self) {
        unsafe { LocalFree(Some(HLOCAL(self.0.0))) };
    }
}

/// Gives this one what `mask` says, in place of what it had there before. Not for files.
pub(super) fn admit(object: Owned<HANDLE>, who: &str, mask: u32) -> io::Result<()> {
    let object = Object(object);
    let Some(mut list) = object.list()? else { return Ok(()) };
    let who = sid(who)?;
    let body = [mask.to_le_bytes().to_vec(), who.clone()].concat();
    let entry = Ace { kind: ACCESS_ALLOWED_ACE_TYPE as u8, flags: 0, body };
    list.aces = replace(&list.aces, &[who], vec![entry], false);
    object.set_list(&list)
}

/// For a process or a thread.
pub(super) fn protect(object: HANDLE, text: &str) -> io::Result<()> {
    let descriptor = Descriptor::parse(text)?;
    Ok(unsafe { SetKernelObjectSecurity(object, DACL_SECURITY_INFORMATION, descriptor.as_ptr()) }?)
}

/// Replaces the entries `old` by `new`. `progress` is told how many files have been done and says whether to go
/// on; stopping leaves some files with and some without the new entries. Files whose list cannot be changed are
/// left out.
pub fn change(
    path: &Path,
    old: &[Entry],
    new: &[Entry],
    progress: &mut dyn FnMut(u64) -> bool,
) -> io::Result<()> {
    let object = Object::open(path, READ_CONTROL | WRITE_DAC)?;
    let Some(mut list) = object.list()? else { return Ok(()) };
    let is_folder = path.is_dir();
    let sids = old.iter().chain(new).map(|entry| sid(&entry.who)).collect::<io::Result<Vec<_>>>()?;
    let own = new.iter().map(|entry| Ace::new(entry, is_folder)).collect::<io::Result<Vec<_>>>()?;
    let aces = replace(&list.aces, &sids, own, false);
    if aces != list.aces {
        list.aces = aces;
        object.set_list(&list)?;
    }
    if !is_folder || !old.iter().chain(new).any(|entry| entry.access.goes_down()) {
        return Ok(());
    }
    let mut folders = vec![(path.to_path_buf(), for_inside(&list.aces, &sids))];
    let mut done = 0;
    while let Some((folder, from_above)) = folders.pop() {
        for file in fs::read_dir(PathBuf::from(long(&folder).to_os_string())).into_iter().flatten().flatten()
        {
            // a link counts as neither file nor folder: what it leads to is not in here
            let is_folder = file.file_type().is_ok_and(|kind| kind.is_dir());
            if let Ok(Some(aces)) = inherit(&file.path(), is_folder, &from_above, &sids)
                && is_folder
            {
                folders.push((file.path(), for_inside(&aces, &sids)));
            }
            done += 1;
            if done % REPORT_EVERY == 0 && !progress(done) {
                return Err(io::Error::from_raw_os_error(ERROR_CANCELLED.0 as i32));
            }
        }
    }
    Ok(())
}

/// The entries for `sids` that go down from here.
fn for_inside(aces: &[Ace], sids: &[Vec<u8>]) -> Vec<Ace> {
    aces.iter().filter(|ace| ace.flags & GOES_DOWN != 0 && ace.is_for(sids)).cloned().collect()
}

/// Returns the list as it is now, or `None` for what does not inherit anything.
fn inherit(
    path: &Path,
    is_folder: bool,
    from_above: &[Ace],
    sids: &[Vec<u8>],
) -> io::Result<Option<Vec<Ace>>> {
    let object = Object::open(path, READ_CONTROL | WRITE_DAC)?;
    let Some(mut list) = object.list()?.filter(|list| !list.control.contains(SE_DACL_PROTECTED)) else {
        return Ok(None);
    };
    let mut new: Vec<Ace> = vec![];
    for ace in from_above.iter().map(|ace| ace.inherited(is_folder)) {
        // Windows keeps only one of those that are the same
        if !new.contains(&ace) {
            new.push(ace);
        }
    }
    let aces = replace(&list.aces, sids, new, true);
    if aces != list.aces {
        list.aces = aces;
        object.set_list(&list)?;
    }
    Ok(Some(list.aces))
}

/// Whether everybody can already see that the folder is there, without an entry of ours.
pub fn is_open(path: &Path) -> bool {
    let list = match Object::open(path, READ_CONTROL).and_then(|object| object.list()) {
        Ok(Some(list)) => list,
        Ok(None) => return true,
        Err(_) => return false,
    };
    let anybody: Vec<Vec<u8>> = ANYBODY.iter().filter_map(|text| sid(text).ok()).collect();
    let is_for_here = |ace: &&Ace| u32::from(ace.flags) & INHERIT_ONLY_ACE.0 == 0;
    let allowed = list.aces.iter().filter(|ace| u32::from(ace.kind) == ACCESS_ALLOWED_ACE_TYPE);
    let given = allowed.filter(is_for_here).filter(|ace| ace.is_for(&anybody));
    let look = Access::Look.mask();
    given.fold(0, |all, ace| all | ace.mask()) & look == look
}

/// The identifier of whoever has created it.
pub fn owner(path: &Path) -> io::Result<String> {
    let mut owner = Object::open(path, READ_CONTROL)?.owner()?;
    to_text(PSID(owner.as_mut_ptr().cast()))
}

/// Makes `to` the owner of whatever `from` has created in there. What cannot be changed is left out.
pub fn hand_over(root: &Path, from: &str, to: &str) -> io::Result<()> {
    let (from, to) = (sid(from)?, sid(to)?);
    let give = |path: &Path| {
        // most files belong to others and are only looked at
        if Object::open(path, READ_CONTROL)?.owner()? == from {
            Object::open(path, WRITE_OWNER)?.set_owner(&to)?;
        }
        io::Result::Ok(())
    };
    let _ = give(root);
    let mut folders = vec![root.to_path_buf()];
    while let Some(folder) = folders.pop() {
        for file in fs::read_dir(PathBuf::from(long(&folder).to_os_string())).into_iter().flatten().flatten()
        {
            let _ = give(&file.path());
            if file.file_type().is_ok_and(|kind| kind.is_dir()) {
                folders.push(file.path());
            }
        }
    }
    Ok(())
}

/// Whether the drive has access lists. Those for memory cards and cameras do not.
pub fn has_lists(path: &Path) -> bool {
    let mut root = [0; 1024];
    let mut flags = 0;
    unsafe {
        GetVolumePathNameW(&HSTRING::from(path.as_os_str()), &mut root).is_ok()
            && GetVolumeInformationW(PCWSTR(root.as_ptr()), None, None, None, Some(&mut flags), None).is_ok()
            && flags & FILE_PERSISTENT_ACLS != 0
    }
}

/// Without the prefix, paths of more than 260 characters are not found. With it there is only one separator.
fn long(path: &Path) -> HSTRING {
    let separator = |unit| if unit == u16::from(b'/') { u16::from(b'\\') } else { unit };
    let mut path: Vec<u16> = path.as_os_str().encode_wide().map(separator).collect();
    if path.get(1) == Some(&u16::from(b':')) {
        path.splice(0..0, r"\\?\".encode_utf16());
    }
    HSTRING::from_wide(&path)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::win::error_code;
    use std::process::Command;

    const GROUP: &str = "S-1-5-21-1908273645-2736451908-1029384756-5001";
    const PROJECT: &str = "S-1-5-21-1908273645-2736451908-1029384756-5002";

    fn entry(who: &str, access: Access) -> Entry {
        Entry { who: who.into(), access }
    }

    /// The access list the way Windows writes it down, inherited entries and all.
    fn list(path: &Path) -> String {
        use windows::Win32::Security::Authorization::ConvertSecurityDescriptorToStringSecurityDescriptorW;
        let object = Object::open(path, READ_CONTROL).unwrap();
        let mut buffer = object.security(DACL_SECURITY_INFORMATION).unwrap();
        let mut text = PWSTR::null();
        unsafe {
            ConvertSecurityDescriptorToStringSecurityDescriptorW(
                PSECURITY_DESCRIPTOR(buffer.as_mut_ptr().cast()),
                1,
                DACL_SECURITY_INFORMATION,
                &mut text,
                None,
            )
            .unwrap();
            let copy = text.to_string().unwrap();
            LocalFree(Some(HLOCAL(text.0.cast())));
            copy
        }
    }

    fn quiet(_: u64) -> bool {
        true
    }

    fn tree(root: &Path) -> Vec<PathBuf> {
        let deep = root.join("src/ui");
        fs::create_dir_all(&deep).unwrap();
        let files = [root.join("a.txt"), deep.join("b.txt")];
        for file in &files {
            fs::write(file, "x").unwrap();
        }
        [vec![root.to_path_buf(), root.join("src"), deep], files.to_vec()].concat()
    }

    #[test]
    fn entries_reach_everything_inside_and_leave_no_trace() {
        let dir = tempfile::tempdir().unwrap();
        let all = tree(&dir.path().join("project"));
        let before: Vec<String> = all.iter().map(|path| list(path)).collect();
        let new = [entry(GROUP, Access::Change), entry(PROJECT, Access::Change)];
        change(&all[0], &[], &new, &mut quiet).unwrap();
        for path in &all {
            let list = list(path);
            assert!(list.contains(GROUP) && list.contains(PROJECT), "{} {list}", path.display());
        }
        // what is made later has them too
        let later = all[1].join("later.txt");
        fs::write(&later, "x").unwrap();
        assert!(list(&later).contains(PROJECT));

        change(&all[0], &new, &[], &mut quiet).unwrap();
        assert_eq!(all.iter().map(|path| list(path)).collect::<Vec<_>>(), before);
        assert!(!list(&later).contains(PROJECT));
    }

    #[test]
    fn what_is_done_twice_is_there_once() {
        let dir = tempfile::tempdir().unwrap();
        let before = list(dir.path());
        let new = [entry(GROUP, Access::Read)];
        for _ in 0..2 {
            change(dir.path(), &new, &new, &mut quiet).unwrap();
            assert_eq!(list(dir.path()).matches(GROUP).count(), 1);
        }
        change(dir.path(), &new, &[], &mut quiet).unwrap();
        change(dir.path(), &new, &[], &mut quiet).unwrap();
        assert_eq!(list(dir.path()), before);
    }

    #[test]
    fn looking_is_for_the_folder_alone() {
        let dir = tempfile::tempdir().unwrap();
        let all = tree(&dir.path().join("home"));
        let before: Vec<String> = all.iter().map(|path| list(path)).collect();
        let look = [entry(GROUP, Access::Look)];
        change(&all[0], &[], &look, &mut |_| panic!("goes through the folder")).unwrap();
        assert!(list(&all[0]).contains(GROUP));
        for (path, before) in all[1..].iter().zip(&before[1..]) {
            assert_eq!(&list(path), before);
        }
        change(&all[0], &look, &[], &mut quiet).unwrap();
        assert_eq!(list(&all[0]), before[0]);
    }

    #[test]
    fn a_link_does_not_lead_outside() {
        let dir = tempfile::tempdir().unwrap();
        let (project, outside) = (dir.path().join("project"), dir.path().join("outside"));
        tree(&project);
        let others = tree(&outside);
        let before: Vec<String> = others.iter().map(|path| list(path)).collect();
        let link = project.join("node_modules");
        let made =
            Command::new("cmd").args(["/c", "mklink", "/J"]).arg(&link).arg(&outside).output().unwrap();
        assert!(made.status.success() && link.join("a.txt").exists());

        let new = [entry(GROUP, Access::Change)];
        change(&project, &[], &new, &mut quiet).unwrap();
        assert!(list(&project.join("src/ui/b.txt")).contains(GROUP));
        assert_eq!(others.iter().map(|path| list(path)).collect::<Vec<_>>(), before);
        change(&project, &new, &[], &mut quiet).unwrap();
        assert_eq!(others.iter().map(|path| list(path)).collect::<Vec<_>>(), before);
    }

    #[test]
    fn an_exception_wins_over_the_folder_around_it() {
        let dir = tempfile::tempdir().unwrap();
        let hooks = dir.path().join(".git/hooks");
        fs::create_dir_all(&hooks).unwrap();
        fs::write(hooks.join("pre-commit"), "x").unwrap();
        change(&hooks, &[], &[entry(GROUP, Access::Keep)], &mut quiet).unwrap();
        change(dir.path(), &[], &[entry(GROUP, Access::Change)], &mut quiet).unwrap();
        for path in [hooks.clone(), hooks.join("pre-commit")] {
            let list = list(&path);
            let (deny, allow) = (list.find("(D;").unwrap(), list.rfind(GROUP).unwrap());
            assert!(deny < allow && list.matches(GROUP).count() == 2, "{list}");
        }
        // the folder around it has none of that
        assert!(!list(dir.path()).contains("(D;"));
    }

    #[test]
    fn a_list_that_stands_alone_stays_that_way() {
        let dir = tempfile::tempdir().unwrap();
        let (outer, inner) = (dir.path().join("outer"), dir.path().join("outer/inner"));
        fs::create_dir_all(&inner).unwrap();
        let child = outer.join("child");
        fs::create_dir(&child).unwrap();
        for folder in [&outer, &inner] {
            assert!(
                Command::new("icacls").arg(folder).arg("/inheritance:d").output().unwrap().status.success()
            );
        }
        let before = [list(&outer), list(&inner), list(&child)];
        assert!(before[..2].iter().all(|list| list.starts_with("D:P")));
        for access in [Access::Change, Access::Look] {
            let new = [entry(GROUP, access)];
            change(&outer, &[], &new, &mut quiet).unwrap();
            assert!(list(&outer).starts_with("D:P") && list(&outer).contains(GROUP));
            assert_eq!(list(&inner), before[1]);
            assert!(!list(&child).starts_with("D:P"));
            change(&outer, &new, &[], &mut quiet).unwrap();
            assert_eq!([list(&outer), list(&inner), list(&child)], before);
        }
    }

    #[test]
    fn long_paths_are_reached() {
        let dir = tempfile::tempdir().unwrap();
        let mut deep = PathBuf::from(long(dir.path()).to_os_string());
        for _ in 0..12 {
            deep.push("a-folder-with-a-rather-long-name");
        }
        fs::create_dir_all(&deep).unwrap();
        let file = deep.join("index.js");
        fs::write(&file, "x").unwrap();
        assert!(file.as_os_str().len() > 300);
        let new = [entry(GROUP, Access::Change)];
        change(dir.path(), &[], &new, &mut quiet).unwrap();
        assert!(list(&file).contains(GROUP));
        change(dir.path(), &new, &[], &mut quiet).unwrap();
        assert!(!list(&file).contains(GROUP));
    }

    #[test]
    fn stopping_is_reported_and_can_be_undone() {
        let dir = tempfile::tempdir().unwrap();
        for i in 0..3 * REPORT_EVERY {
            fs::write(dir.path().join(format!("{i}.txt")), "").unwrap();
        }
        let before = list(dir.path());
        let new = [entry(GROUP, Access::Change)];
        let mut reports = vec![];
        let stopped = change(dir.path(), &[], &new, &mut |done| {
            reports.push(done);
            false
        });
        assert_eq!(error_code(&stopped.unwrap_err()), ERROR_CANCELLED.0);
        assert_eq!(reports, [REPORT_EVERY]);
        change(dir.path(), &new, &[], &mut quiet).unwrap();
        assert_eq!(list(dir.path()), before);
        assert!(fs::read_dir(dir.path()).unwrap().all(|file| !list(&file.unwrap().path()).contains(GROUP)));
    }

    #[test]
    fn a_file_can_have_entries_as_well() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("tool.exe");
        fs::write(&file, "x").unwrap();
        let before = list(&file);
        let new = [entry(GROUP, Access::Read)];
        change(&file, &[], &new, &mut quiet).unwrap();
        assert!(list(&file).contains(GROUP) && !list(dir.path()).contains(GROUP));
        change(&file, &new, &[], &mut quiet).unwrap();
        assert_eq!(list(&file), before);
    }

    #[test]
    fn folders_of_the_system_are_open_and_those_of_a_user_are_not() {
        assert!(is_open(Path::new(r"C:\Windows")) && is_open(Path::new(r"C:\")));
        assert!(!is_open(&PathBuf::from(std::env::var_os("USERPROFILE").unwrap())));
        assert!(!is_open(Path::new(r"C:\nope")));
        assert!(has_lists(Path::new(r"C:\Windows")));
        assert!(!has_lists(Path::new(r"\\nope\nope")));
    }

    #[test]
    fn a_project_inside_another_one_keeps_its_own_entries() {
        let dir = tempfile::tempdir().unwrap();
        let all = tree(dir.path());
        let (outer, inner, file) = (&all[0], &all[1], &all[4]);
        let before = list(file);
        let of_outer = [entry(GROUP, Access::Change), entry(PROJECT, Access::Change)];
        let of_inner = [entry(GROUP, Access::Change)];
        change(inner, &[], &of_inner, &mut quiet).unwrap();
        let alone = list(file);
        change(outer, &[], &of_outer, &mut quiet).unwrap();
        assert_eq!((list(file).matches(GROUP).count(), list(file).matches(PROJECT).count()), (1, 1));
        // doing it once more, as after a power failure, makes no difference
        change(outer, &of_outer, &[], &mut quiet).unwrap();
        change(outer, &of_outer, &[], &mut quiet).unwrap();
        assert_eq!(list(file), alone);
        change(inner, &of_inner, &[], &mut quiet).unwrap();
        assert_eq!(list(file), before);
    }

    #[test]
    fn files_change_their_owner_only_if_they_belonged_to_the_account() {
        let dir = tempfile::tempdir().unwrap();
        let owner = Object::open(dir.path(), READ_CONTROL).unwrap().owner().unwrap();
        let mine = to_text(PSID(owner.as_ptr().cast_mut().cast())).unwrap();
        hand_over(dir.path(), GROUP, PROJECT).unwrap();
        hand_over(dir.path(), &mine, &mine).unwrap();
        assert_eq!(Object::open(dir.path(), READ_CONTROL).unwrap().owner().unwrap(), owner);
    }

    #[test]
    fn a_missing_folder_is_an_error() {
        let result = change(Path::new(r"C:\nope"), &[], &[entry(GROUP, Access::Read)], &mut quiet);
        assert_eq!(result.unwrap_err().kind(), io::ErrorKind::NotFound);
    }
}
