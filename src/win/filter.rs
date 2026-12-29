//! The text of PDF files, as Windows finds it for its own search. What does that has to read anything that
//! somebody has sent, so it runs in a process of its own that can do little else.

use std::io;
use std::time::{Duration, Instant};

use windows::Win32::Foundation::HANDLE;
use windows::Win32::Security::{
    CreateWellKnownSid, PSID, SECURITY_MAX_SID_SIZE, SID_AND_ATTRIBUTES, SetTokenInformation,
    TOKEN_ADJUST_DEFAULT, TOKEN_MANDATORY_LABEL, TokenIntegrityLevel, WinLowLabelSid,
};
use windows::Win32::Storage::IndexServer::{CHUNK_TEXT, IFilter, STAT_CHUNK};
use windows::Win32::System::Com::{CLSCTX_INPROC_SERVER, CoCreateInstance};
use windows::Win32::System::SystemServices::SE_GROUP_INTEGRITY;
use windows::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};
use windows::Win32::UI::Shell::PropertiesSystem::IInitializeWithStream;
use windows::Win32::UI::Shell::SHCreateMemStream;
use windows::core::{Error, GUID, Interface, PWSTR, Result};

/// In `Windows.Data.Pdf.dll`.
const PDF: GUID = GUID::from_u128(0x6c337b26_3e38_4f98_813b_fba18bab64f5);
/// More text than this is of no use to anybody.
pub const LONGEST: usize = 32 << 20;

/// This process can only read from now on, whatever happens to it. That is enough for everything here.
pub fn give_up_rights() -> io::Result<()> {
    unsafe {
        let mut token = HANDLE::default();
        OpenProcessToken(GetCurrentProcess(), TOKEN_ADJUST_DEFAULT, &mut token)?;
        // it is only closed with the process
        let mut sid = [0u32; SECURITY_MAX_SID_SIZE as usize / 4];
        let sid = PSID(sid.as_mut_ptr().cast());
        let mut size = SECURITY_MAX_SID_SIZE;
        CreateWellKnownSid(WinLowLabelSid, None, Some(sid), &mut size)?;
        let label = TOKEN_MANDATORY_LABEL {
            Label: SID_AND_ATTRIBUTES { Sid: sid, Attributes: SE_GROUP_INTEGRITY as u32 },
        };
        let size = size_of_val(&label) as u32 + size;
        SetTokenInformation(token, TokenIntegrityLevel, (&raw const label).cast(), size)?;
    }
    Ok(())
}

/// Each part that belongs together is a line. It ends after this `time`, whether or not that is everything. The
/// calling thread needs COM.
pub fn text_of_pdf(file: &[u8], time: Duration) -> Result<String> {
    /// Paragraphs and lines as they are, and nothing about the document besides its text.
    const FLAGS: u32 = 1 | 2 | 4 | 8;
    const END_OF_CHUNKS: i32 = 0x8004_1700_u32 as i32;
    const MOST_ERRORS: usize = 100;
    let end = Instant::now() + time;
    unsafe {
        // Windows cannot open files with very long paths
        let stream = SHCreateMemStream(Some(file)).ok_or_else(Error::from_thread)?;
        let reader: IInitializeWithStream = CoCreateInstance(&PDF, None, CLSCTX_INPROC_SERVER)?;
        reader.Initialize(&stream, 0)?;
        let filter: IFilter = reader.cast()?;
        let mut about = 0;
        windows::core::HRESULT(filter.Init(FLAGS, &[], &mut about)).ok()?;
        let (mut text, mut errors) = (String::new(), 0);
        while text.len() < LONGEST && errors < MOST_ERRORS && Instant::now() < end {
            let mut chunk = STAT_CHUNK::default();
            match filter.GetChunk(&mut chunk) {
                END_OF_CHUNKS => break,
                code if code < 0 => {
                    errors += 1;
                    continue;
                }
                _ => {}
            }
            if chunk.flags.0 & CHUNK_TEXT.0 == 0 {
                continue;
            }
            loop {
                let mut buffer = [0u16; 4_096];
                let mut length = buffer.len() as u32;
                if filter.GetText(&mut length, PWSTR(buffer.as_mut_ptr())) < 0 || length == 0 {
                    break;
                }
                text += &String::from_utf16_lossy(&buffer[..buffer.len().min(length as usize)]);
                if text.len() >= LONGEST {
                    break;
                }
            }
            text.push('\n');
        }
        Ok(text)
    }
}
