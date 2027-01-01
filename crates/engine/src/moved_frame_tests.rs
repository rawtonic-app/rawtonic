use super::*;
use crate::image_processing::WarpPoints;
use serde_json::json;

const SIZE: (u32, u32) = (6000, 4000);

fn vertical(value: f64) -> Value {
    json!({ "transformVertical": value, "autoCaVersion": 3 })
}

fn frame(path: &str, recipe: &Value, settled: bool) -> Option<DevelopedFrame> {
    Some(DevelopedFrame {
        path: path.into(),
        geometry: FrameGeometry::of(recipe),
        size: SIZE,
        outside: Outside::Edge,
        settled,
    })
}

fn through(m: [[f32; 3]; 3], [x, y]: [f64; 2]) -> [f64; 2] {
    let [a, b, c] = m.map(|r| f64::from(r[0]) * x + f64::from(r[1]) * y + f64::from(r[2]));
    [a / c, b / c]
}

/// The Vertical value the picture on screen stands at: the one whose own
/// frame has the photograph's upper right corner where the screen has it.
fn shown(following: &Following) -> f64 {
    let own = following.frame.as_ref().unwrap();
    let corner = |g: &GeometryParams| {
        let m = ip::perspective(g, 6000.0, 4000.0);
        let v = nalgebra::Vector3::new(3000.0, -2000.0, 1.0);
        let v = Matrix3::from_fn(|r, c| m[r][c]) * v;
        [v.x / v.z / 6000.0 + 0.5, v.y / v.z / 4000.0 + 0.5]
    };
    let geometry = &own.geometry.as_ref().unwrap().params;
    let at = corner(geometry);
    let screen = |value: f64| {
        let g = ip::get_geometry_params_from_json(&vertical(value));
        let at = corner(&g);
        following
            .moved()
            .map_or(at, |m| through(m.to_frame, through(m.to_photo, at)))
    };
    (0..=100)
        .map(f64::from)
        .min_by(|&a, &b| {
            let off = |v| (screen(v)[0] - at[0]).hypot(screen(v)[1] - at[1]);
            off(a).total_cmp(&off(b))
        })
        .unwrap()
}

/// The end of a drag 0 to 100 in half a second, in the order the app logged
/// it (GEOWARP1): two exact frames of older values arrive, the second after
/// the release, half a second before the settled frame.
#[test]
fn a_late_exact_frame_never_takes_the_picture_back() {
    enum Event {
        Ask(f64),
        Release(f64),
        Bind(f64, bool),
    }
    use Event::*;
    let events = [
        Bind(1.0, false),
        Ask(33.0),
        Ask(57.0),
        Ask(73.0),
        Bind(33.0, false),
        Ask(77.0),
        Ask(97.0),
        Ask(100.0),
        Release(100.0),
        Bind(73.0, false),
        Bind(100.0, true),
    ];
    let mut following = Following::new();
    assert!(following.ask("a", Some(1), true, || FrameGeometry::of(&vertical(1.0))));
    let mut seen = Vec::new();
    for (i, event) in events.into_iter().enumerate() {
        match event {
            Ask(v) | Release(v) => {
                let dragging = matches!(event, Ask(_));
                following.ask("a", Some(2 + i as u64), dragging, || {
                    FrameGeometry::of(&vertical(v))
                });
            }
            Bind(v, settled) => following.bind(frame("a", &vertical(v), settled)),
        }
        seen.push(shown(&following));
    }
    assert_eq!(
        seen,
        [
            1.0, 33.0, 57.0, 73.0, 73.0, 77.0, 97.0, 100.0, 100.0, 100.0, 100.0
        ]
    );
    // The settled frame is drawn as developed, and the drag is over: a value
    // typed now waits for its own frame.
    assert_eq!(following.moved(), None);
    assert!(!following.ask("a", Some(50), false, || panic!("no drag")));
}

