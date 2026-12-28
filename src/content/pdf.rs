//! PDF files are read by another copy of this program, one after the other. It can crash or take forever without
//! anybody noticing.

use std::io::{self, BufRead, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::mpsc::{Receiver, channel};
use std::thread;
use std::time::Duration;

use crate::win::Com;
use crate::win::filter::{give_up_rights, text_of_pdf};
use crate::win::process::Leash;

/// What that copy is started with.
pub const READ: &str = "--read-pdf";
/// Instead of a length: it could not be read.
const FAILED: u32 = u32::MAX;
const PATIENCE: Duration = Duration::from_secs(10);
/// No file is worth more memory than this.
const MEMORY: usize = 1 << 30;

/// The other copy. Gets paths, each in a line, and answers with the length of the text and the text.
pub fn serve() -> i32 {
    if give_up_rights().is_err() {
        return 1;
    }
    let _com = Com::start();
    let mut out = io::stdout();
    for path in io::stdin().lock().lines() {
        let Ok(path) = path else { break };
        let text = text_of_pdf(Path::new(&path)).ok();
        let length = text.as_ref().map_or(FAILED, |text| text.len() as u32);
        let text = text.unwrap_or_default();
        let sent = out.write_all(&length.to_le_bytes()).and_then(|()| out.write_all(text.as_bytes()));
        if sent.and_then(|()| out.flush()).is_err() {
            break;
        }
    }
    0
}

struct Helper {
    child: Child,
    questions: ChildStdin,
    answers: Receiver<Option<String>>,
    /// It ends together with this process.
    _leash: Leash,
}

impl Helper {
    fn start(program: &Path) -> io::Result<Self> {
        let mut child = Command::new(program)
            .arg(READ)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()?;
        let missing = || io::Error::from(io::ErrorKind::BrokenPipe);
        let (questions, mut out) =
            (child.stdin.take().ok_or_else(missing)?, child.stdout.take().ok_or_else(missing)?);
        let leash = Leash::new(MEMORY).and_then(|leash| leash.add(&child).map(|()| leash));
        if leash.is_err() {
            let _ = child.kill();
        }
        let (sender, answers) = channel();
        thread::spawn(move || {
            let mut read = || -> io::Result<Option<String>> {
                let mut length = [0; 4];
                out.read_exact(&mut length)?;
                let length = u32::from_le_bytes(length);
                if length == FAILED {
                    return Ok(None);
                }
                let mut text = vec![];
                (&mut out).take(length.into()).read_to_end(&mut text)?;
                Ok(Some(String::from_utf8_lossy(&text).into_owned()))
            };
            while let Ok(answer) = read() {
                if sender.send(answer).is_err() {
                    break;
                }
            }
        });
        Ok(Self { child, questions, answers, _leash: leash? })
    }

    /// An error means that it is of no use any more.
    fn read(&mut self, path: &str) -> io::Result<Option<String>> {
        writeln!(self.questions, "{path}")?;
        self.answers.recv_timeout(PATIENCE).map_err(|_| io::ErrorKind::TimedOut.into())
    }
}

impl Drop for Helper {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// Starts the other copy when it is needed.
pub struct Reader {
    program: PathBuf,
    helper: Option<Helper>,
}

impl Reader {
    /// `program` is this one.
    pub fn new(program: PathBuf) -> Self {
        Self { program, helper: None }
    }

    /// Nothing if it cannot be read.
    pub fn read(&mut self, path: &Path) -> Option<String> {
        let path = path.to_str()?;
        if self.helper.is_none() {
            self.helper = Some(Helper::start(&self.program).ok()?);
        }
        let answer = self.helper.as_mut()?.read(path);
        if answer.is_err() {
            self.helper = None;
        }
        answer.ok()?
    }
}
