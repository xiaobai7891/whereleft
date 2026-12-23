//! What the program was started with.

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Args {
    /// Started by Windows after signing in: stay in the notification area.
    pub tray: bool,
    /// Show made-up data and leave the real files alone. For screenshots.
    pub demo: bool,
}

impl Args {
    pub fn parse(args: impl IntoIterator<Item = String>) -> Self {
        let mut parsed = Self::default();
        for arg in args {
            match arg.as_str() {
                "--tray" => parsed.tray = true,
                "--demo" => parsed.demo = true,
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
        assert_eq!(parse(&["--tray"]), Args { tray: true, demo: false });
        assert_eq!(parse(&["--what", "--demo", "file"]), Args { tray: false, demo: true });
    }
}
