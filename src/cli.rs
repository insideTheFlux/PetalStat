//! Command-line flags: `--list-themes`, `--theme=<id>`, `--overlay`, `--start-minimized`.

/// Parsed command-line options. Unknown arguments are ignored (and reported in `ignored`), never fatal.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Options {
    /// Print "id<TAB>name" lines and exit.
    pub list_themes: bool,
    /// Theme requested with `--theme=<id>`.
    pub theme: Option<String>,
    /// Start in the small overlay window.
    pub overlay: bool,
    /// Start minimised.
    pub start_minimized: bool,
    /// Arguments that were not recognised.
    pub ignored: Vec<String>,
}

impl Options {
    /// Parses arguments (without the program name).
    pub fn parse<I, S>(args: I) -> Self
    where
        I: IntoIterator<Item = S>,
        S: AsRef<str>,
    {
        let mut o = Self::default();
        for arg in args {
            let arg = arg.as_ref();
            match arg {
                "--list-themes" => o.list_themes = true,
                "--overlay" => o.overlay = true,
                "--start-minimized" => o.start_minimized = true,
                _ => match arg.strip_prefix("--theme=") {
                    Some(id) if !id.is_empty() => o.theme = Some(id.to_string()),
                    _ => o.ignored.push(arg.to_string()),
                },
            }
        }
        o
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_all_flags() {
        let o = Options::parse(["--list-themes", "--theme=ridge", "--overlay", "--start-minimized"]);
        assert!(o.list_themes && o.overlay && o.start_minimized);
        assert_eq!(o.theme.as_deref(), Some("ridge"));
        assert!(o.ignored.is_empty());
    }

    #[test]
    fn empty_theme_and_unknown_flags_are_ignored() {
        let o = Options::parse(["--theme=", "--bogus"]);
        assert_eq!(o.theme, None);
        assert_eq!(o.ignored, vec!["--theme=", "--bogus"]);
    }

    #[test]
    fn no_args_is_default() {
        assert_eq!(Options::parse(Vec::<String>::new()), Options::default());
    }
}
