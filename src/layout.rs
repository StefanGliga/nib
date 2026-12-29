//! Screen geometry, shared by rendering and mouse hit-testing so the two can
//! never disagree about where something is.

use ratatui::layout::Rect;

/// Rows of the shortcut bar at the bottom, nano style.
pub const BAR_ROWS: u16 = 2;

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub struct Screen {
    pub tabs: Rect,
    pub gutter: Rect,
    pub text: Rect,
    pub scrollbar: Rect,
    pub status: Rect,
    pub panel: Rect,
    pub bar: Rect,
}

impl Screen {
    /// The rows between the tab bar and the status line.
    pub fn body(&self) -> Rect {
        Rect { x: self.gutter.x, width: self.gutter.width + self.text.width + self.scrollbar.width, ..self.text }
    }
}

/// Width of the line-number gutter: the number with a blank on each side,
/// or a single blank margin without numbers.
pub fn gutter_width(line_numbers: bool, len_lines: usize) -> u16 {
    if line_numbers { len_lines.max(1).ilog10() as u16 + 3 } else { 1 }
}

/// Splits the terminal. On tiny terminals the shortcut bar goes first, then
/// the panel, so that text stays visible as long as possible.
pub fn screen(area: Rect, panel_rows: u16, gutter: u16) -> Screen {
    let mut remaining = area.height.saturating_sub(2); // tab bar and status line
    let bar_rows = if remaining >= BAR_ROWS + 3 { BAR_ROWS } else { 0 };
    remaining -= bar_rows;
    let panel_rows = if remaining > panel_rows { panel_rows } else { 0 };
    remaining -= panel_rows;
    let row = |y: u16, h: u16| Rect { x: area.x, y, width: area.width, height: h };
    let tabs = row(area.y, area.height.min(1));
    let body = row(area.y + 1, remaining);
    let status = row(body.bottom(), 1.min(area.height.saturating_sub(1)));
    let panel = row(status.bottom(), panel_rows);
    let bar = row(panel.bottom(), bar_rows);
    let gutter = gutter.min(body.width);
    let scroll_w = u16::from(body.width > gutter + 1);
    Screen {
        tabs,
        gutter: Rect { width: gutter, ..body },
        text: Rect { x: body.x + gutter, width: body.width - gutter - scroll_w, ..body },
        scrollbar: Rect { x: body.right() - scroll_w, width: scroll_w, ..body },
        status,
        panel,
        bar,
    }
}

/// Cells of the shortcut bar, filled column by column so related pairs
/// (Save above Open, Copy above Paste...) stack. Each column is as wide as
/// its widest item; columns are added while they fit, and the leftover space
/// is spread evenly between them. Items that do not fit are not shown.
pub fn bar_cells(bar: Rect, item_widths: &[u16]) -> Vec<Rect> {
    if bar.height == 0 {
        return Vec::new();
    }
    let rows = bar.height as usize;
    let mut columns: Vec<u16> = Vec::new();
    let mut used = 0u16;
    for chunk in item_widths.chunks(rows) {
        let w = chunk.iter().copied().max().unwrap_or(0);
        if used + w > bar.width {
            break;
        }
        used += w;
        columns.push(w);
    }
    let n = columns.len() as u16;
    let spare = bar.width - used;
    let mut x = bar.x;
    let mut cells = Vec::new();
    for (c, &w) in columns.iter().enumerate() {
        // Spread the spare columns, giving the remainder to the first ones.
        let extra = spare / n.max(1) + u16::from((c as u16) < spare % n.max(1));
        let width = w + extra;
        for r in 0..rows {
            if c * rows + r < item_widths.len() {
                cells.push(Rect { x, y: bar.y + r as u16, width, height: 1 });
            }
        }
        x += width;
    }
    cells
}

/// A tab's position: the label, then a close button.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub struct TabSpan {
    pub index: usize,
    pub x: u16,
    pub label_width: u16,
    pub close_x: u16,
}

pub const TAB_CLOSE_WIDTH: u16 = 2;

