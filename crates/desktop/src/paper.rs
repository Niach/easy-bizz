//! A PDF inside the app: all its pages one below the other, drawn by the
//! reader as they come into view, zoomed and scrolled here, with a frame
//! around the place a value was read from.

use std::collections::{BTreeSet, HashMap};
use std::ops::Range;
use std::sync::Arc;

use gpui::{
    Context, Div, EventEmitter, ImageSource, ObjectFit, RenderImage, ScrollHandle, Window, canvas,
    div, img, point, prelude::*, px, relative, rgb, rgba,
};

use crate::backend::{Area, Backend, InvoiceId, Page, UserError};
use crate::router::Zoom;
use crate::screens::Screen;

/// The space around the pages, and between them.
const SPACE: f32 = 16.0;
/// How wide the pages can be, 1 for the whole width there is.
const ZOOMS: [f32; 10] = [0.41, 0.51, 0.64, 0.8, 1.0, 1.25, 1.56, 1.95, 2.44, 3.05];
const FIT: usize = 4;
/// So many drawn pages are kept, for the way back.
const KEPT: usize = 6;

/// What the buttons beside the pages show.
pub enum Said {
    /// The document is there with so many pages, or it cannot be shown.
    Opened(Option<usize>),
    /// Another page is in the middle now.
    Turned(usize),
    /// Which of the buttons there is still use for.
    Zoomed { out: bool, more: bool, fit: bool },
}

struct Drawn {
    page: (InvoiceId, usize),
    picture: Arc<RenderImage>,
    /// Of all pages of the document.
    shapes: Vec<f32>,
}

#[derive(Clone, Copy, PartialEq)]
enum Aim {
    Page(usize),
    /// Only if it is out of sight.
    Place,
    /// The size changed: what was in the middle stays there. Which page, and
    /// how far down and across it.
    Middle(usize, f32, f32),
}

pub struct Paper {
    backend: Arc<dyn Backend>,
    document: Option<InvoiceId>,
    /// The height of every page by its width; empty until the first is
    /// drawn.
    shapes: Vec<f32>,
    /// The page in the middle.
    now: usize,
    /// The document that probably comes next.
    next: Option<InvoiceId>,
    drawn: Vec<Drawn>,
    drawing: BTreeSet<(InvoiceId, usize)>,
    /// Cannot be drawn: not tried again while it is open.
    failed: BTreeSet<(InvoiceId, usize)>,
    place: Option<(usize, Area)>,
    /// One of [`ZOOMS`].
    zoom: usize,
    screen: Screen,
    zooms: HashMap<Screen, usize>,
    scroll: ScrollHandle,
    /// The room there is.
    pane: (f32, f32),
    /// Where to scroll once everything is laid out.
    aim: Option<Aim>,
}

impl EventEmitter<Said> for Paper {}

/// The reader's PNG as gpui paints it.
fn decode(png: &[u8]) -> Option<Arc<RenderImage>> {
    let format = image::ImageFormat::Png;
    let mut picture = image::load_from_memory_with_format(png, format)
        .ok()?
        .into_rgba8();
    // BGRA.
    picture.pixels_mut().for_each(|p| p.0.swap(0, 2));
    Some(Arc::new(RenderImage::new([image::Frame::new(picture)])))
}

/// Where the pages lie, from top to bottom, when they are `width` wide.
fn rows(shapes: &[f32], width: f32) -> Vec<Range<f32>> {
    let mut top = SPACE;
    let mut rows = Vec::with_capacity(shapes.len());
    for shape in shapes {
        let end = top + shape * width;
        rows.push(top..end);
        top = end + SPACE;
    }
    rows
}

impl Paper {
    pub fn new(backend: Arc<dyn Backend>) -> Self {
        Paper {
            backend,
            document: None,
            shapes: Vec::new(),
            now: 0,
            next: None,
            drawn: Vec::new(),
            drawing: BTreeSet::new(),
            failed: BTreeSet::new(),
            place: None,
            zoom: FIT,
            screen: Screen::Review,
            zooms: HashMap::new(),
            scroll: ScrollHandle::new(),
            pane: (0.0, 0.0),
            aim: None,
        }
    }

