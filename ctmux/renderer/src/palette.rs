use avt::{Color, Pen};

pub type Rgb = [u8; 3];
pub const BACKGROUND: Rgb = [15, 18, 24];
pub const FOREGROUND: Rgb = [225, 231, 239];
pub const CURSOR: Rgb = [115, 229, 192];
const SELECTION: Rgb = [48, 78, 106];

const ANSI: [Rgb; 16] = [
  [24, 28, 36],
  [245, 111, 117],
  [139, 213, 147],
  [239, 198, 111],
  [113, 167, 250],
  [200, 150, 242],
  [94, 208, 210],
  [211, 218, 227],
  [102, 115, 136],
  [255, 149, 151],
  [166, 238, 176],
  [255, 221, 150],
  [157, 196, 255],
  [224, 186, 255],
  [140, 232, 231],
  [255, 255, 255],
];

fn rgb(color: Color) -> Rgb {
  match color {
    Color::RGB(c) => [c.r, c.g, c.b],
    Color::Indexed(n @ 0..=15) => ANSI[usize::from(n)],
    Color::Indexed(n @ 16..=231) => {
      let idx = n - 16;
      [idx / 36, idx / 6 % 6, idx % 6].map(|v| if v == 0 { 0 } else { 55 + 40 * v })
    }
    Color::Indexed(n) => [8 + (n - 232) * 10; 3],
  }
}

pub fn colors(pen: Pen, selected: bool) -> (Rgb, Rgb) {
  let mut fg = pen.foreground().map_or(FOREGROUND, rgb);
  let mut bg = pen.background().map_or(BACKGROUND, rgb);
  if pen.is_inverse() {
    std::mem::swap(&mut fg, &mut bg);
  }
  if selected {
    return (FOREGROUND, SELECTION);
  }
  if pen.is_faint() {
    for (channel, base) in fg.iter_mut().zip(bg) {
      *channel = u8::midpoint(*channel, base);
    }
  }
  (fg, bg)
}

#[test]
fn palette_boundaries_and_reverse_video() {
  assert_eq!(rgb(Color::Indexed(16)), [0; 3]);
  assert_eq!(rgb(Color::Indexed(231)), [255; 3]);
  assert_eq!(rgb(Color::Indexed(232)), [8; 3]);
  assert_eq!(rgb(Color::Indexed(255)), [238; 3]);
  let mut pen = Pen::default();
  pen.set_inverse();
  assert_eq!(colors(pen, false), (BACKGROUND, FOREGROUND));
}
