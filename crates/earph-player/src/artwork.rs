// ABOUTME: Rasterises the artwork slot's flat compositions: the mock album and the no-artwork fallback.
// ABOUTME: Produces device-pixel images so gpui can round their corners like real cover art.

/// Which composition fills the artwork slot.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Composition {
    /// The mock's blue album cover.
    Album,
    /// No artwork: a yellow ground with two circles.
    Fallback,
    /// The collapsed bar's 28px version of the album.
    AlbumSmall,
    /// The collapsed bar's 28px version of the fallback.
    FallbackSmall,
}

struct Circle {
    /// Centre and radius in logical pixels.
    cx: f32,
    cy: f32,
    r: f32,
    rgb: u32,
}

impl Composition {
    /// Edge length of the slot in logical pixels.
    pub fn size(self) -> f32 {
        match self {
            Composition::Album | Composition::Fallback => 56.0,
            Composition::AlbumSmall | Composition::FallbackSmall => 28.0,
        }
    }

    fn parts(self) -> (u32, Vec<Circle>) {
        let small = |rgb| Circle {
            cx: 28.0 + 6.0 - 10.0,
            cy: -5.0 + 10.0,
            r: 10.0,
            rgb,
        };
        match self {
            Composition::Album => (
                0x22406B,
                vec![Circle {
                    cx: 56.0 + 10.0 - 19.0,
                    cy: -8.0 + 19.0,
                    r: 19.0,
                    rgb: 0x6D8FBF,
                }],
            ),
            Composition::Fallback => (
                0xFFD166,
                vec![
                    Circle {
                        cx: -16.0 + 26.0,
                        cy: 56.0 + 18.0 - 26.0,
                        r: 26.0,
                        rgb: 0xFF7A59,
                    },
                    Circle {
                        cx: 56.0 - 6.0 - 8.0,
                        cy: 6.0 + 8.0,
                        r: 8.0,
                        rgb: 0x6CC5FF,
                    },
                ],
            ),
            Composition::AlbumSmall => (0x22406B, vec![small(0x6D8FBF)]),
            Composition::FallbackSmall => (0xFFD166, vec![small(0xFF7A59)]),
        }
    }

    /// Renders opaque RGBA pixels at `scale` device pixels per logical pixel.
    /// Returns the edge length in device pixels and the pixel data.
    pub fn render(self, scale: f32) -> (u32, Vec<u8>) {
        let (ground, circles) = self.parts();
        let edge = (self.size() * scale).round().max(1.0) as u32;
        let mut pixels = Vec::with_capacity((edge * edge * 4) as usize);
        for y in 0..edge {
            for x in 0..edge {
                let mut color = channels(ground);
                // Sample at the pixel centre, in logical coordinates.
                let (px, py) = ((x as f32 + 0.5) / scale, (y as f32 + 0.5) / scale);
                for circle in &circles {
                    let distance = ((px - circle.cx).powi(2) + (py - circle.cy).powi(2)).sqrt();
                    let coverage = ((circle.r - distance) * scale + 0.5).clamp(0.0, 1.0);
                    let over = channels(circle.rgb);
                    for channel in 0..3 {
                        color[channel] += (over[channel] - color[channel]) * coverage;
                    }
                }
                pixels.extend(color.map(|value| value.round() as u8));
                pixels.push(255);
            }
        }
        (edge, pixels)
    }
}

fn channels(rgb: u32) -> [f32; 3] {
    [
        (rgb >> 16 & 0xFF) as f32,
        (rgb >> 8 & 0xFF) as f32,
        (rgb & 0xFF) as f32,
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pixel(composition: Composition, scale: f32, x: u32, y: u32) -> [u8; 4] {
        let (edge, pixels) = composition.render(scale);
        let at = ((y * edge + x) * 4) as usize;
        pixels[at..at + 4].try_into().unwrap()
    }

    #[test]
    fn the_album_has_its_circle_hanging_off_the_top_right() {
        assert_eq!(Composition::Album.render(1.0).0, 56);
        assert_eq!(
            pixel(Composition::Album, 1.0, 2, 50),
            [0x22, 0x40, 0x6B, 255]
        );
        assert_eq!(
            pixel(Composition::Album, 1.0, 50, 5),
            [0x6D, 0x8F, 0xBF, 255]
        );
    }

    #[test]
    fn the_fallback_has_both_circles_on_the_yellow_ground() {
        assert_eq!(
            pixel(Composition::Fallback, 1.0, 28, 4),
            [0xFF, 0xD1, 0x66, 255]
        );
        assert_eq!(
            pixel(Composition::Fallback, 1.0, 5, 50),
            [0xFF, 0x7A, 0x59, 255]
        );
        assert_eq!(
            pixel(Composition::Fallback, 1.0, 42, 14),
            [0x6C, 0xC5, 0xFF, 255]
        );
    }

    #[test]
    fn rendering_follows_the_display_scale() {
        assert_eq!(Composition::Album.render(2.0).0, 112);
        assert_eq!(Composition::AlbumSmall.render(1.5).0, 42);
        assert_eq!(
            pixel(Composition::Album, 2.0, 100, 10),
            [0x6D, 0x8F, 0xBF, 255]
        );
        assert_eq!(
            pixel(Composition::FallbackSmall, 1.0, 22, 6),
            [0xFF, 0x7A, 0x59, 255]
        );
    }
}
