//! What the program was started with.

use std::path::PathBuf;

use crate::searching::folder;
use crate::win::menuentry::FIND_IN;

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Args {
    /// Started by Windows after signing in: stay in the notification area.
    pub tray: bool,
    /// Show made-up data and leave the real files alone. For screenshots.
    pub demo: bool,
    /// The user wants to search in this folder.
    pub find_in: Option<PathBuf>,
}

impl Args {
    pub fn parse(args: impl IntoIterator<Item = String>) -> Self {
        let mut parsed = Self::default();
        let mut args = args.into_iter();
        while let Some(arg) = args.next() {
            match arg.as_str() {
                "--tray" => parsed.tray = true,
                "--demo" => parsed.demo = true,
                FIND_IN => parsed.find_in = args.next().and_then(|word| folder(&word)),
                _ => {}
            }
        }
        parsed
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn known_arguments_are_found_and_others_ignored() {
        let parse = |list: &[&str]| Args::parse(list.iter().map(|arg| arg.to_string()));
        assert_eq!(parse(&[]), Args::default());
        assert_eq!(parse(&["--tray"]), Args { tray: true, ..Args::default() });
        assert_eq!(parse(&["--what", "--demo", "file"]), Args { demo: true, ..Args::default() });
        assert_eq!(parse(&["--find-in", r"D:\订单"]).find_in, Some(r"D:\订单".into()));
        assert_eq!(parse(&["--find-in"]), Args::default());
    }
}
