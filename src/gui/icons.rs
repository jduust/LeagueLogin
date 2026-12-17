//! Vector icons painted with egui's painter: crisp at any DPI, sized exactly,
//! no icon font needed. Coordinates are in a unit square mapped onto `rect`.

use egui::{Color32, Painter, Pos2, Rect, Shape, Stroke, pos2};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Icon {
    Close,
    Minimize,
    Gear,
    Eye,
    EyeOff,
    Star,
    StarFilled,
    More,
    Plus,
    Back,
    Play,
    Search,
    Check,
    Shield,
    Download,
    Upload,
    Trash,
    Copy,
    Pencil,
    Alert,
    Doc,
}

pub fn paint(p: &Painter, rect: Rect, icon: Icon, color: Color32) {
    let s = rect.width().min(rect.height());
    let o = rect.center() - egui::vec2(s / 2.0, s / 2.0);
    let at = |x: f32, y: f32| -> Pos2 { pos2(o.x + x * s, o.y + y * s) };
    let w = (s / 12.0).clamp(1.2, 2.2);
    let st = Stroke::new(w, color);
    let line = |pts: &[(f32, f32)]| {
        p.add(Shape::line(
            pts.iter().map(|&(x, y)| at(x, y)).collect(),
            st,
        ));
    };

    match icon {
        Icon::Close => {
            line(&[(0.3, 0.3), (0.7, 0.7)]);
            line(&[(0.7, 0.3), (0.3, 0.7)]);
        }
        Icon::Minimize => line(&[(0.3, 0.5), (0.7, 0.5)]),
        Icon::Plus => {
            line(&[(0.5, 0.25), (0.5, 0.75)]);
            line(&[(0.25, 0.5), (0.75, 0.5)]);
        }
        Icon::Back => line(&[(0.58, 0.26), (0.36, 0.5), (0.58, 0.74)]),
        Icon::Check => line(&[(0.24, 0.52), (0.42, 0.7), (0.77, 0.3)]),
        Icon::Gear => {
            let c = at(0.5, 0.5);
            for i in 0..8 {
                let a = i as f32 * std::f32::consts::TAU / 8.0;
                let (sn, cs) = a.sin_cos();
                p.line_segment(
                    [
                        c + egui::vec2(cs, sn) * s * 0.27,
                        c + egui::vec2(cs, sn) * s * 0.38,
                    ],
                    Stroke::new(w * 1.6, color),
                );
            }
            p.circle_stroke(c, s * 0.25, st);
            p.circle_stroke(c, s * 0.09, st);
        }
        Icon::Eye | Icon::EyeOff => {
            let mut top = vec![];
            let mut bottom = vec![];
            for i in 0..=16 {
                let t = i as f32 / 16.0;
                let x = 0.1 + 0.8 * t;
                let bulge = 0.27 * (std::f32::consts::PI * t).sin();
                top.push(at(x, 0.5 - bulge));
                bottom.push(at(x, 0.5 + bulge));
            }
            p.add(Shape::line(top, st));
            p.add(Shape::line(bottom, st));
            p.circle_filled(at(0.5, 0.5), s * 0.11, color);
            if icon == Icon::EyeOff {
                line(&[(0.2, 0.18), (0.8, 0.82)]);
            }
        }
        Icon::Star | Icon::StarFilled => {
            let c = at(0.5, 0.53);
            let pts: Vec<Pos2> = (0..10)
                .map(|i| {
                    let r = if i % 2 == 0 { 0.4 } else { 0.17 } * s;
                    let a = -std::f32::consts::FRAC_PI_2 + i as f32 * std::f32::consts::PI / 5.0;
                    c + egui::vec2(a.cos(), a.sin()) * r
                })
                .collect();
            if icon == Icon::StarFilled {
                // Non-convex: fan from the centre.
                for i in 0..10 {
                    p.add(Shape::convex_polygon(
                        vec![c, pts[i], pts[(i + 1) % 10]],
                        color,
                        Stroke::NONE,
                    ));
                }
            } else {
                p.add(Shape::closed_line(pts, st));
            }
        }
        Icon::More => {
            for x in [0.28, 0.5, 0.72] {
                p.circle_filled(at(x, 0.5), s * 0.065, color);
            }
        }
        Icon::Play => {
            p.add(Shape::convex_polygon(
                vec![at(0.37, 0.27), at(0.75, 0.5), at(0.37, 0.73)],
                color,
                Stroke::NONE,
            ));
        }
        Icon::Search => {
            p.circle_stroke(at(0.44, 0.44), s * 0.2, st);
            line(&[(0.59, 0.59), (0.78, 0.78)]);
        }
        Icon::Shield => {
            line(&[
                (0.5, 0.14),
                (0.8, 0.26),
                (0.78, 0.52),
                (0.5, 0.86),
                (0.22, 0.52),
                (0.2, 0.26),
                (0.5, 0.14),
            ]);
            line(&[(0.36, 0.5), (0.46, 0.6), (0.65, 0.4)]);
        }
        Icon::Download | Icon::Upload => {
            line(&[(0.5, 0.18), (0.5, 0.62)]);
            if icon == Icon::Download {
                line(&[(0.32, 0.45), (0.5, 0.63), (0.68, 0.45)]);
            } else {
                line(&[(0.32, 0.35), (0.5, 0.17), (0.68, 0.35)]);
            }
            line(&[(0.22, 0.68), (0.22, 0.8), (0.78, 0.8), (0.78, 0.68)]);
        }
        Icon::Trash => {
            line(&[(0.22, 0.3), (0.78, 0.3)]);
            line(&[(0.4, 0.3), (0.42, 0.2), (0.58, 0.2), (0.6, 0.3)]);
            line(&[(0.3, 0.3), (0.34, 0.8), (0.66, 0.8), (0.7, 0.3)]);
        }
        Icon::Copy => {
            p.rect_stroke(
                Rect::from_min_max(at(0.34, 0.34), at(0.78, 0.8)),
                2.0,
                st,
                egui::StrokeKind::Middle,
            );
            line(&[(0.22, 0.64), (0.22, 0.2), (0.62, 0.2)]);
        }
        Icon::Pencil => {
            line(&[
                (0.24, 0.76),
                (0.3, 0.58),
                (0.66, 0.22),
                (0.78, 0.34),
                (0.42, 0.7),
                (0.24, 0.76),
            ]);
        }
        Icon::Alert => {
            p.circle_stroke(at(0.5, 0.5), s * 0.36, st);
            line(&[(0.5, 0.3), (0.5, 0.56)]);
            p.circle_filled(at(0.5, 0.69), s * 0.045, color);
        }
        Icon::Doc => {
            line(&[
                (0.28, 0.14),
                (0.6, 0.14),
                (0.74, 0.28),
                (0.74, 0.86),
                (0.28, 0.86),
                (0.28, 0.14),
            ]);
            line(&[(0.38, 0.5), (0.64, 0.5)]);
            line(&[(0.38, 0.65), (0.64, 0.65)]);
        }
    }
}