/// Lays tabs out left to right, scrolled just enough that the active tab is
/// fully visible.
pub fn tab_spans(area: Rect, label_widths: &[u16], active: usize) -> Vec<TabSpan> {
    let full = |w: u16| w + TAB_CLOSE_WIDTH;
    let end_of_active: u16 = label_widths.iter().take(active + 1).map(|&w| full(w)).sum();
    let mut skip_width = end_of_active.saturating_sub(area.width);
    let mut first = 0;
    while skip_width > 0 && first < active {
        skip_width = skip_width.saturating_sub(full(label_widths[first]));
        first += 1;
    }
    let mut x = area.x;
    let mut spans = Vec::new();
    for (index, &w) in label_widths.iter().enumerate().skip(first) {
        if x + full(w) > area.right() {
            break;
        }
        spans.push(TabSpan { index, x, label_width: w, close_x: x + w });
        x += full(w);
    }
    spans
}

/// The command palette: a box near the top of the text area.
pub fn palette(text_area: Rect, items: usize) -> Rect {
    let width = text_area.width.saturating_sub(4).min(72);
    let height = (items as u16 + 3).min(text_area.height.saturating_sub(1)).max(3.min(text_area.height));
    Rect { x: text_area.x + (text_area.width - width) / 2, y: text_area.y, width, height }
}

/// The help screen: the editor body, inset a little and centred.
pub fn help(body: Rect) -> Rect {
    let width = body.width.saturating_sub(4).min(100);
    Rect { x: body.x + (body.width - width) / 2, width, ..body }
}

pub fn contains(r: Rect, col: u16, row: u16) -> bool {
    col >= r.x && col < r.right() && row >= r.y && row < r.bottom()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn area(w: u16, h: u16) -> Rect {
        Rect { x: 0, y: 0, width: w, height: h }
    }

    #[test]
    fn regions_tile_the_screen_without_overlap() {
        for (w, h, panel) in [(80, 24, 0), (80, 24, 2), (20, 6, 1), (10, 3, 1), (200, 60, 1)] {
            let s = screen(area(w, h), panel, 5);
            let rows = s.tabs.height + s.text.height + s.status.height + s.panel.height + s.bar.height;
            assert_eq!(rows, h, "{w}x{h}");
            assert_eq!(s.gutter.width + s.text.width + s.scrollbar.width, w.max(s.gutter.width), "{w}x{h}");
            assert_eq!(s.status.y, s.text.bottom());
        }
    }

    #[test]
    fn tiny_terminals_drop_the_bar_before_the_text() {
        let s = screen(area(40, 6), 1, 3);
        assert_eq!(s.bar.height, 0);
        assert!(s.text.height >= 2);
    }

    #[test]
    fn gutter_fits_the_largest_line_number() {
        assert_eq!(gutter_width(true, 9), 3);
        assert_eq!(gutter_width(true, 10), 4);
        assert_eq!(gutter_width(true, 12_345), 7);
        assert_eq!(gutter_width(false, 12_345), 1);
    }

    #[test]
    fn bar_cells_stack_pairs_and_never_exceed_the_bar() {
        let bar = Rect { x: 0, y: 22, width: 80, height: 2 };
        let widths = [12, 14, 9, 16, 10, 10, 11, 12];
        let cells = bar_cells(bar, &widths);
        assert_eq!(cells.len(), widths.len());
        assert_eq!(cells[0].x, cells[1].x, "first pair shares a column");
        assert_eq!(cells[1].y, 23);
        assert!(cells.iter().zip(widths).all(|(c, w)| c.width >= w && c.right() <= 80), "every item fits its cell");
        assert_eq!(cells.last().unwrap().right(), 80, "spare space is used up");
        assert_eq!(bar_cells(Rect { width: 33, ..bar }, &widths).len(), 4, "narrow bars show fewer items");
    }

    #[test]
    fn the_active_tab_is_always_fully_visible() {
        let widths = [10, 10, 10, 10, 10];
        for active in 0..widths.len() {
            let spans = tab_spans(area(30, 1), &widths, active);
            let s = spans.iter().find(|s| s.index == active).expect("active tab shown");
            assert!(s.close_x + TAB_CLOSE_WIDTH <= 30);
        }
    }
}
