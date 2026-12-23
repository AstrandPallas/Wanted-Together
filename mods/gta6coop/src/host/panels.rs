//! The mod's panels laid out as things to draw: as plain panels, and as an
//! app on the game's phone.

use crate::raster::{self, Canvas};

pub struct OwnedSpan {
    pub text: String,
    pub chars: usize,
    pub column: u16,
    pub tone: u8,
    pub rgb: [u8; 3],
}

pub struct OwnedRow {
    pub spans: Vec<OwnedSpan>,
    pub band: u8,
    pub rgb: [u8; 3],
    pub value: u16,
}

pub struct OwnedPanel {
    pub columns: u16,
    pub rows: Vec<OwnedRow>,
}

fn rgba(rgb: [u8; 3], a: u8) -> u32 {
    u32::from(rgb[0]) << 24 | u32::from(rgb[1]) << 16 | u32::from(rgb[2]) << 8 | u32::from(a)
}

fn tone_colour(tone: u8, rgb: [u8; 3]) -> u32 {
    match tone {
        1 => 0xFFFF_FFFF,
        2 => 0x9AA0_A6FF,
        3 => 0x8CC8_FFFF,
        4 => 0x7EE0_8AFF,
        5 => 0xF2C1_4EFF,
        6 => 0xF39C_4BFF,
        7 => rgba(rgb, 0xFF),
        _ => 0xE6E6_E6FF,
    }
}

/// Width of one grid column, height of a row and of its text, as fractions
/// of the window.
const COLUMN_W: f32 = 0.0064;
const ROW_H: f32 = 0.027;
const RULE_H: f32 = 0.010;
pub const TEXT_H: f32 = 0.019;

/// Above the first row, and below the last.
const MARGIN_H: f32 = 0.004;

fn row_height(band: u8) -> f32 {
    match band {
        3 => RULE_H,
        4 => ROW_H * 1.8,
        _ => ROW_H,
    }
}

/// The panel's size as fractions of the window.
pub fn panel_size(p: &OwnedPanel) -> (f32, f32) {
    let width = f32::from(p.columns) * COLUMN_W;
    let height: f32 = p.rows.iter().map(|r| row_height(r.band)).sum::<f32>() + 2.0 * MARGIN_H;
    (width, height)
}

/// What a panel draws, its top left at the window's.
pub fn panel_ops(p: &OwnedPanel) -> Vec<Op> {
    const RULE_WIDTH: f32 = 0.0015;
    let (width, height) = panel_size(p);
    let rect = |x: f32, y: f32, w: f32, h: f32, colour: u32| Op::Poly(vec![x, y, x + w, y, x + w, y + h, x, y + h], colour);
    let mut ops = vec![rect(0.0, 0.0, width, height, 0x0E12_17D8)];
    let mut y = MARGIN_H;
    for r in &p.rows {
        let h = row_height(r.band);
        match r.band {
            1 => ops.push(rect(0.0, y, width, h, 0x2B5C_9AF0)),
            2 => ops.push(rect(0.0, y, width, h, 0x3E78_B8C0)),
            3 => ops.push(rect(COLUMN_W, y + h / 2.0, width - 2.0 * COLUMN_W, RULE_WIDTH, 0xFFFF_FF40)),
            5 => {
                let fill = f32::from(r.value) / 65535.0;
                ops.push(rect(COLUMN_W, y + h * 0.35, (width - 2.0 * COLUMN_W) * fill, h * 0.3, rgba(r.rgb, 0xE0)));
            }
            _ => {}
        }
        let size = if r.band == 4 { TEXT_H * 1.8 } else { TEXT_H };
        for s in &r.spans {
            // A span ending at the right edge (a menu value) is drawn
            // right-aligned there.
            let right = s.column > 1 && usize::from(s.column) + s.chars + 1 >= usize::from(p.columns);
            let (x, align) = if right { (width - COLUMN_W, 2) } else { (f32::from(s.column) * COLUMN_W, 0) };
            ops.push(Op::Text(s.text.clone(), x, y + (h - size) / 2.0, size, tone_colour(s.tone, s.rgb), align, 0));
        }
        y += h;
    }
    ops
}

