//! A QR code as its grid of modules, and the SVG the Wi-Fi panel shows. Core Image makes the grid
//! (`macos::qr`); drawing it here keeps it sharp at any size, dark on white whatever the theme.

/// The square grid of a QR code, row by row: `true` is a dark module.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct QrModules {
    size: usize,
    dark: Vec<bool>,
}

/// Light modules this wide surround the code, so scanners find its edges on any background.
const QUIET_ZONE: usize = 4;

impl QrModules {
    /// The grid of a square 8-bit grayscale bitmap `size` pixels wide, one pixel per module, rows
    /// unpadded: dark below half brightness. `None` when it is empty or `pixels` is short.
    pub(crate) fn from_luma(size: usize, pixels: &[u8]) -> Option<Self> {
        if size == 0 || pixels.len() < size * size {
            return None;
        }
        let dark = pixels[..size * size]
            .iter()
            .map(|&luma| luma < 128)
            .collect();
        Some(Self { size, dark })
    }

    #[cfg(test)]
    pub(crate) fn size(&self) -> usize {
        self.size
    }

    pub(crate) fn is_dark(&self, x: usize, y: usize) -> bool {
        x < self.size && y < self.size && self.dark[y * self.size + x]
    }

    /// An SVG document of the code: one path of unit squares on a white field with its quiet
    /// zone, scaled by whoever shows it.
    pub(crate) fn svg(&self) -> String {
        let side = self.size + 2 * QUIET_ZONE;
        let mut path = String::new();
        for y in 0..self.size {
            for x in 0..self.size {
                if self.is_dark(x, y) {
                    path.push_str(&format!("M{} {}h1v1h-1z", x + QUIET_ZONE, y + QUIET_ZONE));
                }
            }
        }
        format!(
            r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 {side} {side}" shape-rendering="crispEdges"><rect width="{side}" height="{side}" fill="#ffffff"/><path d="{path}" fill="#000000"/></svg>"##
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dark_pixels_become_dark_modules() {
        let modules = QrModules::from_luma(2, &[0, 255, 255, 0]).unwrap();
        assert_eq!(modules.size(), 2);
        assert!(modules.is_dark(0, 0) && modules.is_dark(1, 1));
        assert!(!modules.is_dark(1, 0) && !modules.is_dark(0, 1));
        assert!(!modules.is_dark(5, 0));
    }

    #[test]
    fn bitmaps_that_cannot_be_a_qr_are_refused() {
        assert_eq!(QrModules::from_luma(0, &[]), None);
        assert_eq!(QrModules::from_luma(2, &[0; 3]), None);
    }

    #[test]
    fn the_svg_draws_each_dark_module_inside_the_quiet_zone() {
        let modules = QrModules::from_luma(2, &[0, 255, 255, 0]).unwrap();
        let svg = modules.svg();
        assert!(svg.starts_with("<svg ") && svg.ends_with("</svg>"));
        assert!(svg.contains(r#"viewBox="0 0 10 10""#));
        assert!(svg.contains(r#"d="M4 4h1v1h-1zM5 5h1v1h-1z""#));
        assert!(svg.contains("#ffffff") && svg.contains("#000000"));
    }
}
