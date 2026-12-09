//! Private grid records. Each buffer starts with the default pen, and retains
//! the last explicit style across its rows. A row has an explicit wrap flag and
//! ends with implicit default blanks. Length-framed text can contain any UTF-8.

use std::collections::VecDeque;
use std::io::{self, BufRead, Read, Write};
use std::str::{self, FromStr};

use super::{BufferState, CellState, LineState};
use crate::cell::Occupancy;
use crate::color::Color;
use crate::pen::{Intensity, Pen};
use crate::state::{validate_pen, validate_scrollback_limit, validate_size, StateLimits};
use unicode_width::UnicodeWidthChar;

// The longest record contains the two buffer row counts or a complete pen.
const MAX_RECORD_BYTES: u64 = 96;
// A short gap within a default-pen text run is cheaper as literal spaces.
const SKIP_GAP: usize = 16;

pub(crate) fn write_buffers(
    mut writer: impl Write,
    first: &mut BufferState,
    second: &mut BufferState,
) -> io::Result<()> {
    writeln!(writer, "grid {} {}", first.lines.len(), second.lines.len())?;
    let mut text = String::new();
    write_rows(&mut writer, first, &mut text)?;
    write_rows(&mut writer, second, &mut text)?;
    first.clear_lines();
    second.clear_lines();
    Ok(())
}

fn write_rows(writer: &mut impl Write, buffer: &BufferState, text: &mut String) -> io::Result<()> {
    let mut pen = Pen::default();
    for row in &buffer.lines {
        writer.write_all(if row.wrapped { b"wrapped\n" } else { b"row\n" })?;
        let end = row
            .cells
            .iter()
            .rposition(|cell| !is_default_blank(cell))
            .map_or(0, |last| last + 1);
        let mut col = 0;
        while col < end {
            let cell = &row.cells[col];
            let blanks = if is_blank(cell) {
                row.cells[col..end]
                    .iter()
                    .take_while(|blank| is_blank(blank) && blank.pen == cell.pen)
                    .count()
            } else {
                0
            };
            if blanks > 0
                && cell.pen == Pen::default()
                && (text.is_empty() || pen != Pen::default() || blanks >= SKIP_GAP)
            {
                write_text(writer, text)?;
                writeln!(writer, "skip {blanks}")?;
                col += blanks;
                continue;
            }
            if cell.pen != pen {
                write_text(writer, text)?;
                write_pen(writer, cell.pen)?;
                pen = cell.pen;
            }
            if blanks > 0 {
                if blanks >= SKIP_GAP {
                    write_text(writer, text)?;
                    writeln!(writer, "spaces {blanks}")?;
                } else {
                    text.extend(std::iter::repeat_n(' ', blanks));
                }
                col += blanks;
            } else {
                if cell.occupancy != Occupancy::WideTail {
                    text.push(cell.ch);
                }
                col += 1;
            }
        }
        write_text(writer, text)?;
        writer.write_all(b"end\n")?;
    }
    Ok(())
}

fn is_default_blank(cell: &CellState) -> bool {
    is_blank(cell) && cell.pen == Pen::default()
}

fn is_blank(cell: &CellState) -> bool {
    cell.ch == ' ' && cell.occupancy == Occupancy::Single
}

fn write_text(writer: &mut impl Write, text: &mut String) -> io::Result<()> {
    if !text.is_empty() {
        writeln!(writer, "text {}", text.len())?;
        writer.write_all(text.as_bytes())?;
        writer.write_all(b"\n")?;
        text.clear();
    }
    Ok(())
}

fn write_pen(writer: &mut impl Write, pen: Pen) -> io::Result<()> {
    let intensity = match pen.intensity {
        Intensity::Normal => "normal",
        Intensity::Bold => "bold",
        Intensity::Faint => "faint",
    };
    write!(writer, "style {intensity} {} ", pen.attrs)?;
    write_color(writer, pen.foreground)?;
    writer.write_all(b" ")?;
    write_color(writer, pen.background)?;
    writer.write_all(b"\n")
}

