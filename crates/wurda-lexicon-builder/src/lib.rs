#![forbid(unsafe_code)]

//! Wurda Lexicon builder crate.

/// Returns the crate version string.
pub fn version() -> &'static str {
    wurda_lexicon::version()
}

#[cfg(test)]
mod tests {
    use super::version;

    #[test]
    fn version_matches_lexicon() {
        assert_eq!(version(), wurda_lexicon::version());
    }
}
