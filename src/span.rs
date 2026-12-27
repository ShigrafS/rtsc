// Compact 8-byte source span for AST nodes and tokens.
// Avoid storing full file paths or line/col numbers directly on hot AST nodes.

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[repr(C)]
pub struct Span {
    pub start: u32,
    pub end: u32,
}

impl Span {
    #[inline]
    pub const fn new(start: u32, end: u32) -> Self {
        Self { start, end }
    }

    #[inline]
    pub fn len(&self) -> u32 {
        self.end.saturating_sub(self.start)
    }

    #[inline]
    pub fn is_empty(&self) -> bool {
        self.start >= self.end
    }

    /// Returns a span clamped to the source length with `start <= end`.
    /// Invalid spans (start > end) collapse to an empty span at `min(start, end)`.
    #[inline]
    pub fn clamped(&self, source_len: usize) -> Span {
        let max = source_len.min(u32::MAX as usize) as u32;
        let start = self.start.min(max);
        let end = self.end.min(max);
        if start > end {
            Span::new(end, end)
        } else {
            Span::new(start, end)
        }
    }
}

// Line start offsets table for binary search location lookups on diagnostics path.
#[derive(Debug, Clone, Default)]
pub struct LineStarts {
    starts: Vec<u32>,
    source_len: u32,
}

impl LineStarts {
    pub fn new(source: &str) -> Self {
        let mut starts = vec![0];
        for (i, byte) in source.bytes().enumerate() {
            if byte == b'\n' {
                starts.push((i + 1) as u32);
            }
        }
        Self {
            starts,
            source_len: source.len().min(u32::MAX as usize) as u32,
        }
    }

    /// Number of lines. A trailing newline creates one empty final line.
    pub fn line_count(&self) -> usize {
        self.starts.len()
    }

    /// Returns the byte offset where the 0-based line begins.
    pub fn line_start(&self, line_index: usize) -> u32 {
        self.starts.get(line_index).copied().unwrap_or(self.source_len)
    }

    /// Returns the byte offset just past the line's content, excluding the
    /// trailing `\n` (and `\r` for CRLF). For the final line this is `source_len`.
    pub fn line_end(&self, source: &str, line_index: usize) -> u32 {
        let start = self.line_start(line_index) as usize;
        if start >= source.len() {
            return source.len() as u32;
        }
        let mut end = if line_index + 1 < self.starts.len() {
            self.starts[line_index + 1] as usize
        } else {
            source.len()
        };
        if end > start && source.as_bytes()[end - 1] == b'\n' {
            end -= 1;
        }
        if end > start && source.as_bytes()[end - 1] == b'\r' {
            end -= 1;
        }
        end.min(source.len()) as u32
    }

    /// 0-based line index for a byte offset, clamped to the source bounds.
    pub fn line_index(&self, pos: u32) -> usize {
        let clamped = pos.min(self.source_len);
        match self.starts.binary_search(&clamped) {
            Ok(idx) => idx,
            Err(idx) => idx.saturating_sub(1),
        }
    }

    // Binary search to convert source byte offset to 1-based (line, byte column).
    // The column is a 1-based UTF-8 byte offset within the line, kept for
    // backwards compatibility. Use `char_column` / display helpers when
    // rendering to users.
    pub fn location(&self, pos: u32) -> (u32, u32) {
        let clamped = pos.min(self.source_len);
        let idx = self.line_index(clamped);
        let line_start = self.starts.get(idx).copied().unwrap_or(0);
        let col = clamped.saturating_sub(line_start) + 1;
        ((idx + 1) as u32, col)
    }

    /// 1-based column measured in Unicode scalar values from the line start.
    /// Byte offsets inside a multi-byte character are rounded down safely.
    pub fn char_column(&self, source: &str, pos: u32) -> u32 {
        let clamped = (pos.min(self.source_len)) as usize;
        let line_idx = self.line_index(pos as u32);
        let line_start = (self.line_start(line_idx) as usize).min(source.len());
        let end = floor_char_boundary(source, clamped.min(source.len()));
        if end <= line_start {
            return 1;
        }
        source[line_start..end].chars().count() as u32 + 1
    }