fn write_color(writer: &mut impl Write, color: Option<Color>) -> io::Result<()> {
    match color {
        None => writer.write_all(b"default"),
        Some(Color::Indexed(index)) => write!(writer, "index:{index}"),
        Some(Color::RGB(rgb)) => write!(writer, "#{:02x}{:02x}{:02x}", rgb.r, rgb.g, rgb.b),
    }
}

pub(crate) fn read_buffers(
    reader: impl BufRead,
    first: &mut BufferState,
    second: &mut BufferState,
    limits: &StateLimits,
) -> io::Result<()> {
    if !first.lines.is_empty() || !second.lines.is_empty() {
        return Err(invalid("compact grid requires empty buffer lines"));
    }
    let mut grid = GridReader {
        reader,
        record: Vec::new(),
        text: Vec::new(),
    };
    let mut header = grid.record()?.split_ascii_whitespace();
    if header.next() != Some("grid") {
        return Err(invalid("missing compact grid header"));
    }
    let first_count = number(header.next())?;
    let second_count = number(header.next())?;
    if header.next().is_some() {
        return Err(invalid("invalid compact grid header"));
    }
    let first_cells = buffer_cells(first, first_count, limits)?;
    let second_cells = buffer_cells(second, second_count, limits)?;
    if !within_limit(first_count, second_count, limits.max_lines)
        || !within_limit(first_cells, second_cells, limits.max_cells)
    {
        return Err(invalid("compact grid exceeds terminal line or cell limits"));
    }
    let first_lines = grid.rows(first_count, first.cols)?;
    let second_lines = grid.rows(second_count, second.cols)?;
    first.lines = first_lines;
    second.lines = second_lines;
    Ok(())
}

fn buffer_cells(buffer: &BufferState, count: usize, limits: &StateLimits) -> io::Result<usize> {
    validate_size(buffer.cols, buffer.rows, limits).map_err(io::Error::other)?;
    validate_scrollback_limit(buffer.scrollback_limit, limits).map_err(io::Error::other)?;
    if count < buffer.rows {
        return Err(invalid("compact grid has fewer lines than rows"));
    }
    count
        .checked_mul(buffer.cols)
        .ok_or_else(|| invalid("compact grid cell count overflow"))
}

fn within_limit(first: usize, second: usize, limit: usize) -> bool {
    first
        .checked_add(second)
        .is_some_and(|total| total <= limit.min(isize::MAX as usize))
}

struct GridReader<R> {
    reader: R,
    record: Vec<u8>,
    text: Vec<u8>,
}

impl<R: BufRead> GridReader<R> {
    fn record(&mut self) -> io::Result<&str> {
        self.record.clear();
        (&mut self.reader)
            .take(MAX_RECORD_BYTES)
            .read_until(b'\n', &mut self.record)?;
        let record = self
            .record
            .strip_suffix(b"\n")
            .ok_or_else(|| invalid("missing or oversized compact grid record"))?;
        str::from_utf8(record).map_err(io::Error::other)
    }

    fn rows(&mut self, count: usize, cols: usize) -> io::Result<VecDeque<LineState>> {
        let mut lines = VecDeque::new();
        let mut pen = Pen::default();
        for _ in 0..count {
            let wrapped = match self.record()? {
                "row" => false,
                "wrapped" => true,
                _ => return Err(invalid("invalid compact grid row")),
            };
            let mut cells = Vec::new();
            cells.try_reserve_exact(cols).map_err(io::Error::other)?;
            loop {
                let record = self.record()?;
                if record == "end" {
                    cells.resize(cols, blank(Pen::default()));
                    break;
                }
                let record = if let Some(style) = record.strip_prefix("style ") {
                    pen = read_pen(style)?;
                    self.record()?
                } else {
                    record
                };
                let (kind, argument) = record
                    .split_once(' ')
                    .ok_or_else(|| invalid("invalid compact grid row record"))?;
                let length: usize = number(Some(argument))?;
                match kind {
                    "skip" | "spaces" => {
                        if length == 0 || length > cols - cells.len() {
                            return Err(invalid("invalid compact grid gap"));
                        }
                        let fill = if kind == "spaces" {
                            pen
                        } else {
                            Pen::default()
                        };
                        cells.resize(cells.len() + length, blank(fill));
                    }
                    "text" => self.append_text(length, cols, &mut cells, pen)?,
                    _ => return Err(invalid("invalid compact grid row record")),
                }
            }
            lines.push_back(LineState { cells, wrapped });
        }
        Ok(lines)
    }

