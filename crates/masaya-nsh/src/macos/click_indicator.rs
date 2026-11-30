//! The circle "Show clicks" draws over the video: a layer that follows
//! [`crate::input::indicators`].

use objc2::rc::Retained;
use objc2_core_foundation::{CGPoint, CGRect, CGSize};
use objc2_core_graphics::CGColor;
use objc2_quartz_core::{CALayer, CATransaction, CATransform3D};

use crate::input::indicators::Indicators;

/// The circle's size, in points.
const DIAMETER: f64 = 40.0;

/// The circle of one view: off until "Show clicks" turns it on.
#[derive(Default)]
pub(super) struct ClickIndicator {
    indicators: Indicators,
    show: bool,
    /// Reduce Motion is on: the circle only fades, it does not grow.
    reduce_motion: bool,
    /// Made over the video on first use.
    layer: Option<Retained<CALayer>>,
}

impl ClickIndicator {
    pub(super) fn set_show(&mut self, on: bool) {
        self.show = on;
        if !on {
            self.indicators.clear();
            self.draw(None);
        }
    }

    pub(super) fn set_reduce_motion(&mut self, on: bool) {
        self.reduce_motion = on;
    }

    /// The finger went down at (`x`, `y`) over `host`, the video's layer.
    pub(super) fn press(&mut self, host: Option<&CALayer>, x: f64, y: f64) {
        if self.show {
            self.indicators.press(x, y);
            self.draw(host);
        }
    }

    pub(super) fn drag(&mut self, host: Option<&CALayer>, x: f64, y: f64) {
        if self.show {
            self.indicators.drag(x, y);
            self.draw(host);
        }
    }

    /// The finger lifted: the circle fades. The token to [`Self::expire`] it with once the fade
    /// is over.
    pub(super) fn release(&mut self, host: Option<&CALayer>, x: f64, y: f64) -> Option<u64> {
        self.show.then(|| {
            let token = self.indicators.release(x, y);
            self.draw(host);
            token
        })
    }

    /// A click that does not hold the finger (Back): it shows and fades at once.
    pub(super) fn tap(&mut self, host: Option<&CALayer>, x: f64, y: f64) -> Option<u64> {
        self.show.then(|| {
            let token = self.indicators.tap(x, y);
            self.draw(host);
            token
        })
    }

    /// Removes the released circle of `token`, if nothing touched since.
    pub(super) fn expire(&mut self, token: u64) {
        if self.indicators.expire(token) {
            self.draw(None);
        }
    }

    /// Draws the circle as the indicators have it: solid where the finger touches; fading out
    /// (and growing, unless Reduce Motion is on) once it lifts; gone once its release is over.
    fn draw(&mut self, host: Option<&CALayer>) {
        let current = self.indicators.current();
        let Some(layer) = self.layer(host.filter(|_| current.is_some())) else {
            return;
        };
        CATransaction::begin();
        match current {
            None => {
                CATransaction::setDisableActions(true);
                layer.setHidden(true);
            }
            Some(indicator) => {
                // The circle jumps to the pointer; only the release animates.
                CATransaction::setDisableActions(indicator.down);
                CATransaction::setAnimationDuration(0.3);
                layer.setHidden(false);
                layer.setPosition(CGPoint::new(indicator.x, indicator.y));
                let grow = !indicator.down && !self.reduce_motion;
                let scale = if grow { 1.6 } else { 1.0 };
                layer.setTransform(CATransform3D::new_scale(scale, scale, 1.0));
                layer.setOpacity(if indicator.down { 1.0 } else { 0.0 });
            }
        }
        CATransaction::commit();
    }

    /// The circle's layer, made in `host` when there is none yet.
    fn layer(&mut self, host: Option<&CALayer>) -> Option<Retained<CALayer>> {
        if let Some(layer) = &self.layer {
            return Some(layer.clone());
        }
        let host = host?;
        let layer = CALayer::new();
        layer.setBounds(CGRect::new(
            CGPoint::new(0.0, 0.0),
            CGSize::new(DIAMETER, DIAMETER),
        ));
        layer.setCornerRadius(DIAMETER / 2.0);
        layer.setBorderWidth(2.0);
        layer.setBorderColor(Some(&CGColor::new_srgb(1.0, 1.0, 1.0, 1.0)));
        layer.setBackgroundColor(Some(&CGColor::new_srgb(0.04, 0.52, 1.0, 0.5)));
        layer.setShadowOpacity(0.35);
        layer.setShadowRadius(1.0);
        layer.setShadowOffset(CGSize::new(0.0, 0.0));
        layer.setHidden(true);
        host.addSublayer(&layer);
        self.layer = Some(layer.clone());
        Some(layer)
    }
}