#[test]
fn a_moved_frame_follows_the_hand_back_and_ignores_late_requests() {
    let mut following = Following::new();
    let ask =
        |f: &mut Following, n, v| f.ask("a", Some(n), true, || FrameGeometry::of(&vertical(v)));
    ask(&mut following, 1, 40.0);
    following.bind(frame("a", &vertical(40.0), false));
    assert!(ask(&mut following, 3, 20.0));
    assert!(!ask(&mut following, 2, 30.0), "overtaken on its way");
    assert_eq!(shown(&following), 20.0);
    following.bind(frame("a", &vertical(35.0), false));
    assert_eq!(shown(&following), 20.0);
    // A new drag before the settled frame of the last one.
    following.ask("a", Some(4), false, || FrameGeometry::of(&vertical(20.0)));
    ask(&mut following, 5, 25.0);
    following.bind(frame("a", &vertical(20.0), true));
    assert_eq!(shown(&following), 25.0);
}

#[test]
fn a_moved_frame_never_belongs_to_another_photo_or_edit() {
    let drag = |recipe: &Value| {
        let mut following = Following::new();
        following.ask("a", Some(1), true, || FrameGeometry::of(recipe));
        following
    };
    let mut other = drag(&vertical(30.0));
    other.bind(frame("b", &vertical(10.0), false));
    assert_eq!(other.moved(), None);
    let mut left = drag(&vertical(30.0));
    left.bind(frame("a", &vertical(10.0), false));
    assert!(left.moved().is_some());
    left.stop();
    assert_eq!(left.moved(), None);
    let mut plain = drag(&vertical(30.0));
    plain.bind(None);
    assert_eq!(plain.moved(), None);
    for change in [
        json!({"transformVertical": 30, "autoCaVersion": 3, "transformDistortion": 10}),
        json!({"transformVertical": 30, "autoCaVersion": 3, "orientationSteps": 1}),
        json!({"transformVertical": 30, "autoCaVersion": 3, "flipHorizontal": true}),
    ] {
        let mut changed = drag(&change);
        changed.bind(frame("a", &vertical(10.0), false));
        assert_eq!(changed.moved(), None, "{change}");
    }
    // A tone change alone moves nothing.
    let mut tone = drag(&json!({"transformVertical": 10, "autoCaVersion": 3, "exposure": 1}));
    tone.bind(frame("a", &vertical(10.0), false));
    assert_eq!(tone.moved(), None);
}

/// A moved frame reads, at every place on screen, the photograph's point that
/// the exact frame reads there.
#[test]
fn a_moved_frame_shows_what_the_real_warp_would() {
    let sliders = [
        json!({"transformVertical": 40}),
        json!({"transformHorizontal": -35}),
        json!({"transformRotate": 6}),
        json!({"transformAspect": 30}),
        json!({"transformScale": 120}),
        json!({"transformXOffset": 12, "transformYOffset": -9}),
        json!({"transformVertical": -20, "transformHorizontal": 15, "transformRotate": -3,
            "transformAspect": -20, "transformScale": 90, "transformYOffset": 5}),
    ];
    let bases = [
        json!({}),
        json!({"perspectiveFocalLength": 24}),
        json!({"orientationSteps": 1, "flipHorizontal": true}),
        json!({"orientationSteps": 3, "flipVertical": true}),
        json!({"orientationSteps": 2, "transformDistortion": 25}),
        json!({"lensDistortionEnabled": true, "lensDistortionAmount": 100,
            "lensDistortionParams": {"k1": -0.05, "k2": 0.01, "k3": 0.0, "model": 0}}),
    ];
    for size in [(6000u32, 4000u32), (4000, 6000)] {
        for (base, slider) in bases
            .iter()
            .flat_map(|b| sliders.iter().map(move |s| (b, s)))
        {
            let mut old = base.clone();
            old["transformVertical"] = json!(8);
            old["transformRotate"] = json!(1.5);
            let mut new = old.clone();
            for (key, value) in slider.as_object().unwrap() {
                new[key] = value.clone();
            }
            let [a, b] = [&old, &new].map(|r| FrameGeometry::of(r).unwrap());
            let moved = a.moved_to(&b, size, Outside::Edge).unwrap();
            let bent = base
                .get("transformDistortion")
                .or(base.get("lensDistortionParams"));
            assert_eq!(moved.outside == Fill::Frame, bent.is_some());
            let points = |g: &FrameGeometry| WarpPoints::new(&g.params, size.0, size.1);
            let (exact, frame) = (points(&b), points(&a));
            // A place on screen to the warp's pixel, by turning real pixels.
            let source = |warp: &WarpPoints, [u, v]: [f64; 2]| {
                let back =
                    a.orientation().try_inverse().unwrap() * nalgebra::Vector3::new(u, v, 1.0);
                let pixel = |t: f64, n: u32| (t * f64::from(n) - 0.5) as f32;
                warp.to_source(pixel(back.x, size.0), pixel(back.y, size.1))
                    .unwrap()
            };
            for (i, j) in (1..10).flat_map(|i| (1..10).map(move |j| (i, j))) {
                let screen = [f64::from(i) / 10.0, f64::from(j) / 10.0];
                let want = source(&exact, screen);
                let got = source(
                    &frame,
                    through(moved.to_frame, through(moved.to_photo, screen)),
                );
                let off = (want.0 - got.0).hypot(want.1 - got.1);
                assert!(off < 0.15, "{base} {slider} {size:?} {screen:?}: {off} px");
            }
        }
    }
}