    fn append_text(
        &mut self,
        len: usize,
        cols: usize,
        cells: &mut Vec<CellState>,
        pen: Pen,
    ) -> io::Result<()> {
        if len == 0 || len > (cols - cells.len()).saturating_mul(4) {
            return Err(invalid("invalid compact grid text length"));
        }
        self.text
            .try_reserve(len.saturating_sub(self.text.len()))
            .map_err(io::Error::other)?;
        self.text.resize(len, 0);
        self.reader.read_exact(&mut self.text)?;
        let mut delimiter = [0];
        self.reader.read_exact(&mut delimiter)?;
        if delimiter[0] != b'\n' {
            return Err(invalid("missing compact grid text delimiter"));
        }
        let text = str::from_utf8(&self.text).map_err(io::Error::other)?;
        for ch in text.chars() {
            let wide = ch > '\u{7e}' && ch.width() == Some(2);
            if cols - cells.len() < 1 + usize::from(wide) {
                return Err(invalid("compact grid text exceeds row width"));
            }
            let occupancy = if wide {
                Occupancy::WideHead
            } else {
                Occupancy::Single
            };
            cells.push(CellState { ch, occupancy, pen });
            if wide {
                cells.push(CellState {
                    occupancy: Occupancy::WideTail,
                    ..blank(pen)
                });
            }
        }
        Ok(())
    }
}

fn blank(pen: Pen) -> CellState {
    CellState {
        ch: ' ',
        occupancy: Occupancy::Single,
        pen,
    }
}

fn read_pen(style: &str) -> io::Result<Pen> {
    let mut parts = style.split_ascii_whitespace();
    let intensity = match parts.next() {
        Some("normal") => Intensity::Normal,
        Some("bold") => Intensity::Bold,
        Some("faint") => Intensity::Faint,
        _ => return Err(invalid("invalid compact grid intensity")),
    };
    let pen = Pen {
        intensity,
        attrs: number(parts.next())?,
        foreground: read_color(parts.next())?,
        background: read_color(parts.next())?,
    };
    if parts.next().is_some() {
        return Err(invalid("invalid compact grid style"));
    }
    validate_pen(&pen).map_err(io::Error::other)?;
    Ok(pen)
}

fn read_color(value: Option<&str>) -> io::Result<Option<Color>> {
    match value {
        Some("default") => Ok(None),
        Some(color) if color.starts_with("index:") => {
            number(color.strip_prefix("index:")).map(|index| Some(Color::Indexed(index)))
        }
        Some(color) if color.starts_with('#') && color.len() == 7 => {
            let color = u32::from_str_radix(&color[1..], 16)
                .map_err(|_| invalid("invalid compact grid RGB color"))?;
            let [_, r, g, b] = color.to_be_bytes();
            Ok(Some(Color::rgb(r, g, b)))
        }
        _ => Err(invalid("invalid compact grid color")),
    }
}

fn number<T: FromStr>(value: Option<&str>) -> io::Result<T> {
    value
        .and_then(|value| value.parse().ok())
        .ok_or_else(|| invalid("invalid compact grid record number"))
}

fn invalid(message: &'static str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message)
}
