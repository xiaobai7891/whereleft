//! Accounts on this computer for isolated terminals: ordinary users that nobody signs in with. Creating and
//! removing one takes an administrator.

use std::io;
use std::path::PathBuf;
use std::thread::sleep;
use std::time::Duration;

use windows::Win32::Foundation::{CloseHandle, ERROR_NONE_MAPPED, ERROR_USER_EXISTS, HANDLE, NTSTATUS};
use windows::Win32::NetworkManagement::NetManagement::{
    LOCALGROUP_INFO_1, NERR_GroupNotFound, NERR_Success, NERR_UserNotFound, NetLocalGroupAdd,
    NetLocalGroupAddMember, NetLocalGroupDel, NetUserAdd, NetUserDel, UF_DONT_EXPIRE_PASSWD,
    UF_PASSWD_CANT_CHANGE, UF_SCRIPT, USER_INFO_1, USER_PRIV_USER,
};
use windows::Win32::Security::Authentication::Identity::{
    LSA_HANDLE, LSA_OBJECT_ATTRIBUTES, LSA_UNICODE_STRING, LsaAddAccountRights, LsaClose,
    LsaNtStatusToWinError, LsaOpenPolicy, LsaRemoveAccountRights, POLICY_CREATE_ACCOUNT, POLICY_LOOKUP_NAMES,
    SE_DENY_BATCH_LOGON_NAME, SE_DENY_NETWORK_LOGON_NAME, SE_DENY_REMOTE_INTERACTIVE_LOGON_NAME,
    SE_DENY_SERVICE_LOGON_NAME,
};
use windows::Win32::Security::{
    GetTokenInformation, LookupAccountNameW, PSID, TOKEN_QUERY, TOKEN_USER, TokenUser,
};
use windows::Win32::System::Registry::{
    HKEY, HKEY_LOCAL_MACHINE, KEY_READ, REG_DWORD, RRF_RT_REG_SZ, RegCloseKey, RegDeleteKeyValueW,
    RegDeleteKeyW, RegGetValueW, RegOpenKeyExW, RegQueryInfoKeyW, RegSetKeyValueW,
};
use windows::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};
use windows::Win32::UI::Shell::DeleteProfileW;
use windows::core::{HSTRING, PCWSTR, PWSTR, w};

use super::acl::to_text;
use super::error_code;

const COMMENT: &str = "Used by whereleft for isolated terminals";
/// Zero for a name keeps it off the sign-in screen.
const HIDDEN: PCWSTR = w!(r"SOFTWARE\Microsoft\Windows NT\CurrentVersion\Winlogon\SpecialAccounts\UserList");
const HIDDEN_PARENT: PCWSTR = w!(r"SOFTWARE\Microsoft\Windows NT\CurrentVersion\Winlogon\SpecialAccounts");
const PROFILES: &str = r"SOFTWARE\Microsoft\Windows NT\CurrentVersion\ProfileList";
/// Ways of starting something as this account that would not be under our control.
const DENIED: [PCWSTR; 4] = [
    SE_DENY_BATCH_LOGON_NAME,
    SE_DENY_SERVICE_LOGON_NAME,
    SE_DENY_NETWORK_LOGON_NAME,
    SE_DENY_REMOTE_INTERACTIVE_LOGON_NAME,
];

/// The folders of an account are opened to a group, because the account itself passes the second check that
/// Windows makes for a restricted program.
fn group_of(account: &str) -> String {
    format!("{account}-group")
}

/// The account and its group, as `S-1-...`.
pub fn ids(account: &str) -> io::Result<(String, String)> {
    let text = |name: &str| to_text(PSID(lookup(name)?.as_mut_ptr().cast()));
    Ok((text(account)?, text(&group_of(account))?))
}

/// The one this program runs as.
pub fn current_user() -> io::Result<String> {
    let mut token = HANDLE::default();
    let mut buffer = [0u64; 32];
    let mut size = 0;
    unsafe {
        OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token)?;
        let room = size_of_val(&buffer) as u32;
        let read = GetTokenInformation(token, TokenUser, Some(buffer.as_mut_ptr().cast()), room, &mut size);
        let _ = CloseHandle(token);
        read?;
        to_text((*buffer.as_ptr().cast::<TOKEN_USER>()).User.Sid)
    }
}

