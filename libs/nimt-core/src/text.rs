//! Small text helpers shared across crates.

/// Offset of the start of the line containing `off`.
pub fn line_start(t: &str, off: usize) -> usize {
    t[..off].rfind('\n').map_or(0, |p| p + 1)
}

#[cfg(test)]
mod tests {
    use super::line_start;

    #[test]
    fn finds_line_start() {
        assert_eq!(line_start("ab\ncd", 4), 3);
        assert_eq!(line_start("ab\ncd", 1), 0);
        assert_eq!(line_start("ab\ncd", 3), 3);
    }
}
