//! Tabwriter, light box-drawing table, CSV renderer, and bytefmt-compatible size formatting.

use std::fmt::Write as _;

/// Aligns tab-separated columns similar to Go's `text/tabwriter` with configurable padding.
#[derive(Debug, Clone)]
pub struct TabWriter {
    padding: usize,
    discard_empty_columns: bool,
    rows: Vec<Vec<String>>,
}

impl Default for TabWriter {
    fn default() -> Self {
        Self::new(4)
    }
}

impl TabWriter {
    /// Creates a new `TabWriter` with the given minimum padding between columns.
    pub fn new(padding: usize) -> Self {
        Self {
            padding,
            discard_empty_columns: false,
            rows: Vec::new(),
        }
    }

    /// Configures whether trailing/all-empty columns are discarded.
    pub fn discard_empty_columns(mut self, discard: bool) -> Self {
        self.discard_empty_columns = discard;
        self
    }

    /// Appends a line split on `'\t'`.
    pub fn row_str(&mut self, line: &str) {
        let cells: Vec<String> = line
            .trim_end_matches('\n')
            .split('\t')
            .map(ToString::to_string)
            .collect();
        self.rows.push(cells);
    }

    /// Appends an already split row of cells.
    pub fn row(&mut self, cells: impl IntoIterator<Item = impl Into<String>>) {
        self.rows.push(cells.into_iter().map(Into::into).collect());
    }

    /// Renders all rows with aligned columns.
    pub fn render(&self) -> String {
        if self.rows.is_empty() {
            return String::new();
        }
        let max_cols = self.rows.iter().map(Vec::len).max().unwrap_or(0);
        if max_cols == 0 {
            return String::new();
        }

        let mut widths = vec![0usize; max_cols];
        for row in &self.rows {
            // Go tabwriter only pads cells that are followed by another cell (terminated by '\t')
            let last_idx = row.len().saturating_sub(1);
            for (idx, cell) in row.iter().enumerate() {
                if idx < last_idx || self.discard_empty_columns {
                    widths[idx] = widths[idx].max(cell.chars().count());
                }
            }
        }

        let mut out = String::new();
        for row in &self.rows {
            let last_idx = row.len().saturating_sub(1);
            for (idx, cell) in row.iter().enumerate() {
                out.push_str(cell);
                if idx < last_idx {
                    let len = cell.chars().count();
                    let pad = widths[idx].saturating_sub(len) + self.padding;
                    for _ in 0..pad {
                        out.push(' ');
                    }
                }
            }
            out.push('\n');
        }
        out
    }
}

/// Renders a table using `go-pretty`'s `StyleLight` box-drawing characters or RFC 4180 CSV.
#[derive(Debug, Clone, Default)]
pub struct PrettyTable {
    headers: Vec<String>,
    rows: Vec<Vec<String>>,
}

impl PrettyTable {
    /// Creates an empty table.
    pub fn new() -> Self {
        Self::default()
    }

    /// Sets the table header row.
    pub fn set_header(&mut self, headers: impl IntoIterator<Item = impl Into<String>>) {
        self.headers = headers.into_iter().map(Into::into).collect();
    }

    /// Appends a data row.
    pub fn add_row(&mut self, row: impl IntoIterator<Item = impl Into<String>>) {
        self.rows.push(row.into_iter().map(Into::into).collect());
    }

    /// Returns whether any header or rows exist.
    pub fn is_empty(&self) -> bool {
        self.headers.is_empty() && self.rows.is_empty()
    }

    /// Renders the table with `StyleLight` Unicode box-drawing borders.
    pub fn render(&self) -> String {
        let cols = self
            .headers
            .len()
            .max(self.rows.iter().map(Vec::len).max().unwrap_or(0));
        if cols == 0 {
            return String::new();
        }

        let mut widths = vec![0usize; cols];
        for (i, h) in self.headers.iter().enumerate() {
            widths[i] = widths[i].max(h.chars().count());
        }
        for row in &self.rows {
            for (i, cell) in row.iter().enumerate() {
                widths[i] = widths[i].max(cell.chars().count());
            }
        }

        let mut out = String::new();
        Self::write_border(&mut out, &widths, '┌', '┬', '┐', '─');
        if !self.headers.is_empty() {
            let upper: Vec<String> = self.headers.iter().map(|h| h.to_uppercase()).collect();
            Self::write_data_row(&mut out, &upper, &widths);
            Self::write_border(&mut out, &widths, '├', '┼', '┤', '─');
        }
        for row in &self.rows {
            Self::write_data_row(&mut out, row, &widths);
        }
        Self::write_border(&mut out, &widths, '└', '┴', '┘', '─');
        out
    }

