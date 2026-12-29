//! Guesses how serious a log line is from the words in it.

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Level {
    Error,
    Warning,
    Normal,
    Debug,
}

/// `line` must be in lower case.
pub fn of(line: &str) -> Level {
    let mut level = Level::Normal;
    let mut previous = "";
    for word in line.split(|c: char| !c.is_alphanumeric()).filter(|w| !w.is_empty()) {
        // "0 errors" and "no warnings" are good news.
        let none = matches!(previous, "0" | "no" | "without");
        previous = word;
        match word {
            _ if none => {}
            "fatal" | "panic" | "panicked" | "critical" | "crit" | "severe" | "err" | "errors" | "fail" | "failed"
            | "failure" => return Level::Error,
            // Also catches names such as TypeError and NullReferenceException.
            _ if word.ends_with("error") || word.ends_with("exception") => return Level::Error,
            "warn" | "warning" | "warnings" => level = Level::Warning,
            "debug" | "trace" | "verbose" if level == Level::Normal => level = Level::Debug,
            _ => {}
        }
    }
    level
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recognizes_levels() {
        assert_eq!(of("10:00 [error] x"), Level::Error);
        assert_eq!(of("uncaught typeerror: x"), Level::Error);
        assert_eq!(of("build finished: 0 errors, 2 warnings"), Level::Warning);
        assert_eq!(of("no errors found"), Level::Normal);
        assert_eq!(of("debug: x"), Level::Debug);
        assert_eq!(of("looked in the mirror"), Level::Normal);
    }
}