    /// Every screen has its own room for the pages, so its own zoom.
    pub fn enter(&mut self, screen: Screen, cx: &mut Context<Self>) {
        if self.screen != screen {
            self.zooms.insert(self.screen, self.zoom);
            self.zoom = self.zooms.get(&screen).copied().unwrap_or(FIT);
            self.screen = screen;
            cx.notify();
        }
    }

    /// Nearly a screen up or down.
    pub fn page_key(&mut self, up: bool, cx: &mut Context<Self>) {
        let step = self.pane.1 * if up { 0.9 } else { -0.9 };
        let end = rows(&self.shapes, self.width())
            .last()
            .map_or(0.0, |r| r.end)
            + SPACE;
        let offset = self.scroll.offset();
        let least = (self.pane.1 - end).min(0.0);
        let y = (f32::from(offset.y) + step).clamp(least, 0.0);
        self.scroll.set_offset(point(offset.x, px(y)));
        cx.notify();
    }

    /// Shows a document, from the top or at a place.
    pub fn show(
        &mut self,
        id: InvoiceId,
        place: Option<(usize, Area)>,
        top: bool,
        next: Option<InvoiceId>,
        cx: &mut Context<Self>,
    ) {
        self.place = place;
        let failed = self.failed.iter().any(|(document, _)| *document == id);
        if self.document != Some(id) || (top && failed && self.shapes.is_empty()) {
            // Opened again, it gets another try.
            self.failed.retain(|(document, _)| *document != id);
            self.document = Some(id);
            self.shapes.clear();
            self.now = 0;
            self.aim = Some(Aim::Page(0));
            self.next = next;
            // Nothing is known about it yet but this.
            self.load((id, place.map_or(0, |(page, _)| page)), cx);
        } else if self.shapes.is_empty() {
            if failed {
                cx.emit(Said::Opened(None));
            }
        } else {
            cx.emit(Said::Opened(Some(self.shapes.len())));
            cx.emit(Said::Turned(self.now));
        }
        self.say_zoom(cx);
        if top {
            self.aim = Some(Aim::Page(0));
        }
        if place.is_some() {
            self.aim = Some(Aim::Place);
        }
        cx.notify();
    }

    /// The top of a page.
    pub fn turn(&mut self, page: usize, cx: &mut Context<Self>) {
        self.aim = Some(Aim::Page(page));
        cx.notify();
    }

    pub fn zoom(&mut self, zoom: Zoom, cx: &mut Context<Self>) {
        let zoom = match zoom {
            Zoom::Out => self.zoom.saturating_sub(1),
            Zoom::In => (self.zoom + 1).min(ZOOMS.len() - 1),
            Zoom::Fit => FIT,
        };
        if zoom != self.zoom {
            self.keep_middle();
            self.zoom = zoom;
            self.say_zoom(cx);
            cx.notify();
        }
    }

    fn say_zoom(&self, cx: &mut Context<Self>) {
        cx.emit(Said::Zoomed {
            out: self.zoom > 0,
            more: self.zoom + 1 < ZOOMS.len(),
            fit: self.zoom != FIT,
        });
    }

    /// Lets every page go: other data is open.
    pub fn clear(&mut self, cx: &mut Context<Self>) {
        self.document = None;
        self.next = None;
        self.shapes.clear();
        self.failed.clear();
        for old in self.drawn.drain(..) {
            cx.drop_image(old.picture, None);
        }
        cx.notify();
    }

    fn load(&mut self, page: (InvoiceId, usize), cx: &mut Context<Self>) {
        if let Some(there) = self.drawn.iter().find(|d| d.page == page) {
            let shapes = there.shapes.clone();
            self.arrived(page, Ok(shapes), cx);
            return;
        }
        if self.failed.contains(&page) || !self.drawing.insert(page) {
            return;
        }
        let backend = self.backend.clone();
        let work = cx.background_spawn(async move {
            let Page { png, shapes } = backend.page(page.0, page.1)?;
            let failed = || UserError::new("PDF kann nicht angezeigt werden.");
            Ok((decode(&png).ok_or_else(failed)?, shapes))
        });
        cx.spawn(async move |this, cx| {
            let result = work.await;
            let _ = this.update(cx, |this, cx| {
                this.drawing.remove(&page);
                let result = result.map(|(picture, shapes)| {
                    this.keep(
                        Drawn {
                            page,
                            picture,
                            shapes: shapes.clone(),
                        },
                        cx,
                    );
                    shapes
                });
                this.arrived(page, result, cx);
            });
        })
        .detach();
    }