/// Whether there is something with one of the two names on this computer.
pub fn is_taken(account: &str) -> io::Result<bool> {
    let is_there = |name: &str| match lookup(name) {
        Ok(_) => Ok(true),
        Err(error) if error_code(&error) == ERROR_NONE_MAPPED.0 => Ok(false),
        Err(error) => Err(error),
    };
    Ok(is_there(account)? || is_there(&group_of(account))?)
}

/// Leaves nothing behind if it does not work.
pub fn create(account: &str, password: &str) -> io::Result<()> {
    // that would be removed below
    if is_taken(account)? {
        return Err(io::Error::from_raw_os_error(ERROR_USER_EXISTS.0 as i32));
    }
    let created = try_create(account, password);
    if created.is_err() {
        let _ = remove(account);
    }
    created
}

fn try_create(account: &str, password: &str) -> io::Result<()> {
    let mut name = wide(account);
    let mut password = wide(password);
    let mut comment = wide(COMMENT);
    let mut group = wide(&group_of(account));
    let user = USER_INFO_1 {
        usri1_name: PWSTR(name.as_mut_ptr()),
        usri1_password: PWSTR(password.as_mut_ptr()),
        usri1_priv: USER_PRIV_USER,
        usri1_comment: PWSTR(comment.as_mut_ptr()),
        usri1_flags: UF_SCRIPT | UF_DONT_EXPIRE_PASSWD | UF_PASSWD_CANT_CHANGE,
        ..Default::default()
    };
    let about = LOCALGROUP_INFO_1 {
        lgrpi1_name: PWSTR(group.as_mut_ptr()),
        lgrpi1_comment: PWSTR(comment.as_mut_ptr()),
    };
    unsafe {
        check(NetUserAdd(None, 1, (&raw const user).cast(), None))?;
        check(NetLocalGroupAdd(None, 1, (&raw const about).cast(), None))?;
        let mut sid = lookup(account)?;
        let sid = PSID(sid.as_mut_ptr().cast());
        check(NetLocalGroupAddMember(None, PCWSTR(group.as_ptr()), sid))?;
        with_policy(|policy| LsaAddAccountRights(policy, sid, &DENIED.map(lsa_text)))?;
        let zero = 0u32;
        let value = Some((&raw const zero).cast());
        RegSetKeyValueW(HKEY_LOCAL_MACHINE, HIDDEN, PCWSTR(name.as_ptr()), REG_DWORD.0, value, 4).ok()?;
    }
    Ok(())
}

/// The account, its group and its own folder. Does no harm if some of it is gone already.
pub fn remove(account: &str) -> io::Result<()> {
    match lookup(account) {
        Ok(mut sid) => {
            let sid = PSID(sid.as_mut_ptr().cast());
            remove_profile(account, &to_text(sid)?)?;
            // without any the account is not known there at all
            let _ = with_policy(|policy| unsafe { LsaRemoveAccountRights(policy, sid, 1, None) });
        }
        Err(error) if error_code(&error) == ERROR_NONE_MAPPED.0 => {}
        Err(error) => return Err(error),
    }
    let name = HSTRING::from(account);
    unsafe {
        gone(NetLocalGroupDel(None, &HSTRING::from(group_of(account))), NERR_GroupNotFound)?;
        gone(NetUserDel(None, &name), NERR_UserNotFound)?;
        let _ = RegDeleteKeyValueW(HKEY_LOCAL_MACHINE, HIDDEN, &name);
    }
    for key in [HIDDEN, HIDDEN_PARENT] {
        if is_empty(key) {
            let _ = unsafe { RegDeleteKeyW(HKEY_LOCAL_MACHINE, key) };
        }
    }
    Ok(())
}

/// Windows needs a moment after the last program of the account has ended.
fn remove_profile(account: &str, sid: &str) -> io::Result<()> {
    let Some(folder) = profile(sid) else { return Ok(()) };
    let mut tries = 20;
    while let Err(error) = unsafe { DeleteProfileW(&HSTRING::from(sid), None, None) } {
        tries -= 1;
        if profile(sid).is_none() {
            break;
        } else if tries == 0 {
            return Err(error.into());
        }
        sleep(Duration::from_millis(500));
    }
    // it is satisfied with less than all of it
    let is_its_own = folder.file_name().is_some_and(|name| name.to_string_lossy().starts_with(account));
    if is_its_own && folder.exists() { std::fs::remove_dir_all(folder) } else { Ok(()) }
}

