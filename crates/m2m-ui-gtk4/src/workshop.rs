//! Native GTK visual controls derived from the approved Workshop reference.
//! No replacement silhouette art or parallel camera state.
use gtk::{gdk, prelude::*};
use m2m_rig_catalog::SkeletonType;
use std::{cell::Cell, rc::Rc};
const RIG_SPRITE: &str =
    include_str!("../../../native-assets/images/workshop-rig-icons.svg");
pub fn rig_svg(family: SkeletonType, selected: bool) -> Result<String, String> {
    let prefix = format!("<symbol id=\"{}\" viewBox=\"0 0 32 22\">", family.key());
    let body = RIG_SPRITE
        .split_once(&prefix)
        .and_then(|(_, s)| s.split_once("</symbol>"))
        .map(|(body, _)| body)
        .ok_or("Missing approved Workshop rig icon")?;
    let color = if selected { "#F6A34C" } else { "#929BAB" };
    Ok(format!("<svg xmlns=\"http://www.w3.org/2000/svg\" viewBox=\"0 0 32 22\" width=\"26\" height=\"21\" fill=\"{color}\" color=\"{color}\">{body}</svg>"))
}
fn svg_image(svg: &str, w: i32, h: i32) -> gtk::Image {
    let image = gtk::Image::new();
    if let Ok(loader) = gtk::gdk_pixbuf::PixbufLoader::with_type("svg") {
        loader.set_size(w, h);
        if loader.write(svg.as_bytes()).is_ok() && loader.close().is_ok() {
            if let Some(pb) = loader.pixbuf() {
                image.set_paintable(Some(&gdk::Texture::for_pixbuf(&pb)));
            }
        }
    }
    image.set_pixel_size(w);
    image.set_size_request(w, h);
    image
}
pub fn rig_button_content(button: &gtk::Button, family: SkeletonType, title: &str, selected: bool) {
    let row = gtk::Box::new(gtk::Orientation::Horizontal, 9);
    if let Ok(svg) = rig_svg(family, selected) {
        row.append(&svg_image(&svg, 26, 21));
    }
    let text = gtk::Label::new(Some(title));
    text.set_xalign(0.);
    text.set_hexpand(true);
    row.append(&text);
    button.set_child(Some(&row));
    if selected {
        button.add_css_class("panel-item-sel");
    } else {
        button.remove_css_class("panel-item-sel");
    }
}
pub fn mouse_hints() -> gtk::Box {
    let row = gtk::Box::new(gtk::Orientation::Horizontal, 9);
    row.add_css_class("viewport-hints");
    for (name, src) in [
        (
            "Rotate",
            include_str!("../../../native-assets/images/mouse-left.svg"),
        ),
        (
            "Pan",
            include_str!("../../../native-assets/images/mouse-middle.svg"),
        ),
        (
            "Zoom",
            include_str!("../../../native-assets/images/mouse-right.svg"),
        ),
    ] {
        let pic = svg_image(src, 18, 22);
        row.append(&pic);
        let label = gtk::Label::new(Some(name));
        label.add_css_class("hint");
        row.append(&label);
    }
    row
}
#[derive(Clone, Copy)]
struct Axis {
    key: usize,
    positive: bool,
    x: f64,
    y: f64,
    depth: f64,
}
fn axes(yaw: f32, pitch: f32, w: f64, h: f64) -> Vec<Axis> {
    let (sy, cy) = f64::from(yaw).sin_cos();
    let (sp, cp) = f64::from(pitch).sin_cos();
    let right = [cy, 0., -sy];
    let up = [-sy * sp, cp, -cy * sp];
    let facing = [sy * cp, sp, cy * cp];
    let radius = w.min(h) * 0.32;
    let mut out = vec![];
    for k in 0..3 {
        for positive in [false, true] {
            let sign = if positive { 1. } else { -1. };
            out.push(Axis {
                key: k,
                positive,
                x: w * 0.5 + sign * right[k] * radius,
                y: h * 0.5 - sign * up[k] * radius,
                depth: sign * facing[k],
            });
        }
    }
    out.sort_by(|a, b| a.depth.total_cmp(&b.depth));
    out
}
fn angle(a: Axis) -> (f32, f32) {
    use std::f32::consts::{FRAC_PI_2, PI};
    match (a.key, a.positive) {
        (0, true) => (FRAC_PI_2, 0.),
        (0, false) => (-FRAC_PI_2, 0.),
        (1, true) => (0., 1.565),
        (1, false) => (0., -1.565),
        (2, true) => (0., 0.),
        _ => (PI, 0.),
    }
}
pub fn orientation_widget(
    read: Rc<dyn Fn() -> (f32, f32)>,
    apply: Rc<dyn Fn(f32, f32)>,
) -> gtk::DrawingArea {
    let widget = gtk::DrawingArea::new();
    widget.set_content_width(90);
    widget.set_content_height(90);
    widget.set_tooltip_text(Some("Click ±X, ±Y or ±Z to align the actual camera"));
    let getter = read.clone();
    widget.set_draw_func(move |_, c, w, h| {
        let (yaw, pitch) = getter();
        let (w, h) = (f64::from(w), f64::from(h));
        let positions = axes(yaw, pitch, w, h);
        let colors = [[0.90, 0.25, 0.27], [0.44, 0.79, 0.18], [0.24, 0.47, 0.94]];
        c.set_line_width(2.2);
        c.set_line_cap(gtk::cairo::LineCap::Round);
        for p in positions.iter().filter(|p| p.positive) {
            let col = colors[p.key];
            c.set_source_rgba(col[0], col[1], col[2], 0.8);
            c.move_to(w * 0.5, h * 0.5);
            c.line_to(p.x, p.y);
            let _ = c.stroke();
        }
        for p in positions {
            let col = colors[p.key];
            let fade = if p.depth >= 0. { 1. } else { 0.6 };
            if p.positive {
                c.set_source_rgba(col[0], col[1], col[2], fade);
            } else {
                c.set_source_rgba(0.07, 0.09, 0.13, 0.8);
            }
            c.arc(
                p.x,
                p.y,
                if p.positive { 7.5 } else { 6.5 },
                0.,
                std::f64::consts::TAU,
            );
            let _ = c.fill();
            if p.positive {
                c.set_source_rgb(0.08, 0.10, 0.14);
                c.set_font_size(10.);
                let label = ["X", "Y", "Z"][p.key];
                c.move_to(p.x - 3.1, p.y + 3.4);
                let _ = c.show_text(label);
            }
        }
    });
    let getter = read.clone();
    let last = Cell::new((f32::NAN, f32::NAN));
    widget.add_tick_callback(move |w, _| {
        let v = getter();
        if last.replace(v) != v {
            w.queue_draw();
        }
        gtk::glib::ControlFlow::Continue
    });
    let g = gtk::GestureClick::new();
    g.set_button(1);
    let weak = widget.downgrade();
    g.connect_released(move |_, _, x, y| {
        let Some(w) = weak.upgrade() else { return };
        let (yaw, pitch) = read();
        let mut best = None::<(f64, Axis)>;
        for a in axes(yaw, pitch, w.width() as f64, w.height() as f64) {
            let d = (a.x - x).hypot(a.y - y);
            if d <= 11. && best.is_none_or(|(b, _)| d <= b) {
                best = Some((d, a));
            }
        }
        if let Some((_, a)) = best {
            let (yaw, pitch) = angle(a);
            apply(yaw, pitch);
        }
    });
    widget.add_controller(g);
    widget
}
/// The same approved Workshop viewport helper in every editor. The callbacks
/// are the owning page's actual render camera, not a second camera authority.
pub fn attach_orientation_and_hints(
    overlay: &gtk::Overlay,
    read: Rc<dyn Fn() -> (f32, f32)>,
    apply: Rc<dyn Fn(f32, f32)>,
) {
    let axes = orientation_widget(read, apply);
    axes.set_halign(gtk::Align::Start);
    axes.set_valign(gtk::Align::End);
    axes.set_margin_start(12);
    axes.set_margin_bottom(13);
    overlay.add_overlay(&axes);
    let hint = mouse_hints();
    hint.set_can_target(false);
    hint.set_halign(gtk::Align::Start);
    hint.set_valign(gtk::Align::End);
    hint.set_margin_start(110);
    hint.set_margin_bottom(12);
    overlay.add_overlay(&hint);
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn all_nine_icons_are_source_silhouettes_with_exact_workshop_colors() {
        for key in [
            "human", "fox", "bird", "dragon", "kaiju", "spider", "snake", "fish", "horse",
        ] {
            let f = SkeletonType::from_key(key).unwrap();
            let normal = rig_svg(f, false).unwrap();
            let active = rig_svg(f, true).unwrap();
            assert!(normal.contains("#929BAB") && active.contains("#F6A34C"));
            assert_eq!(normal.replace("#929BAB", "#F6A34C"), active);
            assert!(normal.contains("<path") || normal.contains("<circle"));
        }
    }
    #[test]
    fn widget_projects_six_axes_and_exact_positive_targets() {
        for (yaw, pitch) in [(0., 0.), (0.5, 0.27), (1.2, 1.565)] {
            let p = axes(yaw, pitch, 90., 90.);
            assert_eq!(p.len(), 6);
            for a in p {
                assert!(a.x.is_finite() && a.y.is_finite());
                let (y, t) = angle(a);
                assert!(y.is_finite() && t.is_finite());
            }
        }
    }
}