    fn keep(&mut self, drawn: Drawn, cx: &mut Context<Self>) {
        self.drawn.push(drawn);
        while self.drawn.len() > KEPT {
            // The furthest from what is on show, the oldest first.
            let far = |d: &Drawn| match Some(d.page.0) == self.document {
                true => d.page.1.abs_diff(self.now),
                false => usize::MAX,
            };
            let furthest = self.drawn.iter().map(far).max();
            let Some(old) = self.drawn.iter().position(|d| Some(far(d)) == furthest) else {
                return;
            };
            cx.drop_image(self.drawn.remove(old).picture, None);
        }
    }

    fn arrived(
        &mut self,
        page: (InvoiceId, usize),
        result: Result<Vec<f32>, UserError>,
        cx: &mut Context<Self>,
    ) {
        if result.is_err() {
            self.failed.insert(page);
        }
        if self.document != Some(page.0) {
            return;
        }
        if self.shapes.is_empty() {
            match result {
                Ok(shapes) => {
                    cx.emit(Said::Opened(Some(shapes.len())));
                    self.shapes = shapes;
                }
                Err(_) => cx.emit(Said::Opened(None)),
            }
        }
        cx.notify();
        // While the person reads this one.
        if let Some(next) = self.next.take() {
            self.load((next, 0), cx);
        }
    }

    fn width(&self) -> f32 {
        (self.pane.0 * ZOOMS[self.zoom] - 2.0 * SPACE).max(1.0)
    }

    /// What is in the middle now stays there although the size changes.
    fn keep_middle(&mut self) {
        if self.aim.is_some() || self.shapes.is_empty() {
            return;
        }
        let width = self.width();
        let rows = rows(&self.shapes, width);
        let offset = self.scroll.offset();
        let y = self.pane.1 / 2.0 - f32::from(offset.y);
        let x = self.pane.0 / 2.0 - f32::from(offset.x);
        let page = page_at(&rows, y);
        let row = &rows[page];
        let down = (y - row.start) / (row.end - row.start).max(1.0);
        let across = if self.zoom > FIT {
            (x - SPACE) / width
        } else {
            0.5
        };
        self.aim = Some(Aim::Middle(page, down, across));
    }

    /// Scrolls to where it is asked to; does nothing until there is
    /// something to scroll.
    fn follow(&mut self, rows: &[Range<f32>], width: f32) {
        let (wide, high) = self.pane;
        let Some(aim) = self.aim.take() else {
            return;
        };
        let offset = self.scroll.offset();
        let (mut x, mut y) = (-f32::from(offset.x), -f32::from(offset.y));
        match aim {
            Aim::Page(page) => {
                let row = &rows[page.min(rows.len() - 1)];
                (x, y) = (0.0, row.start - SPACE);
            }
            Aim::Middle(page, down, across) => {
                let row = &rows[page.min(rows.len() - 1)];
                y = row.start + down * (row.end - row.start) - high / 2.0;
                x = SPACE + across * width - wide / 2.0;
            }
            Aim::Place => {
                let Some((row, p)) = self.place.and_then(|(n, p)| Some((rows.get(n)?, p))) else {
                    return;
                };
                let height = row.end - row.start;
                let across = SPACE + p.x * width..SPACE + p.right() * width;
                let down = row.start + p.y * height..row.start + p.bottom() * height;
                let hidden = |r: &Range<f32>, at: f32, room: f32| {
                    r.start < at + SPACE || r.end > at + room - SPACE
                };
                if hidden(&across, x, wide) {
                    x = (across.start + across.end - wide) / 2.0;
                }
                if hidden(&down, y, high) {
                    y = (down.start + down.end - high) / 2.0;
                }
            }
        }
        let end = rows.last().map_or(0.0, |r| r.end) + SPACE;
        x = x.clamp(0.0, (width + 2.0 * SPACE - wide).max(0.0));
        y = y.clamp(0.0, (end - high).max(0.0));
        self.scroll.set_offset(point(px(-x), px(-y)));
    }

