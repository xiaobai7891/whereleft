//! What the user has typed, taken apart.

/// Something to look for.
#[derive(Clone, Debug, PartialEq)]
pub enum Atom {
    /// Anywhere in the name.
    Text(String),
    /// The whole name, with `*` and `?` in it.
    Glob(String),
    /// Folders below each other. The first one can be the end of a name, the last one the beginning.
    Path(Vec<String>),
}

#[derive(Clone, Debug, PartialEq)]
pub struct Term {
    /// It must not be there.
    pub not: bool,
    pub atom: Atom,
}

/// One of them is enough.
pub type Group = Vec<Term>;

/// Every group has to be met.
pub fn parse(input: &str) -> Vec<Group> {
    let mut groups: Vec<Group> = vec![];
    let mut has_bar = false;
    let mut rest = input.chars().peekable();
    while let Some(next) = rest.peek() {
        if next.is_whitespace() || *next == '|' {
            has_bar |= *next == '|';
            rest.next();
            continue;
        }
        let not = rest.next_if_eq(&'!').is_some();
        let (mut word, mut is_quoted) = (String::new(), false);
        while let Some(letter) = rest.next_if(|c| is_quoted || !c.is_whitespace() && *c != '|') {
            match letter {
                '"' => is_quoted = !is_quoted,
                letter => word.push(letter),
            }
        }
        let Some(atom) = atom(word) else { continue };
        let term = Term { not, atom };
        match groups.last_mut() {
            Some(group) if has_bar => group.push(term),
            _ => groups.push(vec![term]),
        }
        has_bar = false;
    }
    groups
}

fn atom(word: String) -> Option<Atom> {
    const SLASHES: [char; 2] = ['\\', '/'];
    if word.is_empty() {
        return None;
    }
    if word.contains(SLASHES) {
        let last = word.split(SLASHES).count() - 1;
        let parts = word.split(SLASHES).enumerate();
        let parts = parts.filter(|(i, part)| !part.is_empty() || *i == 0 || *i == last);
        let parts: Vec<String> = parts.map(|(_, part)| part.to_string()).collect();
        return parts.iter().any(|part| !part.is_empty()).then_some(Atom::Path(parts));
    }
    if let [letter, b':'] = word.as_bytes()
        && letter.is_ascii_alphabetic()
    {
        return Some(Atom::Path(vec![word, String::new()]));
    }
    Some(if word.contains(['*', '?']) { Atom::Glob(word) } else { Atom::Text(word) })
}

#[cfg(test)]
mod tests {
    use super::Atom::*;
    use super::*;

    fn yes(atom: Atom) -> Term {
        Term { not: false, atom }
    }

    fn no(atom: Atom) -> Term {
        Term { not: true, atom }
    }

    fn text(text: &str) -> Atom {
        Text(text.into())
    }

    fn path(parts: &[&str]) -> Atom {
        Path(parts.iter().map(|part| part.to_string()).collect())
    }

    #[test]
    fn words_are_all_wanted_and_a_bar_leaves_the_choice() {
        assert_eq!(parse("a b"), [[yes(text("a"))], [yes(text("b"))]]);
        assert_eq!(parse("a b|c"), [vec![yes(text("a"))], vec![yes(text("b")), yes(text("c"))]]);
        assert_eq!(parse("  a |  b "), [[yes(text("a")), yes(text("b"))]]);
        assert_eq!(parse("!a !b|c"), [vec![no(text("a"))], vec![no(text("b")), yes(text("c"))]]);
        assert_eq!(parse("wow!"), [[yes(text("wow!"))]]);
    }

    #[test]
    fn quotes_keep_things_together() {
        assert_eq!(parse(r#""x y" z"#), [[yes(text("x y"))], [yes(text("z"))]]);
        assert_eq!(parse(r#"!"x | !y""#), [[no(text("x | !y"))]]);
        assert_eq!(parse(r#"my" "file"#), [[yes(text("my file"))]]);
        assert_eq!(parse(r#"  "a b"#), [[yes(text("a b"))]]);
    }

    #[test]
    fn wildcards_and_paths_are_recognized() {
        assert_eq!(parse("*.pdf"), [[yes(Glob("*.pdf".into()))]]);
        assert_eq!(parse("a?c"), [[yes(Glob("a?c".into()))]]);
        assert_eq!(parse(r"docs\read"), [[yes(path(&["docs", "read"]))]]);
        assert_eq!(parse(r"!\appdata\"), [[no(path(&["", "appdata", ""]))]]);
        assert_eq!(parse("src/main.rs"), [[yes(path(&["src", "main.rs"]))]]);
        assert_eq!(parse(r#""c:\program files\""#), [[yes(path(&["c:", "program files", ""]))]]);
        assert_eq!(parse(r"docs\\*.md"), [[yes(path(&["docs", "*.md"]))]]);
        assert_eq!(parse("d:"), [[yes(path(&["d:", ""]))]]);
        assert_eq!(parse("ab:"), [[yes(text("ab:"))]]);
    }

    #[test]
    fn what_is_not_finished_yet_does_no_harm() {
        for nothing in ["", "   ", "|", "!", "! |", "\"", "\"\"", " | | ", r"\", "/", "!\""] {
            assert_eq!(parse(nothing), Vec::<Group>::new(), "{nothing:?}");
        }
        assert_eq!(parse("a |"), [[yes(text("a"))]]);
        assert_eq!(parse("| a"), [[yes(text("a"))]]);
        assert_eq!(parse("a | | b"), [[yes(text("a")), yes(text("b"))]]);
        assert_eq!(parse("a !"), [[yes(text("a"))]]);
    }
}