/// `orientation` against the pixels the export turns and flips.
#[test]
fn a_moved_frame_is_turned_as_the_photo_is() {
    for (steps, h, v) in
        (0..4).flat_map(|s| [(s, false, false), (s, true, false), (s, false, true)])
    {
        let mut photo = image::Rgb32FImage::new(6, 4);
        photo.put_pixel(4, 1, image::Rgb([1.0; 3]));
        let turned = ip::apply_flip(
            ip::apply_coarse_rotation(image::DynamicImage::ImageRgb32F(photo), steps),
            h,
            v,
        );
        let turned = turned.to_rgb32f();
        let (x, y, _) = turned
            .enumerate_pixels()
            .find(|(_, _, p)| p[0] > 0.5)
            .unwrap();
        let g = FrameGeometry::of(&json!({"orientationSteps": steps, "flipHorizontal": h,
            "flipVertical": v}))
        .unwrap();
        let at = g.orientation() * nalgebra::Vector3::new(4.5 / 6.0, 1.5 / 4.0, 1.0);
        let (w, height) = turned.dimensions();
        assert!(
            (at.x * f64::from(w) - f64::from(x) - 0.5).abs() < 1e-9,
            "{steps} {h} {v}"
        );
        assert!(
            (at.y * f64::from(height) - f64::from(y) - 0.5).abs() < 1e-9,
            "{steps} {h} {v}"
        );
    }
}

#[test]
fn edits_that_stay_in_the_frame_are_not_moved() {
    let warp = json!({"warp": {}});
    let layer = |sub: Value| json!({"masks": [{"adjustments": {}, "subMasks": [sub]}]});
    let moves = [
        json!({"exposure": 1, "spots": [{"frame": warp}]}),
        layer(json!({"type": "radial", "parameters": {"frame": warp}})),
        layer(json!({"type": "brush", "parameters": {"lines": [{"frame": warp}]}})),
        layer(json!({"type": "ai-sky", "parameters": {"warp": {}}})),
        layer(json!({"type": "luminance", "parameters": {}})),
    ];
    let stays = [
        json!({"vignetteAmount": -20}),
        json!({"grainAmount": 10}),
        json!({"flareAmount": 10}),
        json!({"chromaticAberrationRedCyan": 5}),
        json!({"relightLights": [{}]}),
        json!({"spots": [{"frame": warp}, {"frame": {}}]}),
        layer(json!({"type": "linear", "parameters": {}})),
        layer(json!({"type": "brush", "parameters": {"lines": [{"frame": warp}, {}]}})),
        layer(json!({"type": "ai-sky", "parameters": {}})),
        json!({"masks": [{"adjustments": {"flareAmount": 5}, "subMasks": []}]}),
    ];
    for recipe in moves {
        assert!(FrameGeometry::of(&recipe).is_some(), "{recipe}");
    }
    for recipe in stays {
        assert!(FrameGeometry::of(&recipe).is_none(), "{recipe}");
    }
}