    /// One page, white until it is drawn.
    fn page(&self, id: InvoiceId, page: usize) -> Div {
        let shape = self.shapes[page];
        let drawn = self.drawn.iter().find(|d| d.page == (id, page));
        let frame = self.place.filter(|(p, _)| *p == page).map(|(_, p)| {
            // A little room between the letters and the line.
            let (across, down) = (0.007, 0.007 / shape);
            div()
                .absolute()
                .left(relative(p.x - across))
                .top(relative(p.y - down))
                .w(relative(p.w + 2.0 * across))
                .h(relative(p.h + 2.0 * down))
                // The theme's light primary: the page is white in the dark,
                // too.
                .bg(rgba(0x08665d1f))
                .border_2()
                .border_color(rgb(0x08665d))
                .rounded(px(3.0))
        });
        div()
            .relative()
            .size_full()
            .bg(rgb(0xffffff))
            .shadow_sm()
            .children(drawn.map(|d| {
                img(ImageSource::Render(d.picture.clone()))
                    .size_full()
                    .object_fit(ObjectFit::Fill)
            }))
            .children(frame)
    }

    /// Measures the room there is, every time it is painted.
    fn measure(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let (this, before) = (cx.entity().downgrade(), self.pane);
        canvas(
            move |bounds, _, cx| {
                let pane = (f32::from(bounds.size.width), f32::from(bounds.size.height));
                if (pane.0 - before.0).abs() + (pane.1 - before.1).abs() > 0.5 {
                    cx.defer(move |cx| {
                        let _ = this.update(cx, |this, cx| {
                            this.keep_middle();
                            this.pane = pane;
                            cx.notify();
                        });
                    });
                }
            },
            |_, (), _, _| {},
        )
        .absolute()
        .size_full()
    }
}

/// The page at a height, or the nearest.
fn page_at(rows: &[Range<f32>], y: f32) -> usize {
    let after = rows.iter().position(|r| y < r.end + SPACE);
    after.unwrap_or(rows.len().saturating_sub(1))
}

impl Render for Paper {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let width = self.width();
        let rows = rows(&self.shapes, width);
        let mut pages = Vec::new();
        if let Some(id) = self.document
            && !rows.is_empty()
            && self.pane.1 > 1.0
        {
            self.follow(&rows, width);
            let top = -f32::from(self.scroll.offset().y);
            let high = self.pane.1;
            let now = page_at(&rows, top + high / 2.0);
            if now != self.now {
                self.now = now;
                cx.emit(Said::Turned(now));
            }
            // One screen ahead, both ways.
            let near = |r: &Range<f32>| r.end > top - high && r.start < top + 2.0 * high;
            let near: Vec<usize> = (0..rows.len()).filter(|n| near(&rows[*n])).collect();
            for page in near {
                if !self.drawn.iter().any(|d| d.page == (id, page)) {
                    self.load((id, page), cx);
                }
                let row = &rows[page];
                pages.push(
                    div()
                        .absolute()
                        .top(px(row.start))
                        .left(px(SPACE))
                        .w(px(width))
                        .h(px(row.end - row.start))
                        .child(self.page(id, page)),
                );
            }
        }
        let end = rows.last().map_or(0.0, |r| r.end + SPACE);
        // Narrower than the room there is: in the middle.
        let side = ((self.pane.0 - width) / 2.0 - SPACE).max(0.0);
        div().relative().size_full().child(self.measure(cx)).child(
            div()
                .id("papier")
                .size_full()
                .overflow_scroll()
                .track_scroll(&self.scroll)
                .child(
                    div()
                        .relative()
                        .ml(px(side))
                        .w(px(width + 2.0 * SPACE))
                        .h(px(end))
                        .children(pages),
                ),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pages_lie_below_each_other() {
        let rows = rows(&[1.5, 0.5], 100.0);
        assert_eq!(rows, [16.0..166.0, 182.0..232.0]);
        assert_eq!(page_at(&rows, 0.0), 0);
        assert_eq!(page_at(&rows, 181.0), 0);
        assert_eq!(page_at(&rows, 200.0), 1);
        assert_eq!(page_at(&rows, 900.0), 1);
        assert_eq!(page_at(&[], 5.0), 0);
    }

    #[test]
    fn a_broken_picture_is_no_picture() {
        assert!(decode(b"\x89PNG\r\n\x1a\nnothing").is_none());
    }
}