/// `ops` moved by (`dx`, `dy`).
pub fn moved(mut ops: Vec<Op>, dx: f32, dy: f32) -> Vec<Op> {
    for op in &mut ops {
        match op {
            Op::Poly(pts, _) => pts.as_chunks_mut::<2>().0.iter_mut().for_each(|p| *p = [p[0] + dx, p[1] + dy]),
            Op::Line([x1, y1, x2, y2], ..) => (*x1, *y1, *x2, *y2) = (*x1 + dx, *y1 + dy, *x2 + dx, *y2 + dy),
            Op::Text(_, x, y, ..) | Op::Icon([x, y, ..]) => (*x, *y) = (*x + dx, *y + dy),
        }
    }
    ops
}

/// Draws the app's operations into a `w` by `h` picture: the window they
/// were laid out for is the picture.
pub fn draw_picture(ops: &[Op], w: usize, h: usize) -> Vec<u8> {
    let mut c = Canvas::new(w, h, 0x0000_00FF);
    draw_ops(&mut c, ops, w as f32, h as f32);
    c.px
}

/// Draws `ops` on `c`, for a window `fw` by `fh` pixels whose top left is
/// the canvas's.
pub fn draw_ops(c: &mut Canvas, ops: &[Op], fw: f32, fh: f32) {
    let xy = |pts: &[f32]| pts.as_chunks::<2>().0.iter().flat_map(|&[x, y]| [x * fw, y * fh]).collect::<Vec<f32>>();
    for op in ops {
        match op {
            Op::Poly(pts, colour) => c.fill_poly(&xy(pts), *colour),
            Op::Line([x1, y1, x2, y2], width, colour) => c.line([x1 * fw, y1 * fh, x2 * fw, y2 * fh], width * fh, *colour),
            Op::Text(text, x, y, size, colour, align, font) => {
                let f = if *font == 2 { raster::bold() } else { raster::regular() };
                if let Some(f) = f {
                    c.text(f, text, x * fw, y * fh, size * fh, *colour, *align);
                }
            }
            Op::Icon([x, y, iw, ih]) => {
                let (size, rgba) = crate::phone::icon_pixels();
                c.image(rgba, size as usize, size as usize, [x * fw, y * fh, iw * fw, ih * fh]);
            }
        }
    }
}

// ---- The menu as a phone app ------------------------------------------------

/// Colours of the app, after its icon (0xRRGGBBAA).
mod app_colour {
    pub const GLASS: u32 = 0x110D_24FF;
    pub const RULE: u32 = 0xFFFF_FF1C;
    pub const PICK: u32 = 0xD842_9BFF;
    pub const TEXT: u32 = 0xF4F2_FFFF;
    pub const DIM: u32 = 0x8C88_AAFF;
    pub const VALUE: u32 = 0x5FE3_F0FF;
    pub const FIELD: u32 = 0x2A23_50FF;
    pub const TOAST: u32 = 0x2E26_5AF0;
}

/// One thing to draw. Lengths are fractions of the window.
#[derive(Debug, Clone, PartialEq)]
pub enum Op {
    Poly(Vec<f32>, u32),
    /// x1, y1, x2, y2, width (of the window's height), colour.
    Line([f32; 4], f32, u32),
    /// Text, x, y (top), size, colour, align (0 left, 1 centre, 2 right), font.
    Text(String, f32, f32, f32, u32, i32, i32),
    /// The app's icon: x, y, w, h.
    Icon([f32; 4]),
}

/// A rectangle with round corners of `r` (a fraction of the window's
/// height) as a polygon, on a window `aspect` wide to 1 high.
pub fn round_rect(x: f32, y: f32, w: f32, h: f32, r: f32, aspect: f32) -> Vec<f32> {
    let ry = r.min(h / 2.0);
    let rx = (r / aspect).min(w / 2.0);
    let mut pts = Vec::with_capacity(56);
    // Corners clockwise from the top right, 7 points each.
    for (cx, cy, from) in [(x + w - rx, y + ry, -90.0f32), (x + w - rx, y + h - ry, 0.0), (x + rx, y + h - ry, 90.0), (x + rx, y + ry, 180.0)] {
        for i in 0..7 {
            let t = (from + 15.0 * i as f32).to_radians();
            pts.push(cx + rx * t.cos());
            pts.push(cy + ry * t.sin());
        }
    }
    pts
}

/// `text` cut to `chars` characters, with an ellipsis when cut.
fn fit_text(text: &str, chars: usize) -> String {
    if text.chars().count() <= chars {
        return text.to_string();
    }
    let keep = chars.saturating_sub(1);
    format!("{}…", text.chars().take(keep).collect::<String>().trim_end())
}

