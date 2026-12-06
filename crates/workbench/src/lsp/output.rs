pub const MAX_OUTPUT_LINES: usize = 10_000;

#[derive(Default)]
pub struct OutputLog {
    lines: Vec<(String, String)>,
    rev: u64,
}

impl OutputLog {
    pub fn push(&mut self, server_id: &str, text: impl Into<String>) {
        if self.lines.len() >= MAX_OUTPUT_LINES {
            let excess = self.lines.len() - MAX_OUTPUT_LINES + 1;
            self.lines.drain(..excess);
        }
        self.lines.push((server_id.to_string(), text.into()));
        self.rev += 1;
    }

    pub fn lines(&self) -> &[(String, String)] {
        &self.lines
    }

    pub fn rev(&self) -> u64 {
        self.rev
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keeps_last_ten_thousand_lines() {
        let mut log = OutputLog::default();
        for i in 0..(MAX_OUTPUT_LINES + 5) {
            log.push("rust-analyzer", format!("line {i}"));
        }
        assert_eq!(log.lines().len(), MAX_OUTPUT_LINES);
        assert_eq!(log.lines()[0], ("rust-analyzer".into(), "line 5".into()));
        assert_eq!(
            log.lines()[MAX_OUTPUT_LINES - 1],
            ("rust-analyzer".into(), format!("line {}", MAX_OUTPUT_LINES + 4))
        );
    }
}
