use proptest::prelude::*;

use super::*;

fn video() -> impl Strategy<Value = Size> {
    (1u32..=8192, 1u32..=8192)
        .prop_map(|(width, height)| Size::new(f64::from(width), f64::from(height)))
}

fn work_area() -> impl Strategy<Value = Size> {
    (200u32..=8000, 200u32..=5000)
        .prop_map(|(width, height)| Size::new(f64::from(width), f64::from(height)))
}

fn extra_chrome() -> impl Strategy<Value = f64> {
    prop_oneof![Just(0.0), Just(NAVIGATION_BAR_HEIGHT)]
}

fn max_stage(work_area: Size, extra_chrome_height: f64) -> Size {
    Size::new(
        round(work_area.width * WORK_AREA_SHARE),
        MIN_STAGE_HEIGHT
            .max(round(work_area.height * WORK_AREA_SHARE) - TOOLBAR_HEIGHT - extra_chrome_height),
    )
}

fn keeps_shape(stage: Size, video: Size) -> bool {
    (stage.width * video.height - stage.height * video.width).abs()
        <= 0.5 * (video.width + video.height)
}

proptest! {
    #[test]
    fn the_stage_keeps_the_video_s_shape_inside_the_screen_and_never_upscales(
        video in video(),
        work_area in work_area(),
        extra in extra_chrome(),
    ) {
        let stage = compute_stage_size(video, work_area, extra);
        let max = max_stage(work_area, extra);
        prop_assert!(stage.width <= max.width && stage.height <= max.height, "{:?} in {:?}", stage, max);
        prop_assert!(stage.width <= video.width && stage.height <= video.height);
        prop_assert!(keeps_shape(stage, video), "{:?} for {:?}", stage, video);
    }

    #[test]
    fn a_turned_stage_keeps_the_new_shape_and_fits(
        current in (1u32..4000, 1u32..4000).prop_map(|(w, h)| Size::new(f64::from(w), f64::from(h))),
        video in video(),
        work_area in work_area(),
        extra in extra_chrome(),
    ) {
        let stage = rotated_stage_size(current, video, work_area, extra);
        let max = max_stage(work_area, extra);
        prop_assert!(stage.width <= max.width && stage.height <= max.height);
        let long_edge = current.width.max(current.height);
        prop_assert!(stage.width.max(stage.height) <= long_edge.max(1.0) + 0.5);
    }

    #[test]
    fn the_window_is_never_smaller_than_its_minimum(
        first in video(),
        sizes in proptest::collection::vec((video(), any::<bool>(), any::<bool>()), 0..6),
        work_area in work_area(),
        navigation_bar in any::<bool>(),
    ) {
        let mut layout = WindowLayout::default();
        let mut content = Size::new(420.0, 860.0);
        for (video, user_sized, keep_content) in std::iter::once((first, false, false)).chain(sizes) {
            let now = WindowNow { content, work_area, navigation_bar, user_sized };
            if let Some(resize) = layout.video_changed(video.width as u32, video.height as u32, now) {
                prop_assert!(resize.content.width >= resize.min.width && resize.content.height >= resize.min.height);
                prop_assert!(resize.content.width.is_finite() && resize.content.height.is_finite());
                prop_assert_eq!(resize.min, min_content_size(orientation_of(video)));
                if !keep_content {
                    content = resize.content;
                }
            }
        }
    }

    #[test]
    fn turning_the_phone_and_back_restores_the_window(
        (short, long) in (300u32..=4000, 300u32..=8192).prop_filter("portrait", |(short, long)| short < long),
        work_area in work_area(),
        navigation_bar in any::<bool>(),
    ) {
        let window = |content| WindowNow { content, work_area, navigation_bar, user_sized: false };
        let mut layout = WindowLayout::default();
        let first = layout.video_changed(short, long, window(Size::new(420.0, 860.0))).unwrap();
        let turned = layout.video_changed(long, short, window(first.content)).unwrap();
        let back = layout.video_changed(short, long, window(turned.content)).unwrap();
        let chrome = TOOLBAR_HEIGHT + if navigation_bar { NAVIGATION_BAR_HEIGHT } else { 0.0 };
        let unclamped = |resize: Resize| resize.content.width > resize.min.width && resize.content.height > resize.min.height;
        let first_stage = Size::new(first.content.width, first.content.height - chrome);
        let long_edge = first_stage.width.max(first_stage.height);
        let max = max_stage(work_area, chrome - TOOLBAR_HEIGHT);
        let turned_fits = long_edge <= max.width && first_stage.width.min(first_stage.height) <= max.height;
        prop_assume!(unclamped(first) && unclamped(turned) && turned_fits);
        prop_assert_eq!(back.content, first.content, "turned {:?}", turned.content);
    }
}
