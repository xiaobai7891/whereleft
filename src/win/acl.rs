//! Who may do what with a folder: entries of our own in its access list, added and taken out again. The entries
//! of others stay as they are. The functions Windows has for this do more: they work out again what every file
//! inherits, and folders that were set apart from the one around them begin to inherit from it.

use std::collections::HashMap;
use std::ffi::c_void;
use std::fs::{File, OpenOptions};
use std::io;
use std::mem::offset_of;
use std::os::windows::ffi::OsStrExt;
use std::os::windows::fs::OpenOptionsExt;
use std::os::windows::io::AsRawHandle;
use std::path::{Path, PathBuf};
use std::ptr::null_mut;

use windows::Wdk::Storage::FileSystem::{
    FILE_OPEN_FOR_BACKUP_INTENT, FILE_OPEN_REPARSE_POINT, FILE_SYNCHRONOUS_IO_NONALERT,
};
use windows::Win32::Foundation::{
    ERROR_CANCELLED, ERROR_INSUFFICIENT_BUFFER, HANDLE, HLOCAL, LocalFree, OBJECT_ATTRIBUTE_FLAGS,
};
use windows::Win32::Security::Authorization::{
    ConvertSidToStringSidW, ConvertStringSecurityDescriptorToSecurityDescriptorW, ConvertStringSidToSidW,
};
use windows::Win32::Security::{
    ACL, CONTAINER_INHERIT_ACE, DACL_SECURITY_INFORMATION, GetKernelObjectSecurity, GetLengthSid,
    GetSecurityDescriptorControl, GetSecurityDescriptorDacl, GetSecurityDescriptorOwner, INHERIT_ONLY_ACE,
    INHERITED_ACE, InitializeSecurityDescriptor, IsValidAcl, OBJECT_INHERIT_ACE, OBJECT_SECURITY_INFORMATION,
    OWNER_SECURITY_INFORMATION, PSECURITY_DESCRIPTOR, PSID, SE_DACL_AUTO_INHERIT_REQ, SE_DACL_AUTO_INHERITED,
    SE_DACL_PROTECTED, SECURITY_ATTRIBUTES, SECURITY_DESCRIPTOR, SECURITY_DESCRIPTOR_CONTROL,
    SetKernelObjectSecurity, SetSecurityDescriptorControl, SetSecurityDescriptorDacl,
    SetSecurityDescriptorOwner,
};
use windows::Win32::Storage::FileSystem::{
    BY_HANDLE_FILE_INFORMATION, DELETE, FILE_ACCESS_RIGHTS, FILE_APPEND_DATA, FILE_ATTRIBUTE_DIRECTORY,
    FILE_ATTRIBUTE_REPARSE_POINT, FILE_DELETE_CHILD, FILE_EXECUTE, FILE_FLAG_BACKUP_SEMANTICS,
    FILE_FLAG_OPEN_REPARSE_POINT, FILE_FULL_DIR_INFO, FILE_GENERIC_EXECUTE, FILE_GENERIC_READ,
    FILE_GENERIC_WRITE, FILE_LIST_DIRECTORY, FILE_NAME_NORMALIZED, FILE_READ_ATTRIBUTES, FILE_READ_DATA,
    FILE_READ_EA, FILE_TRAVERSE, FILE_WRITE_ATTRIBUTES, FILE_WRITE_DATA, FILE_WRITE_EA,
    FileFullDirectoryInfo, GetFileInformationByHandle, GetFileInformationByHandleEx,
    GetFinalPathNameByHandleW, GetVolumeInformationW, GetVolumePathNameW, READ_CONTROL, SYNCHRONIZE,
    WRITE_DAC, WRITE_OWNER,
};
use windows::Win32::System::SystemServices::{
    ACCESS_ALLOWED_ACE_TYPE, ACCESS_DENIED_ACE_TYPE, FILE_PERSISTENT_ACLS, SECURITY_DESCRIPTOR_REVISION,
};
use windows::core::{HSTRING, PCWSTR, PWSTR};

