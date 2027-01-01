//! Rasterize on first use. Only coverage masks enter the atlas, so text of
//! any color can reuse a glyph. A full page is recycled after submission.
use ab_glyph::{Font, FontArc, GlyphId, PxScale, ScaleFont, point};
use std::{collections::HashMap, sync::LazyLock};

const EDGE: u32 = 2048;

static TEXT: LazyLock<FontArc> = LazyLock::new(|| {
  FontArc::try_from_slice(epaint_default_fonts::HACK_REGULAR).expect("embedded Hack font")
});
static EMOJI: LazyLock<FontArc> = LazyLock::new(|| {
  FontArc::try_from_slice(epaint_default_fonts::NOTO_EMOJI_REGULAR).expect("embedded Noto Emoji")
});

// Avoid loading a large collection on phones displaying only ASCII. The
// system fallback is shared across all surfaces and uses face zero.
static CJK: LazyLock<Option<FontArc>> = LazyLock::new(|| {
  let candidates = [
    "/system/fonts/NotoSansCJK-Regular.ttc",
    "/system/fonts/NotoSansSC-Regular.otf",
    "/System/Library/Fonts/PingFang.ttc",
    "/System/Library/Fonts/LanguageSupport/PingFang.ttc",
    "/usr/share/fonts/opentype/noto/NotoSansCJK-Regular.ttc",
    "/usr/share/fonts/adobe-source-han-sans/SourceHanSansCN-Regular.otf",
    "C:\\Windows\\Fonts\\msyh.ttc",
  ];
  for path in candidates {
    if std::fs::metadata(path).is_ok_and(|m| m.is_file() && m.len() <= 64 * 1024 * 1024)
      && let Ok(bytes) = std::fs::read(path)
      && let Ok(font) = FontArc::try_from_vec(bytes)
    {
      return Some(font);
    }
  }
  None
});

fn font_for(ch: char) -> (&'static FontArc, GlyphId) {
  let lookup = |font: &'static FontArc| {
    let id = font.glyph_id(ch);
    (id != GlyphId(0)).then_some((font, id))
  };
  lookup(&TEXT)
    .or_else(|| lookup(&EMOJI))
    .or_else(|| CJK.as_ref().and_then(lookup))
    .unwrap_or_else(|| (&TEXT, TEXT.glyph_id('�')))
}

#[derive(Clone, Copy)]
pub struct Glyph {
  pub uv: [f32; 4],
  pub offset: [f32; 2],
}

pub struct Atlas {
  pub texture: wgpu::Texture,
  entries: HashMap<(char, u8, bool), Option<Glyph>>,
  height: u32,
  x: u32,
  y: u32,
  line: u32,
  full: bool,
}

impl Atlas {
  pub fn new(device: &wgpu::Device) -> Self {
    let texture = device.create_texture(&wgpu::TextureDescriptor {
      label: Some("terminal glyph coverage"),
      size: wgpu::Extent3d {
        width: EDGE,
        height: EDGE,
        depth_or_array_layers: 1,
      },
      mip_level_count: 1,
      sample_count: 1,
      dimension: wgpu::TextureDimension::D2,
      format: wgpu::TextureFormat::R8Unorm,
      usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
      view_formats: &[],
    });
    Self {
      texture,
      entries: HashMap::new(),
      height: 0,
      x: 0,
      y: 0,
      line: 0,
      full: false,
    }
  }

  pub fn begin(&mut self, cell_height: u32) {
    if self.height != cell_height || self.full {
      self.height = cell_height;
      self.x = 0;
      self.y = 0;
      self.line = 0;
      self.full = false;
      self.entries.clear();
    }
  }

  pub fn full(&self) -> bool {
    self.full
  }

  pub fn glyph(&mut self, queue: &wgpu::Queue, ch: char, cells: u8, bold: bool) -> Option<Glyph> {
    let key = (ch, cells, bold);
    if let Some(&glyph) = self.entries.get(&key) {
      return glyph;
    }
    let glyph = self.upload(queue, ch, cells, bold);
    self.entries.insert(key, glyph);
    glyph
  }

  fn upload(&mut self, queue: &wgpu::Queue, ch: char, cells: u8, bold: bool) -> Option<Glyph> {
    if self.full {
      return None;
    }
    let (font, id) = font_for(ch);
    let height = self.height as f32;
    let width = height * 0.5 * f32::from(cells);
    let scale = font.as_scaled(height * 0.94);
    let factor = (width / scale.h_advance(id).max(1.)).min(1.);
    let scale = font.as_scaled(PxScale {
      x: height * 0.94 * factor,
      y: height * 0.94,
    });
    let glyph = id.with_scale_and_position(
      scale.scale(),
      point(
        ((width - scale.h_advance(id)) / 2.).round(),
        (scale.ascent() + height * 0.03).round(),
      ),
    );
    let glyph = font.outline_glyph(glyph)?;
    let bounds = glyph.px_bounds();
    let w = bounds.width() as u32 + u32::from(bold);
    let h = bounds.height() as u32;
    if w == 0 || h == 0 || w > EDGE || h > EDGE {
      return None;
    }
    if self.x + w > EDGE {
      self.y += self.line;
      self.x = 0;
      self.line = 0;
    }
    if self.y + h > EDGE {
      self.full = true;
      return None;
    }
    let mut pixels = vec![0; (w * h) as usize];
    glyph.draw(|x, y, a| {
      let i = (y * w + x) as usize;
      let alpha = (a * 255.).round() as u8;
      pixels[i] = pixels[i].max(alpha);
      if bold {
        pixels[i + 1] = alpha;
      }
    });
    queue.write_texture(
      wgpu::TexelCopyTextureInfo {
        texture: &self.texture,
        mip_level: 0,
        origin: wgpu::Origin3d {
          x: self.x,
          y: self.y,
          z: 0,
        },
        aspect: wgpu::TextureAspect::All,
      },
      &pixels,
      wgpu::TexelCopyBufferLayout {
        offset: 0,
        bytes_per_row: Some(w),
        rows_per_image: None,
      },
      wgpu::Extent3d {
        width: w,
        height: h,
        depth_or_array_layers: 1,
      },
    );
    let glyph = Glyph {
      uv: [self.x as f32, self.y as f32, w as f32, h as f32],
      offset: [bounds.min.x, bounds.min.y],
    };
    self.x += w;
    self.line = self.line.max(h);
    Some(glyph)
  }
}