/// A curve can lift the black outside the photograph, so a frame that shows
/// none of it cannot say its colour: it waits for the drag's next exact frame.
#[test]
fn a_moved_frame_takes_the_colour_outside_from_the_frame_it_moves() {
    let scale = |v: f64| json!({"transformScale": v, "autoChromaticAberration": false});
    let bare = |recipe: &Value, settled| {
        frame("a", recipe, settled).map(|f| DevelopedFrame {
            outside: Outside::Black,
            ..f
        })
    };
    let mut following = Following::new();
    let ask = |f: &mut Following, n, v| f.ask("a", Some(n), true, || FrameGeometry::of(&scale(v)));
    following.bind(bare(&scale(100.0), true));
    ask(&mut following, 1, 120.0);
    assert!(following.moved().is_some(), "nothing outside is on screen");
    let mut following = Following::new();
    following.bind(bare(&scale(100.0), true));
    ask(&mut following, 1, 90.0);
    assert_eq!(following.moved(), None);
    following.bind(bare(&scale(95.0), false));
    let Some(Fill::Developed([x, y])) = following.moved().map(|m| m.outside) else {
        panic!("{:?}", following.moved());
    };
    let edge = |v: f32| v.min(1.0 - v);
    assert!(edge(x) < 0.02 && edge(y) < 0.02, "outside at 95 %: {x} {y}");
    // Back over 100 %: a frame without it waits at the last place that shows
    // nothing outside, and a late one is moved there too.
    ask(&mut following, 2, 115.0);
    following.bind(bare(&scale(115.0), false));
    assert_eq!(following.moved(), None);
    ask(&mut following, 3, 104.0);
    ask(&mut following, 4, 92.0);
    let stands = |f: &Following| f.stands.as_ref().map(|g| g.params.scale);
    assert_eq!(stands(&following), Some(104.0));
    assert_eq!(following.moved().map(|m| m.outside), Some(Fill::Edge));
    following.bind(bare(&scale(110.0), false));
    assert_eq!(stands(&following), Some(104.0));
    assert_eq!(following.moved().map(|m| m.outside), Some(Fill::Edge));
    following.bind(bare(&scale(96.0), false));
    assert_eq!(stands(&following), Some(92.0));
    assert!(matches!(
        following.moved().unwrap().outside,
        Fill::Developed(_)
    ));
    // A late frame that would have to show that colour without knowing it is
    // not taken; the exact one, and one without a place outside, are.
    let mut shown = Following::new();
    shown.bind(bare(&scale(95.0), true));
    ask(&mut shown, 1, 110.0);
    ask(&mut shown, 2, 90.0);
    let takes = |v, settled| shown.takes(&bare(&scale(v), settled).unwrap());
    assert!(!takes(110.0, false));
    assert!(takes(96.0, false) && takes(90.0, false) && takes(90.0, true));
    // Released while an older frame is shown. The next drag starts anew.
    following.bind(bare(&scale(95.0), false));
    following.ask("a", Some(5), false, || FrameGeometry::of(&scale(100.0)));
    following.bind(bare(&scale(100.0), true));
    ask(&mut following, 6, 90.0);
    assert_eq!(following.moved(), None);
}

#[test]
fn a_release_that_overtakes_its_drag_leaves_nothing_to_follow() {
    let mut following = Following::new();
    following.bind(frame("a", &vertical(0.0), true));
    let ask = |f: &mut Following, n, dragging, v| {
        f.ask("a", Some(n), dragging, || FrameGeometry::of(&vertical(v)))
    };
    assert!(!ask(&mut following, 7, false, 20.0));
    assert!(!ask(&mut following, 6, true, 15.0), "late");
    following.bind(frame("a", &vertical(20.0), true));
    assert_eq!(following.moved(), None);
}

/// The first automatic lateral CA measures each preview by itself.
#[test]
fn the_first_automatic_ca_is_not_moved() {
    let of = |version: u64| {
        FrameGeometry::of(&json!({
            "transformVertical": 5, "autoChromaticAberration": true, "autoCaVersion": version
        }))
    };
    assert!(of(1).is_none());
    assert!(of(2).is_some() && of(3).is_some());
}

#[test]
fn the_warp_says_what_it_shows_outside_the_photo() {
    let image = image::Rgb32FImage::new(64, 48);
    let of = |recipe: Value| ip::outside_photo(&recipe, Some(&image));
    assert_eq!(
        of(json!({"autoChromaticAberration": false})),
        Outside::Black
    );
    // Automatic, not measured yet.
    assert_eq!(of(json!({"autoChromaticAberration": true})), Outside::Edge);
}
