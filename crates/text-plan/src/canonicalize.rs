/// Converts CRLF and lone CR line endings to one logical newline without normalizing other text.
#[must_use]
pub fn canonicalize_line_endings(input: &str) -> String {
    let mut output = String::with_capacity(input.len());
    let mut scalars = input.chars().peekable();

    while let Some(scalar) = scalars.next() {
        if scalar == '\r' {
            if scalars.peek() == Some(&'\n') {
                let _ = scalars.next();
            }
            output.push('\n');
        } else {
            output.push(scalar);
        }
    }

    output
}

#[cfg(test)]
mod tests {
    use super::canonicalize_line_endings;

    #[test]
    fn converts_all_supported_line_ending_forms() {
        assert_eq!(canonicalize_line_endings("a\r\nb\rc\nd"), "a\nb\nc\nd");
    }

    #[test]
    fn preserves_combining_sequences_without_normalizing_them() {
        let decomposed = "e\u{301}";

        assert_eq!(canonicalize_line_endings(decomposed), decomposed);
    }
}