/// What the app draws for the menu panel `p` on the phone's screen `rect`
/// of a window `aspect` wide to 1 high. The panel's rows come as the menu
/// makes them: a title, items (a label at column 1, a value at the right
/// edge), notes (one span at column 0: "more" lines, the status, the typed
/// text), rules, and the key hints last.
pub fn phone_app_layout(p: &OwnedPanel, rect: [f32; 4], aspect: f32, status: &str, using_pad: bool) -> Vec<Op> {
    use app_colour::*;
    let [x, y, w, h] = rect;
    let aspect = if aspect.is_finite() && aspect > 0.1 { aspect } else { 16.0 / 9.0 };
    // A length of `v` phone heights, across and down.
    let across = |v: f32| v * h / aspect;
    let down = |v: f32| v * h;
    let mut ops = Vec::new();
    let text_of = |s: &OwnedSpan| s.text.clone();
    // Average width of a character `size` high, across.
    let chars_in = |room: f32, size: f32| ((room / (size * 0.52 / aspect)).floor() as usize).max(4);

    let rows = &p.rows;
    let title = rows.iter().find(|r| r.band == 1).and_then(|r| r.spans.first()).map(text_of).unwrap_or_default();
    let hint = rows.last().filter(|r| r.band == 0 && r.spans.len() == 1 && r.spans[0].column == 0).map(|r| text_of(&r.spans[0]));
    let typing = hint.as_deref().is_some_and(|t| t.contains("Esc"));
    let body_end = if hint.is_some() { rows.len() - 1 } else { rows.len() };
    // The rows between the title and the hints, without the rule before the hints.
    let mut body: Vec<&OwnedRow> = rows[..body_end].iter().filter(|r| r.band != 1).collect();
    while body.last().is_some_and(|r| r.band == 3) {
        body.pop();
    }
    // A note after the last rule is the menu's status line: a toast.
    let is_note = |r: &OwnedRow| r.band == 0 && r.spans.len() == 1 && r.spans[0].column == 0;
    let toast = match body.as_slice() {
        [.., rule, last] if rule.band == 3 && is_note(last) && !typing => {
            let t = text_of(&last.spans[0]).trim().to_string();
            body.truncate(body.len() - 2);
            Some(t)
        }
        _ => None,
    };

    // The glass.
    let r = 0.045;
    ops.push(Op::Poly(round_rect(x, y, w, h, down(r), aspect), GLASS));
    let pad = across(0.05);
    // Status bar.
    let bar = down(0.05);
    ops.push(Op::Text(fit_text(status, chars_in(w - 2.0 * pad, down(0.019))), x + pad, y + down(0.017), down(0.019), DIM, 0, 3));
    // Header: the icon, the app's name, the page.
    let head_top = y + bar;
    let icon = down(0.072);
    ops.push(Op::Icon([x + pad, head_top + down(0.012), across(0.072), icon]));
    let name_x = x + pad + across(0.072) + across(0.03);
    ops.push(Op::Text("Co-op".into(), name_x, head_top + down(0.008), down(0.040), TEXT, 0, 2));
    let page = title.rsplit(" > ").next().unwrap_or("").trim();
    let page = if title.contains(" > ") { page } else { "Home" };
    ops.push(Op::Text(fit_text(page, chars_in(x + w - pad - name_x, down(0.024))), name_x, head_top + down(0.054), down(0.024), DIM, 0, 3));
    let head_end = head_top + down(0.10);
    ops.push(Op::Line([x + pad, head_end, x + w - pad, head_end], 0.0012, RULE));

    // Footer and toast.
    let foot = down(0.055);
    let foot_top = y + h - foot;
    ops.push(Op::Line([x + pad, foot_top, x + w - pad, foot_top], 0.0012, RULE));
    // Typing is the keyboard's alone; the rest goes by what was used last.
    let keys = match (typing, using_pad) {
        (true, _) => "Enter OK    Esc Cancel    Bksp Delete",
        (false, true) => "A Select    B Back    D-pad Change",
        (false, false) => "Enter Select    Bksp Back    Left/Right Change",
    };
    ops.push(Op::Text(fit_text(keys, chars_in(w - 2.0 * pad, down(0.019))), x + w / 2.0, foot_top + down(0.018), down(0.019), DIM, 1, 3));
    let mut list_bottom = foot_top - down(0.01);
    if let Some(t) = &toast {
        let th = down(0.05);
        let ty = list_bottom - th;
        ops.push(Op::Poly(round_rect(x + pad, ty, w - 2.0 * pad, th, down(0.02), aspect), TOAST));
        ops.push(Op::Text(fit_text(t, chars_in(w - 4.0 * pad, down(0.021))), x + w / 2.0, ty + down(0.014), down(0.021), TEXT, 1, 0));
        list_bottom = ty - down(0.01);
    }

    // The list, made smaller if it would not fit.
    let tall = |r: &OwnedRow| match r.band {
        3 => 0.018,
        4 => 0.08,
        5 => 0.04,
        _ if is_note(r) && typing => 0.075,
        _ if is_note(r) => 0.038,
        _ => 0.064,
    };
    let list_top = head_end + down(0.012);
    let need: f32 = body.iter().map(|r| down(tall(r))).sum();
    let room = (list_bottom - list_top).max(0.0);
    let k = if need > room && need > 0.0 { (room / need).max(0.5) } else { 1.0 };
    let mut at = list_top;
    let mut last_item = false;
    for row in body {
        let rh = down(tall(row)) * k;
        if at + rh > list_bottom + 0.0005 {
            break;
        }
        let selected = row.band == 2;
        match row.band {
            3 => {
                ops.push(Op::Line([x + pad, at + rh / 2.0, x + w - pad, at + rh / 2.0], 0.0015, RULE));
                last_item = false;
            }
            5 => {
                let fill = f32::from(row.value) / 65535.0;
                ops.push(Op::Poly(round_rect(x + pad, at + rh * 0.35, w - 2.0 * pad, rh * 0.3, rh * 0.15, aspect), FIELD));
                if fill > 0.0 {
                    ops.push(Op::Poly(round_rect(x + pad, at + rh * 0.35, (w - 2.0 * pad) * fill, rh * 0.3, rh * 0.15, aspect), rgba(row.rgb, 0xFF)));
                }
            }
            _ if is_note(row) && typing => {
                ops.push(Op::Poly(round_rect(x + pad, at + rh * 0.12, w - 2.0 * pad, rh * 0.76, down(0.02), aspect), FIELD));
                let size = down(0.028) * k;
                let t = text_of(&row.spans[0]).trim().to_string();
                ops.push(Op::Text(fit_text(&t, chars_in(w - 4.0 * pad, size)), x + 2.0 * pad, at + (rh - size) / 2.0, size, TEXT, 0, 0));
            }
            _ if is_note(row) => {
                let size = down(0.019) * k;
                let t = text_of(&row.spans[0]).trim().to_string();
                // The menu's "^ 3 more" and "v 3 more".
                let t = match t.split_once(' ') {
                    Some(("^", n)) => format!("{} above", n.trim()),
                    Some(("v", n)) => format!("{} below", n.trim()),
                    _ => t,
                };
                ops.push(Op::Text(fit_text(&t, chars_in(w - 2.0 * pad, size)), x + w / 2.0, at + (rh - size) / 2.0, size, DIM, 1, 3));
                last_item = false;
            }
            _ => {
                if last_item && !selected {
                    ops.push(Op::Line([x + pad, at, x + w - pad, at], 0.0010, RULE));
                }
                if selected {
                    ops.push(Op::Poly(round_rect(x + across(0.025), at + rh * 0.08, w - 2.0 * across(0.025), rh * 0.84, down(0.022), aspect), PICK));
                }
                let size = if row.band == 4 { down(0.036) } else { down(0.026) } * k;
                let ty = at + (rh - size) / 2.0;
                let mut label = String::new();
                let mut value = None;
                for s in &row.spans {
                    let right = s.column > 1 && usize::from(s.column) + s.chars + 1 >= usize::from(p.columns);
                    if right {
                        value = Some((text_of(s), s.tone, s.rgb));
                    } else {
                        label.push_str(text_of(s).trim());
                    }
                }
                let room = w - 2.0 * pad;
                let value_chars = value.as_ref().map_or(0, |(v, _, _)| v.chars().count().min(14));
                let label_chars = chars_in(room, size).saturating_sub(value_chars + 2).max(6);
                let label_colour = if selected { TEXT } else if row.spans.first().is_some_and(|s| s.tone == 2) { DIM } else { TEXT };
                ops.push(Op::Text(fit_text(&label, label_chars), x + pad, ty, size, label_colour, 0, 0));
                if let Some((v, tone, rgb)) = value {
                    let colour = if selected { TEXT } else if tone == 3 || tone == 0 { VALUE } else { tone_colour(tone, rgb) };
                    ops.push(Op::Text(fit_text(&v, 14), x + w - pad, ty, size, colour, 2, 0));
                }
                last_item = !selected;
            }
        }
        at += rh;
    }
    ops
}