/// The folder of an account that has signed in before.
pub fn profile(sid: &str) -> Option<PathBuf> {
    let mut path = [0u16; 1024];
    let mut size = size_of_val(&path) as u32;
    let key = HSTRING::from(format!(r"{PROFILES}\{sid}"));
    let value = w!("ProfileImagePath");
    let data = Some(path.as_mut_ptr().cast());
    let read =
        unsafe { RegGetValueW(HKEY_LOCAL_MACHINE, &key, value, RRF_RT_REG_SZ, None, data, Some(&mut size)) };
    let end = path.iter().position(|unit| *unit == 0)?;
    read.is_ok().then(|| String::from_utf16_lossy(&path[..end]).into())
}

fn is_empty(key: PCWSTR) -> bool {
    let (mut opened, mut keys, mut values) = (HKEY::default(), 1, 1);
    unsafe {
        if RegOpenKeyExW(HKEY_LOCAL_MACHINE, key, None, KEY_READ, &mut opened).is_err() {
            return false;
        }
        let (keys_out, values_out) = (Some(&raw mut keys), Some(&raw mut values));
        let asked = RegQueryInfoKeyW(
            opened, None, None, None, keys_out, None, None, values_out, None, None, None, None,
        );
        let _ = RegCloseKey(opened);
        asked.is_ok() && keys == 0 && values == 0
    }
}

/// The bytes of the identifier, in whole numbers because of where they have to begin.
fn lookup(name: &str) -> io::Result<Vec<u64>> {
    // 68 bytes are the most it can have
    let mut sid = vec![0u64; 9];
    let mut size = (sid.len() * size_of::<u64>()) as u32;
    let mut domain = [0; 256];
    let mut domain_size = domain.len() as u32;
    let mut kind = Default::default();
    unsafe {
        LookupAccountNameW(
            None,
            &HSTRING::from(name),
            Some(PSID(sid.as_mut_ptr().cast())),
            &mut size,
            Some(PWSTR(domain.as_mut_ptr())),
            &mut domain_size,
            &mut kind,
        )?;
    }
    Ok(sid)
}

fn with_policy(work: impl FnOnce(LSA_HANDLE) -> NTSTATUS) -> io::Result<()> {
    let attributes = LSA_OBJECT_ATTRIBUTES::default();
    let mut policy = LSA_HANDLE::default();
    let access = (POLICY_CREATE_ACCOUNT | POLICY_LOOKUP_NAMES) as u32;
    unsafe {
        check(LsaNtStatusToWinError(LsaOpenPolicy(None, &attributes, access, &mut policy)))?;
        let result = work(policy);
        let _ = LsaClose(policy);
        check(LsaNtStatusToWinError(result))
    }
}

fn lsa_text(text: PCWSTR) -> LSA_UNICODE_STRING {
    let size = (unsafe { text.len() } * size_of::<u16>()) as u16;
    LSA_UNICODE_STRING { Length: size, MaximumLength: size, Buffer: PWSTR(text.0.cast_mut()) }
}

fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain([0]).collect()
}

fn check(code: u32) -> io::Result<()> {
    if code == NERR_Success { Ok(()) } else { Err(io::Error::from_raw_os_error(code as i32)) }
}

fn gone(code: u32, not_found: u32) -> io::Result<()> {
    if code == not_found { Ok(()) } else { check(code) }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_user_and_the_groups_of_windows_have_identifiers() {
        let me = current_user().unwrap();
        assert!(me.starts_with("S-1-5-21-"), "{me}");
        let mut name = lookup(&std::env::var("USERNAME").unwrap()).unwrap();
        assert_eq!(to_text(PSID(name.as_mut_ptr().cast())).unwrap(), me);
        assert!(profile(&me).unwrap().is_dir());
    }

    #[test]
    fn what_does_not_exist_is_told_apart_from_a_failure() {
        assert_eq!(error_code(&ids("whereleft-none").unwrap_err()), ERROR_NONE_MAPPED.0);
        assert_eq!(profile("S-1-5-21-1-2-3-4"), None);
        assert!(
            is_taken(&std::env::var("USERNAME").unwrap()).unwrap() && !is_taken("whereleft-none").unwrap()
        );
        assert!(!is_empty(w!("SOFTWARE")) && !is_empty(w!(r"SOFTWARE\nope")));
    }
}