    fn write_border(
        out: &mut String,
        widths: &[usize],
        left: char,
        mid: char,
        right: char,
        fill: char,
    ) {
        out.push(left);
        for (idx, w) in widths.iter().enumerate() {
            for _ in 0..(*w + 2) {
                out.push(fill);
            }
            if idx + 1 < widths.len() {
                out.push(mid);
            }
        }
        out.push(right);
        out.push('\n');
    }

    fn write_data_row(out: &mut String, row: &[String], widths: &[usize]) {
        out.push('│');
        for (idx, w) in widths.iter().enumerate() {
            let cell = row.get(idx).map(String::as_str).unwrap_or("");
            let len = cell.chars().count();
            out.push(' ');
            out.push_str(cell);
            for _ in 0..(*w - len + 1) {
                out.push(' ');
            }
            out.push('│');
        }
        out.push('\n');
    }

    /// Renders the table as RFC 4180 CSV.
    pub fn render_csv(&self) -> String {
        let mut out = String::new();
        if !self.headers.is_empty() {
            Self::write_csv_row(&mut out, &self.headers);
        }
        for row in &self.rows {
            Self::write_csv_row(&mut out, row);
        }
        out
    }

    fn write_csv_row(out: &mut String, row: &[String]) {
        for (idx, cell) in row.iter().enumerate() {
            if idx > 0 {
                out.push(',');
            }
            if cell.contains([',', '"', '\n', '\r']) {
                out.push('"');
                for ch in cell.chars() {
                    if ch == '"' {
                        out.push('"');
                    }
                    out.push(ch);
                }
                out.push('"');
            } else {
                out.push_str(cell);
            }
        }
        out.push('\n');
    }
}

/// Formats a byte count identically to Go's `code.cloudfoundry.org/bytefmt.ByteSize`.
pub fn format_byte_size(bytes: u64) -> String {
    const KIB: f64 = 1024.0;
    const MIB: f64 = KIB * 1024.0;
    const GIB: f64 = MIB * 1024.0;
    const TIB: f64 = GIB * 1024.0;
    const PIB: f64 = TIB * 1024.0;
    const EIB: f64 = PIB * 1024.0;

    let b = bytes as f64;
    let (value, unit) = if b >= EIB {
        (b / EIB, "E")
    } else if b >= PIB {
        (b / PIB, "P")
    } else if b >= TIB {
        (b / TIB, "T")
    } else if b >= GIB {
        (b / GIB, "G")
    } else if b >= MIB {
        (b / MIB, "M")
    } else if b >= KIB {
        (b / KIB, "K")
    } else {
        return format!("{bytes}B");
    };

    let mut s = String::new();
    let _ = write!(s, "{value:.1}");
    if let Some(trimmed) = s.strip_suffix(".0") {
        format!("{trimmed}{unit}")
    } else {
        format!("{s}{unit}")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_format_byte_size() {
        assert_eq!(format_byte_size(0), "0B");
        assert_eq!(format_byte_size(1023), "1023B");
        assert_eq!(format_byte_size(1024), "1K");
        assert_eq!(format_byte_size(1536), "1.5K");
        assert_eq!(format_byte_size(1024 * 1024), "1M");
        assert_eq!(format_byte_size(2 * 1024 * 1024 * 1024), "2G");
    }

    #[test]
    fn test_tabwriter() {
        let mut tw = TabWriter::new(4);
        tw.row(["NAME", "VALUE"]);
        tw.row(["a", "1"]);
        tw.row(["longer", "2"]);
        let rendered = tw.render();
        assert_eq!(rendered, "NAME      VALUE\na         1\nlonger    2\n");
    }

    #[test]
    fn test_pretty_table_and_csv() {
        let mut t = PrettyTable::new();
        t.set_header(["Col1", "Col2"]);
        t.add_row(["a", "b,c"]);
        let csv = t.render_csv();
        assert_eq!(csv, "Col1,Col2\na,\"b,c\"\n");
        let box_table = t.render();
        assert!(box_table.contains("COL1"));
        assert!(box_table.contains("│ a"));
    }
}
