//! A QR code as its grid of modules, and the SVG the Wi-Fi panel shows: sharp at any size, dark on
//! white whatever the theme.

use qrcodegen::{QrCode, QrCodeEcc};

/// The square grid of a QR code, row by row: `true` is a dark module.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct QrModules {
    size: usize,
    dark: Vec<bool>,
}

/// Light modules this wide surround the code, so scanners find its edges on any background.
const QUIET_ZONE: usize = 4;

impl QrModules {
    /// The code of `payload`, with medium error correction. `None` when it is too long for any QR.
    pub(crate) fn encode(payload: &str) -> Option<Self> {
        let code = QrCode::encode_text(payload, QrCodeEcc::Medium).ok()?;
        let size = usize::try_from(code.size()).ok()?;
        let dark = (0..code.size())
            .flat_map(|y| (0..code.size()).map(move |x| (x, y)))
            .map(|(x, y)| code.get_module(x, y))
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

    fn finder_at(modules: &QrModules, left: usize, top: usize) -> bool {
        (0..7).all(|i| {
            modules.is_dark(left + i, top)
                && modules.is_dark(left + i, top + 6)
                && modules.is_dark(left, top + i)
                && modules.is_dark(left + 6, top + i)
        }) && !modules.is_dark(left + 1, top + 1)
            && modules.is_dark(left + 3, top + 3)
    }

    #[test]
    fn a_pairing_payload_becomes_an_upright_qr() {
        let modules = QrModules::encode("WIFI:T:ADB;S:masaya-abc123;P:Abcd23456789;;").unwrap();
        let size = modules.size();
        assert!((21..=177).contains(&size), "{size}");
        let far = size - 7;
        assert!(finder_at(&modules, 0, 0), "top left");
        assert!(finder_at(&modules, far, 0), "top right");
        assert!(finder_at(&modules, 0, far), "bottom left");
        assert!(
            !finder_at(&modules, far, far),
            "a flipped code has a bottom-right finder"
        );
        assert!(!modules.is_dark(size, 0) && !modules.is_dark(0, size));
    }

    #[test]
    fn a_payload_too_long_for_any_qr_is_refused() {
        assert_eq!(QrModules::encode(&"x".repeat(8_000)), None);
    }

    #[test]
    fn the_svg_draws_each_dark_module_inside_the_quiet_zone() {
        let modules = QrModules {
            size: 2,
            dark: vec![true, false, false, true],
        };
        let svg = modules.svg();
        assert!(svg.starts_with("<svg ") && svg.ends_with("</svg>"));
        assert!(svg.contains(r#"viewBox="0 0 10 10""#));
        assert!(svg.contains(r#"d="M4 4h1v1h-1zM5 5h1v1h-1z""#));
        assert!(svg.contains("#ffffff") && svg.contains("#000000"));
    }
}