/// RGBA bytes to premultiplied 0xAARRGGBB words.
pub fn premultiplied_bgra(rgba: &[u8]) -> Vec<u32> {
    rgba.as_chunks::<4>()
        .0
        .iter()
        .map(|c| {
            let a = u32::from(c[3]);
            let pm = |v: u8| (u32::from(v) * a + 127) / 255;
            a << 24 | pm(c[0]) << 16 | pm(c[1]) << 8 | pm(c[2])
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_panel_stays_inside_its_own_size() {
        let p = settings_page();
        let (w, h) = panel_size(&p);
        for op in panel_ops(&p) {
            match op {
                Op::Poly(pts, _) => assert!(pts.chunks(2).all(|c| (-1e-5..=w + 1e-5).contains(&c[0]) && (-1e-5..=h + 1e-5).contains(&c[1]))),
                Op::Text(_, x, y, size, ..) => assert!((0.0..=w).contains(&x) && y >= 0.0 && y + size <= h),
                _ => {}
            }
        }
        // GTA6COOP_PANEL=path writes it as raw RGBA, its size on the output.
        if let Ok(path) = std::env::var("GTA6COOP_PANEL") {
            let (fw, fh) = (1920.0, 1080.0);
            let mut c = Canvas::clear((w * fw).ceil() as usize, (h * fh).ceil() as usize);
            draw_ops(&mut c, &panel_ops(&p), fw, fh);
            println!("{}x{}", c.w, c.h);
            std::fs::write(path, &c.px).unwrap();
        }
    }

    #[test]
    fn drawings_move_whole() {
        let ops = vec![Op::Poly(vec![0.1, 0.2, 0.3, 0.4], 1), Op::Line([0.1, 0.2, 0.3, 0.4], 0.5, 1), Op::Icon([0.1, 0.2, 0.3, 0.4])];
        let got = moved(ops, 1.0, 2.0);
        assert_eq!(got, vec![Op::Poly(vec![1.1, 2.2, 1.3, 2.4], 1), Op::Line([1.1, 2.2, 1.3, 2.4], 0.5, 1), Op::Icon([1.1, 2.2, 0.3, 0.4])]);
    }

    /// A Settings page as the menu sends it: 46 columns.
    fn settings_page() -> OwnedPanel {
        let span = |column: u16, text: &str, tone: u8| OwnedSpan { text: text.to_string(), chars: text.chars().count(), column, tone, rgb: [0; 3] };
        let row = |band: u8, spans: Vec<OwnedSpan>| OwnedRow { spans, band, rgb: [0; 3], value: 0 };
        let item = |label: &str, value: &str, selected: bool| {
            let mut spans = vec![span(1, label, if selected { 1 } else { 0 })];
            if !value.is_empty() {
                spans.push(span(46 - value.chars().count() as u16 - 1, value, 3));
            }
            row(if selected { 2 } else { 0 }, spans)
        };
        OwnedPanel {
            columns: 46,
            rows: vec![
                row(1, vec![span(0, "Wanted Together > Settings", 1)]),
                item("Your name", "Player", false),
                item("Host on UDP port", "30140", true),
                item("Go down at health (0: at 1)", "0", false),
                item("Bleed out after (s)", "45", false),
                item("Watch partner while down", "On", false),
                item("Offer to jump to host after cutscenes", "On", false),
                item("Co-op app on the phone (VISE)", "On", false),
                item("Phone app screen position", ">", false),
                row(0, vec![span(0, "  v 4 more", 2)]),
                row(3, vec![]),
                row(0, vec![span(0, " the Co-op app is drawn at 0.670,0.445,0.130,0.485", 4)]),
                row(3, vec![]),
                row(0, vec![span(0, " Enter ok  Bksp back  </> change", 2)]),
            ],
        }
    }

    #[test]
    fn the_phone_app_stays_on_the_glass_and_reads_like_one() {
        let rect = [0.670, 0.445, 0.130, 0.485];
        let ops = phone_app_layout(&settings_page(), rect, 3440.0 / 1440.0, "Not in a session", false);
        let inside = |x: f32, y: f32| x >= rect[0] - 1e-4 && x <= rect[0] + rect[2] + 1e-4 && y >= rect[1] - 1e-4 && y <= rect[1] + rect[3] + 1e-4;
        for op in &ops {
            match op {
                Op::Poly(p, _) => assert!(p.chunks(2).all(|c| inside(c[0], c[1])), "{op:?}"),
                Op::Line([x1, y1, x2, y2], ..) => assert!(inside(*x1, *y1) && inside(*x2, *y2), "{op:?}"),
                Op::Text(_, x, y, size, ..) => assert!(inside(*x, *y) && inside(*x, y + size), "{op:?}"),
                Op::Icon([x, y, w, h]) => assert!(inside(*x, *y) && inside(x + w, y + h)),
            }
        }
        let texts: Vec<&str> = ops.iter().filter_map(|o| if let Op::Text(t, ..) = o { Some(t.as_str()) } else { None }).collect();
        assert!(texts.contains(&"Settings"), "the page is named: {texts:?}");
        assert!(texts.contains(&"Co-op"));
        assert!(texts.iter().any(|t| t.starts_with("Enter Select")), "phone hints, not the menu's: {texts:?}");
        assert!(!texts.iter().any(|t| t.contains("</>")));
        assert!(texts.iter().any(|t| t.starts_with("the Co-op app is drawn")), "the status as a toast");
        assert_eq!(ops.iter().filter(|o| matches!(o, Op::Poly(_, c) if *c == app_colour::PICK)).count(), 1, "one highlighted row");
        assert!(ops.iter().any(|o| matches!(o, Op::Icon(_))));
        // The icon is square on the screen.
        let Some(Op::Icon([_, _, w, h])) = ops.iter().find(|o| matches!(o, Op::Icon(_))) else { unreachable!() };
        assert!((w * 3440.0 - h * 1440.0).abs() < 0.5);
        // GTA6COOP_DUMP=path writes the drawing for tools/preview_phone_app.py.
        if let Ok(path) = std::env::var("GTA6COOP_DUMP") {
            let lines: Vec<String> = ops.iter().map(|o| format!("{o:?}")).collect();
            std::fs::write(path, lines.join("\n")).unwrap();
        }
    }

    #[test]
    fn the_phone_picture_is_the_app_drawn_on_its_glass() {
        let ops = phone_app_layout(&settings_page(), [0.0, 0.0, 1.0, 1.0], 576.0 / 1024.0, "Not in a session", false);
        let px = draw_picture(&ops, 576, 1024);
        assert_eq!(px.len(), 576 * 1024 * 4);
        let at = |x: usize, y: usize| [px[(y * 576 + x) * 4], px[(y * 576 + x) * 4 + 1], px[(y * 576 + x) * 4 + 2]];
        // Round corners leave the corner black; the glass is the app's colour.
        assert_eq!(at(0, 0), [0, 0, 0]);
        let glass = app_colour::GLASS.to_be_bytes();
        assert_eq!(at(288, 1000), [glass[0], glass[1], glass[2]]);
        // The highlighted row is drawn somewhere down the left edge.
        let pick = app_colour::PICK.to_be_bytes();
        assert!((0..1024).any(|y| at(30, y) == [pick[0], pick[1], pick[2]]));
        // GTA6COOP_PICTURE=path writes the picture as raw RGBA, 576x1024.
        if let Ok(path) = std::env::var("GTA6COOP_PICTURE") {
            std::fs::write(path, &px).unwrap();
        }
    }

    #[test]
    fn with_a_pad_the_app_shows_its_buttons() {
        let ops = phone_app_layout(&settings_page(), [0.670, 0.445, 0.130, 0.485], 16.0 / 9.0, "", true);
        assert!(ops.iter().any(|o| matches!(o, Op::Text(t, ..) if t.starts_with("A Select"))));
    }

    #[test]
    fn long_words_are_cut_with_an_ellipsis() {
        assert_eq!(fit_text("Offer to jump to host after cutscenes", 12), "Offer to ju…");
        assert_eq!(fit_text("On", 12), "On");
    }

    #[test]
    fn colours_premultiply_into_bgra_words() {
        assert_eq!(premultiplied_bgra(&[255, 128, 0, 255, 255, 255, 255, 0, 200, 100, 50, 128]), vec![0xFFFF_8000, 0, 0x8064_3219]);
    }

    #[test]
    fn colours_are_rgba() {
        assert_eq!(rgba([0x12, 0x34, 0x56], 0x78), 0x1234_5678);
        assert_eq!(tone_colour(7, [1, 2, 3]), 0x0102_03FF);
    }

}