    /// 1-based visual display column. Tabs expand to tab stops and wide Unicode
    /// characters count as two columns. Non-boundary byte offsets are rounded
    /// down safely.
    pub fn display_column(&self, source: &str, pos: u32, tab_width: usize) -> u32 {
        let clamped = (pos.min(self.source_len)) as usize;
        let line_idx = self.line_index(pos as u32);
        let line_start = (self.line_start(line_idx) as usize).min(source.len());
        let end = floor_char_boundary(source, clamped.min(source.len()));
        if end <= line_start {
            return 1;
        }
        let tab_width = tab_width.max(1);
        let mut width = 0usize;
        for ch in source[line_start..end].chars() {
            width += char_display_width(ch, width, tab_width);
        }
        width as u32 + 1
    }
}

/// Largest char boundary at or before `index`.
pub fn floor_char_boundary(source: &str, mut index: usize) -> usize {
    let max = source.len();
    index = index.min(max);
    while index > 0 && !source.is_char_boundary(index) {
        index -= 1;
    }
    index
}

/// Display width of a single character at a given current column.
pub fn char_display_width(ch: char, column: usize, tab_width: usize) -> usize {
    match ch {
        '\t' => {
            let width = tab_width.max(1);
            width - (column % width)
        }
        c if (c as u32) < 0x20 || (0x7f..0xa0).contains(&(c as u32)) => 0,
        c if is_zero_width(c) => 0,
        c if is_wide(c) => 2,
        _ => 1,
    }
}

fn is_zero_width(ch: char) -> bool {
    matches!(
        ch as u32,
        0x0300..=0x036F
            | 0x0483..=0x0489
            | 0x0591..=0x05BD
            | 0x200B..=0x200F
            | 0x202A..=0x202E
            | 0x2060..=0x2064
            | 0xFE00..=0xFE0F
            | 0xFE20..=0xFE2F
    )
}

fn is_wide(ch: char) -> bool {
    matches!(
        ch as u32,
        0x1100..=0x115F
            | 0x2E80..=0x303E
            | 0x3041..=0x33FF
            | 0x3400..=0x4DBF
            | 0x4E00..=0x9FFF
            | 0xA000..=0xA4CF
            | 0xAC00..=0xD7A3
            | 0xF900..=0xFAFF
            | 0xFE10..=0xFE19
            | 0xFE30..=0xFE6F
            | 0xFF00..=0xFF60
            | 0xFFE0..=0xFFE6
            | 0x1F300..=0x1FAFF
            | 0x20000..=0x3FFFD
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_span_size() {
        assert_eq!(std::mem::size_of::<Span>(), 8);
    }

    #[test]
    fn test_line_starts_lookup() {
        let src = "const x = 1;\nconst y = 2;\nconsole.log(x);";
        let table = LineStarts::new(src);
        // Line 1: 'c' at 0
        assert_eq!(table.location(0), (1, 1));
        // Line 2: 'c' at 13
        assert_eq!(table.location(13), (2, 1));
        // Line 3: 'c' at 26
        assert_eq!(table.location(26), (3, 1));
    }

    #[test]
    fn test_clamped_span_handles_invalid_bounds() {
        assert_eq!(Span::new(10, 5).clamped(20), Span::new(5, 5));
        assert_eq!(Span::new(5, 100).clamped(20), Span::new(5, 20));
    }

    #[test]
    fn test_unicode_and_display_columns() {
        let src = "\tconst µ = \"é😀\";";
        let table = LineStarts::new(src);
        // Byte offset of 'µ' is 7 (tab=1, const=5, space=1) but char column is 8.
        let mu = src.find('µ').unwrap() as u32;
        assert_eq!(table.location(mu), (1, 8));
        assert_eq!(table.char_column(src, mu), 8);
        assert_eq!(table.display_column(src, mu, 4), 11);
    }

    #[test]
    fn test_mid_character_offsets_do_not_panic() {
        let src = "const é = 1;";
        let table = LineStarts::new(src);
        // Byte offset in the middle of the two-byte 'é' character.
        let mid = src.find('é').unwrap() as u32 + 1;
        let _ = table.char_column(src, mid);
        let _ = table.display_column(src, mid, 4);
        let _ = table.location(mid);
    }

    #[test]
    fn test_crlf_line_end_and_eof_line() {
        let src = "a\r\nb";
        let table = LineStarts::new(src);
        assert_eq!(table.line_count(), 2);
        assert_eq!(table.line_end(src, 0), 1);
        assert_eq!(table.location(4), (2, 2));

        let trailing = "a\n";
        let table = LineStarts::new(trailing);
        assert_eq!(table.line_count(), 2);
        assert_eq!(table.location(2), (2, 1));
    }
}