use super::open_in;
use crate::history::path_key;
use crate::isolation::{Access, Entry, Place};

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
    pub fn goes_down(self) -> bool {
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

    fn is_denied(&self) -> bool {
        u32::from(self.kind) == ACCESS_DENIED_ACE_TYPE
    }

    /// To the same one. Where it goes down to is left out.
    fn gives_the_same(&self, other: &Self) -> bool {
        self.kind == other.kind && self.body == other.body
    }

    /// The same without anything but reading.
    fn for_reading(mut self) -> Self {
        let mask = self.mask() & if self.is_denied() { u32::MAX } else { Access::Read.mask() };
        self.body[..4].copy_from_slice(&mask.to_le_bytes());
        self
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
    let (denied, allowed): (Vec<_>, Vec<_>) = new.into_iter().partition(Ace::is_denied);
    if inherited {
        [own, &denied, from_above, &allowed].concat()
    } else {
        [&denied, own, &allowed, from_above].concat()
    }
}

/// A file or a folder, opened for looking at its access list and changing it. A link is opened itself.
struct Object(File);

struct List {
    aces: Vec<Ace>,
    revision: u8,
    control: SECURITY_DESCRIPTOR_CONTROL,
}

#[derive(PartialEq)]
enum Kind {
    Folder,
    /// Or a link: what it leads to is not in here.
    File,
    /// A file with several names, which can be anywhere on the drive: its number, and how many there are.
    Shared(u64, u32),
}

impl Object {
    fn open(path: &Path, access: FILE_ACCESS_RIGHTS) -> io::Result<Self> {
        let flags = FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT;
        let mut options = OpenOptions::new();
        let options = options.access_mode((access | FILE_READ_ATTRIBUTES).0).custom_flags(flags.0);
        Ok(Self(options.open(long(path).to_os_string())?))
    }

    /// Something in this folder, or the object itself once more if there is no name.
    fn open_in(&self, name: &HSTRING, access: FILE_ACCESS_RIGHTS) -> io::Result<Self> {
        let options = FILE_OPEN_FOR_BACKUP_INTENT | FILE_OPEN_REPARSE_POINT | FILE_SYNCHRONOUS_IO_NONALERT;
        let access = access | FILE_READ_ATTRIBUTES | SYNCHRONIZE;
        open_in(Some(&self.0), name, access.0, OBJECT_ATTRIBUTE_FLAGS::default(), options.0).map(Self)
    }

    fn handle(&self) -> HANDLE {
        HANDLE(self.0.as_raw_handle())
    }

    /// Where it really is.
    fn path(&self) -> io::Result<PathBuf> {
        let mut path = vec![0; 512];
        loop {
            let size = unsafe { GetFinalPathNameByHandleW(self.handle(), &mut path, FILE_NAME_NORMALIZED) };
            match size as usize {
                0 => return Err(io::Error::last_os_error()),
                size if size < path.len() => {
                    let path = String::from_utf16_lossy(&path[..size]);
                    return Ok(path.strip_prefix(r"\\?\").unwrap_or(&path).into());
                }
                size => path.resize(size, 0),
            }
        }
    }

    fn kind(&self) -> io::Result<Kind> {
        let mut data = BY_HANDLE_FILE_INFORMATION::default();
        unsafe { GetFileInformationByHandle(self.handle(), &mut data) }?;
        let is = |attribute: u32| data.dwFileAttributes & attribute != 0;
        // folders of OneDrive are marked in the same way as links
        let is_link = || io::Result::Ok(!self.0.metadata()?.is_dir());
        if is(FILE_ATTRIBUTE_DIRECTORY.0) && !(is(FILE_ATTRIBUTE_REPARSE_POINT.0) && is_link()?) {
            Ok(Kind::Folder)
        } else if data.nNumberOfLinks > 1 {
            let number = u64::from(data.nFileIndexHigh) << 32 | u64::from(data.nFileIndexLow);
            Ok(Kind::Shared(number, data.nNumberOfLinks))
        } else {
            Ok(Kind::File)
        }
    }

    /// What is in the folder.
    fn names(&self) -> io::Result<Vec<HSTRING>> {
        let folder = self.open_in(&HSTRING::new(), FILE_LIST_DIRECTORY)?;
        let mut buffer = vec![0u64; 8192];
        let size = size_of_val(buffer.as_slice()) as u32;
        let mut names = vec![];
        // the last call fails, because there is nothing left
        while unsafe {
            let data = buffer.as_mut_ptr().cast();
            GetFileInformationByHandleEx(folder.handle(), FileFullDirectoryInfo, data, size).is_ok()
        } {
            let mut entry = buffer.as_ptr().cast::<u8>();
            loop {
                let (next, name) = unsafe {
                    let info = entry.cast::<FILE_FULL_DIR_INFO>();
                    let name = entry.add(offset_of!(FILE_FULL_DIR_INFO, FileName)).cast::<u16>();
                    let length = (*info).FileNameLength as usize / size_of::<u16>();
                    ((*info).NextEntryOffset as usize, std::slice::from_raw_parts(name, length))
                };
                if ![&[u16::from(b'.')][..], &[u16::from(b'.'); 2]].contains(&name) {
                    names.push(HSTRING::from_wide(name));
                }
                if next == 0 {
                    break;
                }
                entry = unsafe { entry.add(next) };
            }
        }
        Ok(names)
    }

    fn security(&self, what: OBJECT_SECURITY_INFORMATION) -> io::Result<Vec<u64>> {
        // enough for nearly all of them
        let mut buffer = vec![0u64; 128];
        loop {
            let mut needed = 0;
            let size = (buffer.len() * size_of::<u64>()) as u32;
            let descriptor = PSECURITY_DESCRIPTOR(buffer.as_mut_ptr().cast());
            let handle = self.handle();
            match unsafe { GetKernelObjectSecurity(handle, what.0, Some(descriptor), size, &mut needed) } {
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
            Ok(SetKernelObjectSecurity(self.handle(), what, descriptor)?)
        }
    }

    fn owner(&self) -> io::Result<Vec<u8>> {
        let mut buffer = self.security(OWNER_SECURITY_INFORMATION)?;
        let mut owner = PSID::default();
        let mut is_default = Default::default();
        unsafe {
            let descriptor = PSECURITY_DESCRIPTOR(buffer.as_mut_ptr().cast());
            GetSecurityDescriptorOwner(descriptor, &mut owner, &mut is_default)?;
            if owner.is_invalid() { Err(io::ErrorKind::NotFound.into()) } else { Ok(bytes_of(owner)) }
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

    /// For something that is made with it. Points to this.
    pub fn attributes(&self) -> SECURITY_ATTRIBUTES {
        SECURITY_ATTRIBUTES {
            nLength: size_of::<SECURITY_ATTRIBUTES>() as u32,
            lpSecurityDescriptor: self.0.0,
            ..Default::default()
        }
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
pub(super) fn admit(object: File, who: &str, mask: u32) -> io::Result<()> {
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

/// Goes through everything in a folder, with what `visit` has returned for the folder around it. Each object is
/// opened from there: a link that takes the place of a folder meanwhile does not lead us out of it. Returns whether
/// something had to be left out because it is closed to us.
fn walk<T>(
    folder: Object,
    given: T,
    access: FILE_ACCESS_RIGHTS,
    visit: &mut dyn FnMut(&Object, &T) -> io::Result<Option<T>>,
) -> io::Result<bool> {
    let mut is_closed = false;
    let mut look = |error: io::Error| is_closed |= error.kind() == io::ErrorKind::PermissionDenied;
    let mut names = folder.names().map_err(&mut look).unwrap_or_default().into_iter();
    let (mut folder, mut given) = (folder, given);
    let mut around = vec![];
    loop {
        let Some(name) = names.next() else {
            match around.pop() {
                Some(outer) => (folder, names, given) = outer,
                None => return Ok(is_closed),
            }
            continue;
        };
        let Ok(object) = folder.open_in(&name, access).map_err(&mut look) else { continue };
        if let Some(inner) = visit(&object, &given)? {
            let inside = object.names().map_err(&mut look).unwrap_or_default().into_iter();
            around.push((folder, names, given));
            (folder, names, given) = (object, inside, inner);
        }
    }
}

/// Replaces the entries `old` by `new`. `progress` is told how many files have been done and says whether to go
/// on; stopping leaves some files with and some without the new entries. Files whose list cannot be changed are
/// left out. `own` are the places inside that have entries of ours for reasons of their own, and these entries.
pub fn change(
    path: &Path,
    old: &[Entry],
    new: &[Entry],
    own: &[Place],
    progress: &mut dyn FnMut(u64) -> bool,
) -> io::Result<()> {
    let sids = old.iter().chain(new).map(|entry| sid(&entry.who)).collect::<io::Result<Vec<_>>>()?;
    let Some((folder, from_above)) = change_alone(path, &sids, new)? else { return Ok(()) };
    if !old.iter().chain(new).any(|entry| entry.access.goes_down()) {
        return Ok(());
    }
    let copies = Copies::new(old, new, own)?;
    let (mut done, mut seen) = (0, HashMap::new());
    walk(folder, from_above, READ_CONTROL | WRITE_DAC, &mut |object, from_above| {
        done += 1;
        if done % REPORT_EVERY == 0 && !progress(done) {
            return Err(io::Error::from_raw_os_error(ERROR_CANCELLED.0 as i32));
        }
        Ok(inherit(object, from_above, &sids, &copies, &mut seen).unwrap_or_default())
    })
    .map(|_| ())
}

/// For what is made in the folder from now on, and nothing that is there already.
pub fn change_from_now_on(path: &Path, entry: &Entry) -> io::Result<()> {
    change_alone(path, &[sid(&entry.who)?], std::slice::from_ref(entry)).map(|_| ())
}

/// The place itself without what is inside. If it is a folder, returns it with what goes down from there.
fn change_alone(path: &Path, sids: &[Vec<u8>], new: &[Entry]) -> io::Result<Option<(Object, Vec<Ace>)>> {
    let object = Object::open(path, READ_CONTROL | WRITE_DAC)?;
    // a link on the way there leads to something else that nobody has asked for
    if !new.is_empty() && path_key(&object.path()?) != path_key(path) {
        return Err(io::ErrorKind::NotFound.into());
    }
    let Some(mut list) = object.list()? else { return Ok(None) };
    let is_folder = object.kind()? == Kind::Folder;
    let aces = with_entries(&list, path, is_folder, sids, new)?;
    if aces != list.aces {
        list.aces = aces;
        object.set_list(&list)?;
    }
    Ok(is_folder.then(|| (object, for_inside(&list.aces, sids))))
}

/// Whether the place already has just these entries. Unlike a change, this needs no rights to change it.
pub fn has(path: &Path, entries: &[Entry]) -> io::Result<bool> {
    let object = Object::open(path, READ_CONTROL)?;
    let Some(list) = object.list()? else { return Ok(true) };
    let sids = entries.iter().map(|entry| sid(&entry.who)).collect::<io::Result<Vec<_>>>()?;
    let is_folder = object.kind()? == Kind::Folder;
    Ok(with_entries(&list, path, is_folder, &sids, entries)? == list.aces)
}

/// The list of a place with these entries instead of those that it has for `sids`.
fn with_entries(
    list: &List,
    path: &Path,
    is_folder: bool,
    sids: &[Vec<u8>],
    entries: &[Entry],
) -> io::Result<Vec<Ace>> {
    let own = entries.iter().map(|entry| Ace::new(entry, is_folder)).collect::<io::Result<_>>()?;
    let mut marked = list.aces.clone();
    if !list.control.contains(SE_DACL_AUTO_INHERITED) {
        mark(&mut marked, &from_around(path, sids), is_folder);
    }
    Ok(replace(&marked, sids, own, false))
}

/// The entries for `sids` that go down from here.
fn for_inside(aces: &[Ace], sids: &[Vec<u8>]) -> Vec<Ace> {
    aces.iter().filter(|ace| ace.flags & GOES_DOWN != 0 && ace.is_for(sids)).cloned().collect()
}

/// The entries for `sids` that go down from the folder around this place.
fn from_around(path: &Path, sids: &[Vec<u8>]) -> Vec<Ace> {
    let list = path.parent().and_then(|around| Object::open(around, READ_CONTROL).ok()?.list().ok()?);
    list.map(|list| for_inside(&list.aces, sids)).unwrap_or_default()
}

/// What is made in a folder that does not know about marks gets the entries from above without one. Here they get it,
/// so that an entry of its own can stand next to the same one from above, and each can go without the other.
fn mark(aces: &mut [Ace], from_above: &[Ace], is_folder: bool) {
    for marked in from_above.iter().map(|ace| ace.inherited(is_folder)) {
        let plain = Ace { flags: marked.flags & !INHERITED, ..marked.clone() };
        if !aces.contains(&marked)
            && let Some(ace) = aces.iter_mut().find(|ace| **ace == plain)
        {
            *ace = marked;
        }
    }
}

/// Tells entries from above that have no mark from those of the place itself.
struct Copies {
    /// What went down until now.
    old: Vec<Ace>,
    /// Those of them whose owners get nothing any more.
    gone: Vec<Ace>,
    /// By `history::path_key`.
    own: Vec<(String, Vec<Ace>)>,
}

impl Copies {
    fn new(old: &[Entry], new: &[Entry], own: &[Place]) -> io::Result<Self> {
        let aces = |entries: Vec<&Entry>| {
            entries.into_iter().map(|entry| Ace::new(entry, false)).collect::<io::Result<_>>()
        };
        let old: Vec<&Entry> = old.iter().filter(|entry| entry.access.goes_down()).collect();
        let is_gone = |entry: &&Entry| !new.iter().any(|new| new.who == entry.who);
        let gone = old.iter().copied().filter(is_gone).collect();
        let own = own.iter().map(|place| Ok((path_key(&place.path), aces(place.entries.iter().collect())?)));
        Ok(Self { old: aces(old)?, gone: aces(gone)?, own: own.collect::<io::Result<_>>()? })
    }

    /// The list of something in a folder without marks. `from_above` is what goes down from now on.
    fn take_from(&self, list: &List, object: &Object, from_above: &[Ace]) -> Vec<Ace> {
        if list.control.contains(SE_DACL_AUTO_INHERITED) {
            return list.aces.clone();
        }
        self.without(list, object, &[&self.old[..], from_above].concat())
    }

    /// The list of something that does not inherit any more. What it had by then has become its own.
    fn take_from_cut_off(&self, list: &List, object: &Object) -> Vec<Ace> {
        self.without(list, object, &self.gone)
    }

    fn without(&self, list: &List, object: &Object, copies: &[Ace]) -> Vec<Ace> {
        let is_copy = |ace: &Ace| !ace.is_inherited() && copies.iter().any(|copy| ace.gives_the_same(copy));
        if !list.aces.iter().any(is_copy) {
            return list.aces.clone();
        }
        let path = object.path().map(|path| path_key(&path)).unwrap_or_default();
        let own = self.own.iter().filter(|(place, _)| *place == path).flat_map(|(_, aces)| aces);
        let own: Vec<&Ace> = own.collect();
        let is_own = |ace: &Ace| own.iter().any(|own| ace.gives_the_same(own));
        list.aces.iter().filter(|ace| !is_copy(ace) || is_own(ace)).cloned().collect()
    }
}

/// Returns what goes down from a folder, unless it does not inherit anything itself. `seen` counts the names of files
/// that have several.
fn inherit(
    object: &Object,
    from_above: &[Ace],
    sids: &[Vec<u8>],
    copies: &Copies,
    seen: &mut HashMap<u64, u32>,
) -> io::Result<Option<Vec<Ace>>> {
    let kind = object.kind()?;
    let is_folder = kind == Kind::Folder;
    let Some(mut list) = object.list()? else { return Ok(None) };
    if list.control.contains(SE_DACL_PROTECTED) {
        let aces = copies.take_from_cut_off(&list, object);
        if aces == list.aces {
            return Ok(None);
        }
        list.aces = aces;
        object.set_list(&list)?;
        return Ok(is_folder.then(|| for_inside(&list.aces, sids)));
    }
    let mut new: Vec<Ace> = vec![];
    for ace in from_above.iter().map(|ace| ace.inherited(is_folder)) {
        // Windows keeps only one of those that are the same
        if !new.contains(&ace) {
            new.push(ace);
        }
    }
    if let Kind::Shared(number, names) = kind {
        let is_denied = |ace: &Ace| ace.is_denied() && ace.is_for(sids);
        if !new.is_empty() && !new.iter().any(is_denied) && list.aces.iter().any(is_denied) {
            // by another of its names it is in a folder that is closed
            return Ok(None);
        }
        let seen = seen.entry(number).or_default();
        *seen += 1;
        if *seen < names {
            // as long as one of them may be outside, it must not be changed from in here
            new = new.into_iter().map(Ace::for_reading).collect();
        }
    }
    let aces = replace(&copies.take_from(&list, object, from_above), sids, new, true);
    if aces != list.aces {
        list.aces = aces;
        object.set_list(&list)?;
    }
    Ok(is_folder.then(|| for_inside(&list.aces, sids)))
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

/// Makes `to` the owner of whatever `from` has created in there. What cannot be changed is left out, and the first
/// reason for that is returned.
pub fn hand_over(root: &Path, from: &str, to: &str) -> io::Result<()> {
    let (from, to) = ([sid(from)?], sid(to)?);
    let root = Object::open(root, READ_CONTROL)?;
    let is_for_from = |ace: &Ace| ace.is_for(&from);
    // unless `from` may change the folder in its own name
    let is_moved = !root.list()?.is_some_and(|list| list.aces.iter().any(is_for_from));
    let give = |object: &Object| {
        // most files belong to others and are only looked at
        if object.owner()? != from[0] {
            return Ok(());
        }
        let object = object.open_in(&HSTRING::new(), READ_CONTROL | WRITE_DAC | WRITE_OWNER)?;
        object.set_owner(&to)?;
        // a file that was made elsewhere, such as in the folder for temporary ones, still has the entries from there
        if let Some(mut list) = object.list()?.filter(|list| is_moved && list.aces.iter().any(is_for_from)) {
            // what was denied to `from` is no concern of `to`
            list.aces.retain(|ace| !(ace.is_denied() && is_for_from(ace)));
            for ace in list.aces.iter_mut().filter(|ace| is_for_from(ace)) {
                ace.body.splice(4.., to.iter().copied());
            }
            object.set_list(&list)?;
        }
        io::Result::Ok(())
    };
    let is_folder = |object: &Object| object.kind().is_ok_and(|kind| kind == Kind::Folder);
    let mut given = give(&root);
    if is_folder(&root) {
        let is_closed = walk(root, (), READ_CONTROL, &mut |object, _| {
            given = std::mem::replace(&mut given, Ok(())).and(give(object));
            Ok(is_folder(object).then_some(()))
        })?;
        if is_closed {
            given = given.and(Err(io::ErrorKind::PermissionDenied.into()));
        }
    }
    given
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
pub mod tests {
    use super::*;
    use crate::isolation::real_path;
    use crate::win::error_code;
    use std::fs;
    use std::process::Command;

    const GROUP: &str = "S-1-5-21-1908273645-2736451908-1029384756-5001";
    const PROJECT: &str = "S-1-5-21-1908273645-2736451908-1029384756-5002";
    const INNER: &str = "S-1-5-21-1908273645-2736451908-1029384756-5003";

    fn entry(who: &str, access: Access) -> Entry {
        Entry { who: who.into(), access }
    }

    fn place(path: &Path, entries: &[Entry]) -> Place {
        Place { path: path.into(), entries: entries.into(), is_settled: true }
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

    /// The usual path may have a short name in it.
    fn tempdir() -> tempfile::TempDir {
        tempfile::tempdir_in(real_path(&std::env::temp_dir()).unwrap()).unwrap()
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

    /// As if made by a program that knows nothing about marks. Whatever is created in there gets plain copies.
    pub fn unmark(all: &[PathBuf]) {
        for path in all {
            let object = Object::open(path, READ_CONTROL | WRITE_DAC).unwrap();
            let mut list = object.list().unwrap().unwrap();
            list.control &= !SE_DACL_AUTO_INHERITED;
            list.aces.iter_mut().for_each(|ace| ace.flags &= !INHERITED);
            object.set_list(&list).unwrap();
        }
    }

    #[test]
    fn entries_reach_everything_inside_and_leave_no_trace() {
        let dir = tempdir();
        let all = tree(&dir.path().join("project"));
        let before: Vec<String> = all.iter().map(|path| list(path)).collect();
        let new = [entry(GROUP, Access::Change), entry(PROJECT, Access::Change)];
        change(&all[0], &[], &new, &[], &mut quiet).unwrap();
        for path in &all {
            let list = list(path);
            assert!(list.contains(GROUP) && list.contains(PROJECT), "{} {list}", path.display());
        }
        // what is made later has them too
        let later = all[1].join("later.txt");
        fs::write(&later, "x").unwrap();
        assert!(list(&later).contains(PROJECT));

        change(&all[0], &new, &[], &[], &mut quiet).unwrap();
        assert_eq!(all.iter().map(|path| list(path)).collect::<Vec<_>>(), before);
        assert!(!list(&later).contains(PROJECT));
    }

    #[test]
    fn a_folder_that_does_not_mark_what_it_hands_down_is_left_without_a_trace() {
        let dir = tempdir();
        let root = dir.path().join("project");
        let all = tree(&root);
        unmark(&all);
        let before: Vec<String> = all.iter().map(|path| list(path)).collect();
        assert!(!before[1].contains("AI"), "{}", before[1]);
        let new = [entry(GROUP, Access::Change), entry(PROJECT, Access::Change)];
        change(&root, &[], &new, &[], &mut quiet).unwrap();
        let (file, folder) = (all[1].join("later.txt"), all[1].join("later"));
        fs::write(&file, "x").unwrap();
        fs::create_dir(&folder).unwrap();
        fs::write(folder.join("inside.txt"), "x").unwrap();
        // an entry of the same group that somebody has put there on purpose
        change(&folder, &[], &[entry(GROUP, Access::Keep)], &[], &mut quiet).unwrap();

        change(&root, &new, &[], &[], &mut quiet).unwrap();
        assert_eq!(all.iter().map(|path| list(path)).collect::<Vec<_>>(), before);
        for path in [&file, &folder, &folder.join("inside.txt")] {
            let list = list(path);
            assert!(!list.contains(PROJECT), "{} {list}", path.display());
            assert_eq!(list.matches(GROUP).count(), usize::from(path != &file), "{} {list}", path.display());
        }
    }

    #[test]
    fn what_is_done_twice_is_there_once() {
        let dir = tempdir();
        let before = list(dir.path());
        let new = [entry(GROUP, Access::Read)];
        for _ in 0..2 {
            change(dir.path(), &new, &new, &[], &mut quiet).unwrap();
            assert_eq!(list(dir.path()).matches(GROUP).count(), 1);
        }
        change(dir.path(), &new, &[], &[], &mut quiet).unwrap();
        change(dir.path(), &new, &[], &[], &mut quiet).unwrap();
        assert_eq!(list(dir.path()), before);
    }

    #[test]
    fn looking_is_for_the_folder_alone() {
        let dir = tempdir();
        let all = tree(&dir.path().join("home"));
        let before: Vec<String> = all.iter().map(|path| list(path)).collect();
        let look = [entry(GROUP, Access::Look)];
        change(&all[0], &[], &look, &[], &mut |_| panic!("goes through the folder")).unwrap();
        assert!(list(&all[0]).contains(GROUP));
        for (path, before) in all[1..].iter().zip(&before[1..]) {
            assert_eq!(&list(path), before);
        }
        change(&all[0], &look, &[], &[], &mut quiet).unwrap();
        assert_eq!(list(&all[0]), before[0]);
    }

    #[test]
    fn a_link_does_not_lead_outside() {
        let dir = tempdir();
        let (project, outside) = (dir.path().join("project"), dir.path().join("outside"));
        tree(&project);
        let others = tree(&outside);
        let before: Vec<String> = others.iter().map(|path| list(path)).collect();
        let link = project.join("node_modules");
        let made =
            Command::new("cmd").args(["/c", "mklink", "/J"]).arg(&link).arg(&outside).output().unwrap();
        assert!(made.status.success() && link.join("a.txt").exists());

        let new = [entry(GROUP, Access::Change)];
        change(&project, &[], &new, &[], &mut quiet).unwrap();
        assert!(list(&project.join("src/ui/b.txt")).contains(GROUP));
        assert_eq!(others.iter().map(|path| list(path)).collect::<Vec<_>>(), before);
        // neither as the way to something nor as what is meant
        assert_eq!(
            change(&link.join("src"), &[], &new, &[], &mut quiet).unwrap_err().kind(),
            io::ErrorKind::NotFound
        );
        change(&link, &[], &new, &[], &mut quiet).unwrap();
        assert!(list(&link).contains(GROUP));
        assert_eq!(others.iter().map(|path| list(path)).collect::<Vec<_>>(), before);
        change(&project, &new, &[], &[], &mut quiet).unwrap();
        assert_eq!(others.iter().map(|path| list(path)).collect::<Vec<_>>(), before);
    }

    #[test]
    fn a_folder_is_gone_through_even_if_it_is_moved() {
        let dir = tempdir();
        let (project, elsewhere) = (dir.path().join("project"), dir.path().join("elsewhere"));
        tree(&project);
        let mut visited = 0;
        let start = Object::open(&project, READ_CONTROL).unwrap();
        walk(start, (), READ_CONTROL, &mut |object, _| {
            visited += 1;
            if object.path()?.ends_with("src") {
                fs::rename(object.path()?, &elsewhere)?;
                tree(&project.join("src"));
            }
            Ok((object.kind()? == Kind::Folder).then_some(()))
        })
        .unwrap();
        // `a.txt`, `src`, `ui` and `b.txt`, and nothing of what was put there instead
        assert_eq!(visited, 4);
    }

    #[test]
    fn a_file_that_is_also_outside_can_only_be_read() {
        let dir = tempdir();
        let (project, outside) = (dir.path().join("project"), dir.path().join("outside.txt"));
        fs::create_dir_all(project.join("hooks")).unwrap();
        fs::write(&outside, "x").unwrap();
        fs::hard_link(&outside, project.join("a.txt")).unwrap();
        // all names of these are in there
        for (from, to) in [("app.exe", "app-1.exe"), ("hooks/commit", "x-commit")] {
            fs::write(project.join(from), "x").unwrap();
            fs::hard_link(project.join(from), project.join(to)).unwrap();
        }
        let before = list(&outside);
        let mask = |path: &Path| {
            let group = sid(GROUP).unwrap();
            let list = Object::open(path, READ_CONTROL).unwrap().list().unwrap().unwrap();
            let aces: Vec<_> =
                list.aces.iter().filter(|ace| ace.is_for(std::slice::from_ref(&group))).collect();
            (aces.iter().any(|ace| ace.is_denied()), aces.last().unwrap().mask())
        };
        let new = [entry(GROUP, Access::Change)];
        change(&project.join("hooks"), &[], &[entry(GROUP, Access::Keep)], &[], &mut quiet).unwrap();
        change(&project, &[], &new, &[], &mut quiet).unwrap();
        assert_eq!(mask(&outside), (false, Access::Read.mask()));
        assert_eq!(mask(&project.join("app.exe")), (false, Access::Change.mask()));
        assert!(mask(&project.join("x-commit")).0);
        change(&project, &new, &[], &[], &mut quiet).unwrap();
        assert_eq!(list(&outside), before);
    }

    #[test]
    fn an_exception_wins_over_the_folder_around_it() {
        let dir = tempdir();
        let hooks = dir.path().join(".git/hooks");
        fs::create_dir_all(&hooks).unwrap();
        fs::write(hooks.join("pre-commit"), "x").unwrap();
        change(&hooks, &[], &[entry(GROUP, Access::Keep)], &[], &mut quiet).unwrap();
        change(dir.path(), &[], &[entry(GROUP, Access::Change)], &[], &mut quiet).unwrap();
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
        let dir = tempdir();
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
            change(&outer, &[], &new, &[], &mut quiet).unwrap();
            assert!(list(&outer).starts_with("D:P") && list(&outer).contains(GROUP));
            assert_eq!(list(&inner), before[1]);
            assert!(!list(&child).starts_with("D:P"));
            change(&outer, &new, &[], &[], &mut quiet).unwrap();
            assert_eq!([list(&outer), list(&inner), list(&child)], before);
        }
    }

    #[test]
    fn a_folder_that_was_cut_off_while_the_project_was_open_is_left_without_a_trace() {
        for is_marked in [true, false] {
            let dir = tempdir();
            let all = tree(&dir.path().join("project"));
            if !is_marked {
                unmark(&all);
            }
            let (root, folder, file) = (&all[0], &all[1], &all[4]);
            let new = [entry(GROUP, Access::Change), entry(PROJECT, Access::Change)];
            change(root, &[], &new, &[], &mut quiet).unwrap();
            let cut_off = Command::new("icacls").arg(folder).arg("/inheritance:d").output().unwrap();
            assert!(cut_off.status.success() && list(folder).starts_with("D:P"));
            // once more, as after a power failure: nothing is taken away for that
            change(root, &new, &new, &[], &mut quiet).unwrap();
            assert_eq!((counts(folder), counts(file)), ([1, 1, 0], [1, 1, 0]), "{is_marked}");
            // what the folder has of its own stays
            let own = [entry(GROUP, Access::Keep)];
            change(folder, &[], &own, &[], &mut quiet).unwrap();
            change(root, &new, &[], &[place(folder, &own)], &mut quiet).unwrap();
            assert!(list(folder).starts_with("D:P"));
            assert_eq!(
                (counts(folder), counts(file)),
                ([1, 0, 0], [1, 0, 0]),
                "{is_marked} {}",
                list(folder)
            );
        }
    }

    #[test]
    fn long_paths_are_reached() {
        let dir = tempdir();
        let mut deep = PathBuf::from(long(dir.path()).to_os_string());
        for _ in 0..12 {
            deep.push("a-folder-with-a-rather-long-name");
        }
        fs::create_dir_all(&deep).unwrap();
        let file = deep.join("index.js");
        fs::write(&file, "x").unwrap();
        assert!(file.as_os_str().len() > 300);
        let new = [entry(GROUP, Access::Change)];
        change(dir.path(), &[], &new, &[], &mut quiet).unwrap();
        assert!(list(&file).contains(GROUP));
        change(dir.path(), &new, &[], &[], &mut quiet).unwrap();
        assert!(!list(&file).contains(GROUP));
    }

    #[test]
    fn entries_can_be_for_new_files_alone() {
        let dir = tempdir();
        let (old, new) = (dir.path().join("old.txt"), dir.path().join("new.txt"));
        fs::write(&old, "x").unwrap();
        change_from_now_on(dir.path(), &entry(GROUP, Access::Change)).unwrap();
        fs::write(&new, "x").unwrap();
        assert!(!list(&old).contains(GROUP) && list(&new).contains(GROUP));
    }

    #[test]
    fn stopping_is_reported_and_can_be_undone() {
        let dir = tempdir();
        for i in 0..3 * REPORT_EVERY {
            fs::write(dir.path().join(format!("{i}.txt")), "").unwrap();
        }
        let before = list(dir.path());
        let new = [entry(GROUP, Access::Change)];
        let mut reports = vec![];
        let stopped = change(dir.path(), &[], &new, &[], &mut |done| {
            reports.push(done);
            false
        });
        assert_eq!(error_code(&stopped.unwrap_err()), ERROR_CANCELLED.0);
        assert_eq!(reports, [REPORT_EVERY]);
        change(dir.path(), &new, &[], &[], &mut quiet).unwrap();
        assert_eq!(list(dir.path()), before);
        assert!(fs::read_dir(dir.path()).unwrap().all(|file| !list(&file.unwrap().path()).contains(GROUP)));
    }

    #[test]
    fn a_file_can_have_entries_as_well() {
        let dir = tempdir();
        let file = dir.path().join("tool.exe");
        fs::write(&file, "x").unwrap();
        let before = list(&file);
        let new = [entry(GROUP, Access::Read)];
        change(&file, &[], &new, &[], &mut quiet).unwrap();
        assert!(list(&file).contains(GROUP) && !list(dir.path()).contains(GROUP));
        change(&file, &new, &[], &[], &mut quiet).unwrap();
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
        for is_marked in [true, false] {
            let dir = tempdir();
            let all = tree(&dir.path().join("outer"));
            if !is_marked {
                unmark(&all);
            }
            let (outer, inner, file) = (&all[0], &all[1], &all[4]);
            let before = list(file);
            let of_outer = [entry(GROUP, Access::Change), entry(PROJECT, Access::Change)];
            let of_inner = [entry(GROUP, Access::Change)];
            let own = &[place(inner, &of_inner)];
            change(inner, &[], &of_inner, &[], &mut quiet).unwrap();
            let alone = [list(inner), list(file)];
            change(outer, &[], &of_outer, own, &mut quiet).unwrap();
            assert_eq!((list(file).matches(GROUP).count(), list(file).matches(PROJECT).count()), (1, 1));
            let later = inner.join("later.txt");
            fs::write(&later, "x").unwrap();
            // doing it once more, as after a power failure, makes no difference
            change(outer, &of_outer, &[], own, &mut quiet).unwrap();
            change(outer, &of_outer, &[], own, &mut quiet).unwrap();
            assert_eq!([list(inner), list(file)], alone, "{is_marked}");
            assert_eq!((list(&later).matches(GROUP).count(), list(&later).contains(PROJECT)), (1, false));
            change(inner, &of_inner, &[], &[], &mut quiet).unwrap();
            assert_eq!((list(file), list(&later).contains(GROUP)), (before, false));
        }
    }

    /// How many entries each of the three has.
    fn counts(path: &Path) -> [usize; 3] {
        let list = list(path);
        [GROUP, PROJECT, INNER].map(|who| list.matches(who).count())
    }

    #[test]
    fn a_project_made_in_an_open_one_is_independent_of_it() {
        for (is_marked, inner_first) in [(true, true), (true, false), (false, true), (false, false)] {
            let dir = tempdir();
            let all = tree(&dir.path().join("outer"));
            if !is_marked {
                unmark(&all);
            }
            let outer = &all[0];
            let before = list(outer);
            let of_outer = [entry(GROUP, Access::Change), entry(PROJECT, Access::Change)];
            let of_inner = [entry(GROUP, Access::Change), entry(INNER, Access::Change)];
            change(outer, &[], &of_outer, &[], &mut quiet).unwrap();
            let inner = outer.join("sub");
            fs::create_dir_all(inner.join("deep")).unwrap();
            let files = [inner.join("f.txt"), inner.join("deep/g.txt")];
            files.iter().for_each(|file| fs::write(file, "x").unwrap());
            change(&inner, &[], &of_inner, &[], &mut quiet).unwrap();
            let own = [place(&inner, &of_inner)];
            let case = format!("marked {is_marked}, inner first {inner_first}");
            if inner_first {
                change(&inner, &of_inner, &[], &[], &mut quiet).unwrap();
                for path in [&inner, &files[0], &files[1]] {
                    assert_eq!(counts(path), [1, 1, 0], "{case}: {}", path.display());
                }
                change(outer, &of_outer, &[], &[], &mut quiet).unwrap();
            } else {
                change(outer, &of_outer, &[], &own, &mut quiet).unwrap();
                for path in [&inner, &files[0], &files[1]] {
                    assert_eq!(counts(path), [1, 0, 1], "{case}: {}", path.display());
                }
                change(&inner, &of_inner, &[], &[], &mut quiet).unwrap();
            }
            for path in [outer, &inner, &inner.join("deep"), &files[0], &files[1]] {
                assert_eq!(counts(path), [0, 0, 0], "{case}: {}", path.display());
            }
            assert_eq!(list(outer), before);
        }
    }

    #[test]
    fn a_project_inside_keeps_its_entries_when_opening_the_one_around_it_was_stopped() {
        let dir = tempdir();
        let all = tree(&dir.path().join("outer"));
        unmark(&all);
        let (outer, inner) = (&all[0], &all[1]);
        let of_outer = [entry(GROUP, Access::Change), entry(PROJECT, Access::Change)];
        let of_inner = [entry(GROUP, Access::Change), entry(INNER, Access::Change)];
        change(inner, &[], &of_inner, &[], &mut quiet).unwrap();
        let before = all.iter().map(|path| counts(path)).collect::<Vec<_>>();
        let sids = [GROUP, PROJECT].map(|who| sid(who).unwrap());
        // nothing inside has been reached yet
        change_alone(outer, &sids, &of_outer).unwrap();
        change(outer, &of_outer, &[], &[place(inner, &of_inner)], &mut quiet).unwrap();
        assert_eq!(all.iter().map(|path| counts(path)).collect::<Vec<_>>(), before);
    }

    #[test]
    fn hooks_made_in_an_open_project_are_kept_and_given_back() {
        for (is_marked, hooks_first) in [(true, true), (true, false), (false, true), (false, false)] {
            let dir = tempdir();
            let all = tree(&dir.path().join("project"));
            if !is_marked {
                unmark(&all);
            }
            let (root, hooks) = (&all[0], all[0].join(".git/hooks"));
            let of_root = [entry(GROUP, Access::Change), entry(PROJECT, Access::Change)];
            let keep = [entry(GROUP, Access::Keep)];
            change(root, &[], &of_root, &[], &mut quiet).unwrap();
            fs::create_dir_all(&hooks).unwrap();
            let sample = hooks.join("pre-commit.sample");
            fs::write(&sample, "x").unwrap();
            change(&hooks, &[], &keep, &[], &mut quiet).unwrap();
            let case = format!("marked {is_marked}, hooks first {hooks_first}");
            for path in [&hooks, &sample] {
                // may be read but not written: what comes first counts
                let list = list(path);
                assert_eq!(counts(path), [2, 1, 0], "{case}: {list}");
                let first = list.split(GROUP).next().unwrap().rsplit('(').next().unwrap();
                assert!(first.starts_with("D;"), "{case}: {list}");
            }
            if hooks_first {
                change(&hooks, &keep, &[], &[], &mut quiet).unwrap();
                assert_eq!((counts(&hooks), counts(&sample)), ([1, 1, 0], [1, 1, 0]), "{case}");
                change(root, &of_root, &[], &[], &mut quiet).unwrap();
            } else {
                change(root, &of_root, &[], &[place(&hooks, &keep)], &mut quiet).unwrap();
                assert_eq!((counts(&hooks), counts(&sample)), ([1, 0, 0], [1, 0, 0]), "{case}");
                change(&hooks, &keep, &[], &[], &mut quiet).unwrap();
            }
            for path in [&root.join(".git"), &hooks, &sample] {
                assert_eq!(counts(path), [0, 0, 0], "{case}: {}", path.display());
            }
        }
    }

    #[test]
    fn a_link_made_in_an_open_project_is_left_without_a_trace() {
        for is_marked in [true, false] {
            let dir = tempdir();
            let all = tree(&dir.path().join("project"));
            let outside = dir.path().join("outside");
            fs::create_dir(&outside).unwrap();
            if !is_marked {
                unmark(&all);
            }
            let new = [entry(GROUP, Access::Change), entry(PROJECT, Access::Change)];
            change(&all[0], &[], &new, &[], &mut quiet).unwrap();
            // as in every `node_modules` of pnpm
            let link = all[1].join("link");
            let made = Command::new("cmd").args(["/c", "mklink", "/J"]).arg(&link).arg(&outside).output();
            assert!(made.unwrap().status.success());
            assert_eq!(counts(&link), [1, 1, 0]);
            change(&all[0], &new, &[], &[], &mut quiet).unwrap();
            assert_eq!((counts(&link), counts(&outside)), ([0, 0, 0], [0, 0, 0]), "{is_marked}");
        }
    }

    #[test]
    fn files_change_their_owner_only_if_they_belonged_to_the_account() {
        let dir = tempdir();
        let owner = Object::open(dir.path(), READ_CONTROL).unwrap().owner().unwrap();
        let mine = to_text(PSID(owner.as_ptr().cast_mut().cast())).unwrap();
        hand_over(dir.path(), GROUP, PROJECT).unwrap();
        hand_over(dir.path(), &mine, &mine).unwrap();
        assert_eq!(Object::open(dir.path(), READ_CONTROL).unwrap().owner().unwrap(), owner);
    }

    #[test]
    fn a_missing_folder_is_an_error() {
        let result = change(Path::new(r"C:\nope"), &[], &[entry(GROUP, Access::Read)], &[], &mut quiet);
        assert_eq!(result.unwrap_err().kind(), io::ErrorKind::NotFound);
        let dir = tempdir();
        let folder = Object::open(dir.path(), READ_CONTROL).unwrap();
        let inside = folder.open_in(&HSTRING::from("nope"), READ_CONTROL);
        assert_eq!(inside.err().unwrap().kind(), io::ErrorKind::NotFound);
    }
}
