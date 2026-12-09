//! RFC 4180 CSV/TSV delimited table parser and HTML renderer.

use crate::html_sanitizer::escape_html;
use serde::{Deserialize, Serialize};

/// Default preview row cap for delimited CSV/TSV files.
pub const DEFAULT_MAX_DELIMITED_ROWS: usize = 1500;
/// Default preview column cap for delimited CSV/TSV files.
pub const DEFAULT_MAX_DELIMITED_COLS: usize = 64;

/// Structured bounded CSV/TSV table preview model.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct DelimitedTable {
    pub headers: Vec<String>,
    pub rows: Vec<Vec<String>>,
    pub col_count: usize,
    pub truncated: bool,
}

/// Converts a 0-based column index into an Excel column label (`0 -> A`, `25 -> Z`, `26 -> AA`).
pub fn excel_column_name(mut index: usize) -> String {
    let mut chars = Vec::new();
    loop {
        chars.push((b'A' + (index % 26) as u8) as char);
        if index < 26 {
            break;
        }
        index = index / 26 - 1;
    }
    chars.into_iter().rev().collect()
}

/// Returns `true` when `cell` looks like a formatted numeric/currency/percentage value
/// for right-aligned tabular display.
pub fn is_numeric_cell(cell: &str) -> bool {
    let trimmed = cell.trim();
    if trimmed.is_empty() || trimmed.len() > 32 {
        return false;
    }
    let mut cleaned = trimmed;
    if let Some(rest) = cleaned
        .strip_prefix('$')
        .or_else(|| cleaned.strip_prefix('¥'))
        .or_else(|| cleaned.strip_prefix('€'))
        .or_else(|| cleaned.strip_prefix('£'))
    {
        cleaned = rest.trim_start();
    }
    if let Some(rest) = cleaned.strip_suffix('%') {
        cleaned = rest.trim_end();
    }
    if let Some(rest) = cleaned
        .strip_prefix('+')
        .or_else(|| cleaned.strip_prefix('-'))
    {
        cleaned = rest;
    }
    if cleaned.is_empty() {
        return false;
    }
    let mut saw_digit = false;
    let mut saw_dot = false;
    for ch in cleaned.chars() {
        if ch.is_ascii_digit() {
            saw_digit = true;
        } else if ch == ',' {
            continue;
        } else if ch == '.' && !saw_dot {
            saw_dot = true;
        } else {
            return false;
        }
    }
    saw_digit
}

/// Parses RFC 4180 CSV or TSV text into a bounded [`DelimitedTable`].
pub fn parse_delimited(
    input: &str,
    delimiter: char,
    max_rows: usize,
    max_cols: usize,
) -> DelimitedTable {
    let stripped = input.strip_prefix('\u{FEFF}').unwrap_or(input);
    let chars: Vec<char> = stripped.chars().collect();

    let mut raw_rows: Vec<Vec<String>> = Vec::new();
    let mut current_row: Vec<String> = Vec::new();
    let mut field = String::new();
    let mut in_quotes = false;
    let mut truncated = false;
    let mut i = 0usize;

    let finish_field = |current_row: &mut Vec<String>, field: &mut String, truncated: &mut bool| {
        if current_row.len() < max_cols {
            current_row.push(std::mem::take(field));
        } else {
            *truncated = true;
            field.clear();
        }
    };

    let finish_row = |raw_rows: &mut Vec<Vec<String>>,
                      current_row: &mut Vec<String>,
                      field: &mut String,
                      truncated: &mut bool,
                      at_eof: bool| {
        finish_field(current_row, field, truncated);
        if current_row.len() == 1 && current_row[0].is_empty() && at_eof {
            current_row.clear();
            return;
        }
        if raw_rows.len() < max_rows {
            raw_rows.push(std::mem::take(current_row));
        } else {
            *truncated = true;
            current_row.clear();
        }
    };

    while i < chars.len() {
        if raw_rows.len() >= max_rows {
            truncated = true;
            break;
        }
        let ch = chars[i];
        if in_quotes {
            if ch == '"' {
                if i + 1 < chars.len() && chars[i + 1] == '"' {
                    field.push('"');
                    i += 2;
                } else {
                    in_quotes = false;
                    i += 1;
                }
            } else {
                field.push(ch);
                i += 1;
            }
        } else if ch == '"' && field.is_empty() {
            in_quotes = true;
            i += 1;
        } else if ch == delimiter {
            finish_field(&mut current_row, &mut field, &mut truncated);
            i += 1;
        } else if ch == '\r' {
            if i + 1 < chars.len() && chars[i + 1] == '\n' {
                i += 2;
            } else {
                i += 1;
            }
            finish_row(
                &mut raw_rows,
                &mut current_row,
                &mut field,
                &mut truncated,
                i >= chars.len(),
            );
        } else if ch == '\n' {
            i += 1;
            finish_row(
                &mut raw_rows,
                &mut current_row,
                &mut field,
                &mut truncated,
                i >= chars.len(),
            );
        } else {
            field.push(ch);
            i += 1;
        }
    }

    if !field.is_empty() || !current_row.is_empty() {
        if raw_rows.len() < max_rows {
            finish_row(
                &mut raw_rows,
                &mut current_row,
                &mut field,
                &mut truncated,
                true,
            );
        } else {
            truncated = true;
        }
    }

    if raw_rows.is_empty() {
        return DelimitedTable {
            headers: Vec::new(),
            rows: Vec::new(),
            col_count: 0,
            truncated,
        };
    }

    let col_count = raw_rows.iter().map(Vec::len).max().unwrap_or(1).max(1);
    let mut iter = raw_rows.into_iter();
    let header_raw = iter.next().unwrap_or_default();
    let headers = (0..col_count)
        .map(|c| {
            header_raw
                .get(c)
                .filter(|s| !s.is_empty())
                .cloned()
                .unwrap_or_else(|| excel_column_name(c))
        })
        .collect();
    let rows = iter.collect();

    DelimitedTable {
        headers,
        rows,
        col_count,
        truncated,
    }
}

/// Renders a [`DelimitedTable`] as a safe, HTML-escaped spreadsheet grid snippet.
pub fn render_delimited_html(table: &DelimitedTable) -> String {
    if table.col_count == 0 {
        return String::new();
    }
    let mut html = String::from(
        "<div class=\"lumen-sheet-shell\"><div class=\"lumen-sheet-wrap\"><table class=\"lumen-grid-table\"><thead><tr><th class=\"lumen-row-num\">#</th>",
    );
    for c in 0..table.col_count {
        let label = table
            .headers
            .get(c)
            .filter(|s| !s.is_empty())
            .cloned()
            .unwrap_or_else(|| excel_column_name(c));
        html.push_str("<th>");
        html.push_str(&escape_html(&label));
        html.push_str("</th>");
    }
    html.push_str("</tr></thead><tbody>");
    for (idx, row) in table.rows.iter().enumerate() {
        html.push_str(&format!("<tr><td class=\"lumen-row-num\">{}</td>", idx + 1));
        for c in 0..table.col_count {
            let cell = row.get(c).map(String::as_str).unwrap_or("");
            if is_numeric_cell(cell) {
                html.push_str("<td class=\"lumen-num\">");
            } else {
                html.push_str("<td>");
            }
            html.push_str(&escape_html(cell));
            html.push_str("</td>");
        }
        html.push_str("</tr>");
    }
    html.push_str("</tbody></table></div>");
    if table.truncated {
        html.push_str("<div class=\"lumen-truncated-note\">Preview truncated.</div>");
    }
    html.push_str("</div>");
    html
}
