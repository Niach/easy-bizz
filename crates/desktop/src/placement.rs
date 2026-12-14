//! Initial window placement in logical pixels.
#[cfg(any(target_os = "linux", test))]
use gpui::point;
use gpui::{App, Bounds, Pixels, Size, px, size};

pub(super) fn initial(cx: &App) -> (Bounds<Pixels>, Size<Pixels>) {
    let area = work_area(cx)
        .filter(|a| !a.is_empty())
        .unwrap_or_else(|| Bounds::new(Default::default(), size(px(1024.), px(700.))));
    fit(area)
}

fn fit(area: Bounds<Pixels>) -> (Bounds<Pixels>, Size<Pixels>) {
    // Leave 12 px around the frame and room above the content for a native title bar.
    let available = size(
        (area.size.width - px(24.)).max(px(1.)),
        (area.size.height - px(60.)).max(px(1.)),
    );
    let initial = available.min(&size(px(1200.), px(800.)));
    let minimum = initial.min(&size(px(960.), px(600.)));
    let mut bounds = Bounds::centered_at(area.center(), initial);
    bounds.origin.y += px(18.).min((area.size.height - initial.height) / 2.);
    (bounds, minimum)
}

fn work_area(cx: &App) -> Option<Bounds<Pixels>> {
    let display = cx.primary_display();
    #[cfg(target_os = "linux")]
    {
        if cx.compositor_name() == "X11"
            && let Some(area) = display.as_ref().and_then(|d| x11_area(d.bounds()))
        {
            return Some(area);
        }
        // Wayland has no primary display or panel geometry. The compositor
        // chooses the output, so fit the smallest dimensions and allow for panels.
        let mut area = display
            .or_else(|| cx.displays().into_iter().next())?
            .visible_bounds();
        for output in cx.displays() {
            area.size = area.size.min(&output.visible_bounds().size);
        }
        area.size.height -= px(64.);
        area.origin.y += px(32.);
        Some(area)
    }
    #[cfg(not(target_os = "linux"))]
    display.map(|d| d.visible_bounds())
}

// GPUI's X11 display spans the root window. Intersect the current desktop's
// work area with one monitor before converting physical pixels to logical ones.
#[cfg(target_os = "linux")]
fn x11_area(screen: Bounds<Pixels>) -> Option<Bounds<Pixels>> {
    use x11rb::{
        connection::Connection,
        protocol::{
            randr::ConnectionExt as _,
            xproto::{AtomEnum, ConnectionExt as _},
        },
    };
    let (conn, index) = x11rb::connect(None).ok()?;
    let root = conn.setup().roots.get(index)?;
    let property = |name: &[u8], offset, count| {
        let atom = conn.intern_atom(true, name).ok()?.reply().ok()?.atom;
        conn.get_property(false, root.root, atom, AtomEnum::CARDINAL, offset, count)
            .ok()?
            .reply()
            .ok()
    };
    let desktop = property(b"_NET_CURRENT_DESKTOP", 0, 1)
        .and_then(|p| p.value32()?.next())
        .unwrap_or(0);
    let work = property(b"_NET_WORKAREA", desktop.checked_mul(4)?, 4)?;
    let mut values = work.value32()?;
    let scale = f32::from(screen.size.width) / f32::from(root.width_in_pixels);
    let logical = |v: u32| px(v as f32 * scale);
    let mut area = Bounds::new(
        point(logical(values.next()?), logical(values.next()?)),
        size(logical(values.next()?), logical(values.next()?)),
    )
    .intersect(&screen);
    if let Some(reply) = conn
        .randr_get_monitors(root.root, true)
        .ok()
        .and_then(|c| c.reply().ok())
        && let Some(m) = reply
            .monitors
            .iter()
            .find(|m| m.primary)
            .or(reply.monitors.first())
    {
        area = area.intersect(&Bounds::new(
            point(px(f32::from(m.x) * scale), px(f32::from(m.y) * scale)),
            size(logical(m.width.into()), logical(m.height.into())),
        ));
    }
    (!area.is_empty()).then_some(area)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn small_display_leaves_room_for_panels_and_title_bar() {
        let area = Bounds::new(point(px(0.), px(28.)), size(px(1024.), px(700.)));
        let (window, minimum) = fit(area);
        assert_eq!(window.origin, point(px(12.), px(76.)));
        assert_eq!(window.size, size(px(1000.), px(640.)));
        assert_eq!(minimum, size(px(960.), px(600.)));
    }

    #[test]
    fn minimum_never_pushes_a_window_off_screen() {
        let area = Bounds::new(point(px(-900.), px(0.)), size(px(900.), px(620.)));
        let (window, minimum) = fit(area);
        assert_eq!(window.size, minimum);
        assert_eq!(window.intersect(&area), window);
    }

    #[test]
    fn large_display_keeps_the_preferred_size() {
        let area = Bounds::new(Default::default(), size(px(1920.), px(1040.)));
        assert_eq!(fit(area).0.size, size(px(1200.), px(800.)));
    }
}
