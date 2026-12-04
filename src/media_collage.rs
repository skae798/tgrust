use std::cell::RefCell;

use adw::prelude::*;
use gtk::{glib, graphene};

const GAP: i32 = 2;
const MIN_WIDTH: i32 = 160;
const NATURAL_WIDTH: i32 = 480;

#[derive(Clone, Copy, Debug)]
struct Tile {
    x: i32,
    y: i32,
    width: i32,
    height: i32,
}

// The partition depends only on message metadata, never downloaded thumbnails.
fn layout(aspects: &[f64], width: i32) -> Vec<Tile> {
    let width = width.max(16);
    let aspects: Vec<_> = aspects
        .iter()
        .map(|ratio| {
            if ratio.is_finite() {
                ratio.clamp(0.6, 1.8)
            } else {
                1.0
            }
        })
        .collect();
    if aspects.len() == 3 && aspects[0] < 1.0 {
        let stack_ratio = 1.0 / (1.0 / aspects[1] + 1.0 / aspects[2]);
        let height = ((f64::from(width - GAP) / (aspects[0] + stack_ratio)).round() as i32)
            .clamp(width / 2, width);
        let left =
            ((f64::from(height) * aspects[0]).round() as i32).clamp(width / 3, width * 2 / 3);
        let right = width - GAP - left;
        let top = ((f64::from(height - GAP) * aspects[2] / (aspects[1] + aspects[2])).round()
            as i32)
            .clamp(1, height - GAP - 1);
        return vec![
            Tile {
                x: 0,
                y: 0,
                width: left,
                height,
            },
            Tile {
                x: left + GAP,
                y: 0,
                width: right,
                height: top,
            },
            Tile {
                x: left + GAP,
                y: top + GAP,
                width: right,
                height: height - top - GAP,
            },
        ];
    }
    // Balanced rows of two/three avoid an empty final cell for odd albums.
    let mut rows = Vec::new();
    let mut left = aspects.len();
    while left > 0 {
        let count = if left <= 3 {
            left
        } else if left == 4 || left == 7 || left == 10 {
            2
        } else {
            3
        };
        rows.push(count);
        left -= count;
    }
    let mut tiles = Vec::with_capacity(aspects.len());
    let mut offset = 0;
    let mut y = 0;
    for count in rows {
        let row = &aspects[offset..offset + count];
        let available = width - GAP * (count as i32 - 1);
        let sum: f64 = row.iter().sum();
        let height = ((f64::from(available) / sum).round() as i32)
            .clamp((width / 5).max(1), (width * 3 / 4).max(1));
        let mut x = 0;
        let mut cumulative = 0.0;
        for (column, ratio) in row.iter().enumerate() {
            cumulative += ratio;
            let right = if column + 1 == count {
                width
            } else {
                (f64::from(available) * cumulative / sum).round() as i32 + GAP * column as i32
            };
            tiles.push(Tile {
                x,
                y,
                width: (right - x).max(1),
                height,
            });
            x = right + GAP;
        }
        offset += count;
        y += height + GAP;
    }
    tiles
}

mod imp {
    use super::*;
    use gtk::subclass::prelude::*;

    #[derive(Default)]
    pub struct Collage {
        pub children: RefCell<Vec<(gtk::Widget, f64)>>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for Collage {
        const NAME: &'static str = "TgrustMediaCollage";
        type Type = super::MediaCollage;
        type ParentType = gtk::Widget;
    }

    impl ObjectImpl for Collage {
        fn dispose(&self) {
            for (child, _) in self.children.take() {
                child.unparent();
            }
        }
    }

    impl WidgetImpl for Collage {
        fn request_mode(&self) -> gtk::SizeRequestMode {
            gtk::SizeRequestMode::HeightForWidth
        }

        fn measure(&self, orientation: gtk::Orientation, for_size: i32) -> (i32, i32, i32, i32) {
            if orientation == gtk::Orientation::Horizontal {
                return (MIN_WIDTH, NATURAL_WIDTH, -1, -1);
            }
            let aspects: Vec<_> = self
                .children
                .borrow()
                .iter()
                .map(|(_, ratio)| *ratio)
                .collect();
            let height_for_width = |width| {
                layout(&aspects, width)
                    .iter()
                    .map(|tile| tile.y + tile.height)
                    .max()
                    .unwrap_or(0)
            };
            if for_size < 0 {
                // A compact album needs less height than one at natural width.
                // Do not turn the natural height into an unconditional minimum.
                return (
                    height_for_width(MIN_WIDTH),
                    height_for_width(NATURAL_WIDTH),
                    -1,
                    -1,
                );
            }
            let height = height_for_width(for_size);
            (height, height, -1, -1)
        }

        fn size_allocate(&self, width: i32, _: i32, _: i32) {
            let children = self.children.borrow();
            let aspects: Vec<_> = children.iter().map(|(_, ratio)| *ratio).collect();
            for ((child, _), tile) in children.iter().zip(layout(&aspects, width)) {
                child.allocate(
                    tile.width,
                    tile.height,
                    -1,
                    Some(
                        gtk::gsk::Transform::new()
                            .translate(&graphene::Point::new(tile.x as f32, tile.y as f32)),
                    ),
                );
            }
        }

        fn focus(&self, direction: gtk::DirectionType) -> bool {
            if !matches!(
                direction,
                gtk::DirectionType::TabForward | gtk::DirectionType::TabBackward
            ) {
                return self.parent_focus(direction);
            }
            // GTK's spatial order puts the top-right cell before a spanning
            // portrait's centre. Tab follows message order instead.
            let children = self.children.borrow().clone();
            let focused = self
                .obj()
                .root()
                .and_then(|root| gtk::prelude::RootExt::focus(&root));
            let current = focused.and_then(|focused| {
                children
                    .iter()
                    .position(|(child, _)| focused == *child || focused.is_ancestor(child))
            });
            let indices: Box<dyn Iterator<Item = usize>> =
                if direction == gtk::DirectionType::TabForward {
                    Box::new(current.map_or(0, |index| index + 1)..children.len())
                } else {
                    Box::new((0..current.unwrap_or(children.len())).rev())
                };
            for index in indices {
                if children[index].0.child_focus(direction) {
                    return true;
                }
            }
            false
        }

        fn snapshot(&self, snapshot: &gtk::Snapshot) {
            for (child, _) in self.children.borrow().iter() {
                self.obj().snapshot_child(child, snapshot);
            }
        }
    }
}

glib::wrapper! {
    pub struct MediaCollage(ObjectSubclass<imp::Collage>) @extends gtk::Widget,
        @implements gtk::Accessible, gtk::Buildable, gtk::ConstraintTarget;
}

impl MediaCollage {
    pub fn new(items: impl IntoIterator<Item = (gtk::Widget, Option<(i32, i32)>)>) -> Self {
        use glib::subclass::prelude::ObjectSubclassIsExt;
        let collage: Self = glib::Object::new();
        collage.set_widget_name("media-collage");
        collage.add_css_class("media-collage");
        collage.set_overflow(gtk::Overflow::Hidden);
        for (child, dimensions) in items {
            child.set_halign(gtk::Align::Fill);
            child.set_valign(gtk::Align::Fill);
            child.set_hexpand(true);
            child.set_vexpand(true);
            child.add_css_class("collage-tile");
            child.set_overflow(gtk::Overflow::Hidden);
            child.set_parent(&collage);
            let ratio = dimensions
                .filter(|(w, h)| *w > 0 && *h > 0)
                .map_or(1.0, |(w, h)| f64::from(w) / f64::from(h));
            collage.imp().children.borrow_mut().push((child, ratio));
        }
        collage
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[ignore = "requires an isolated graphical display"]
    fn unconstrained_minimum_allows_compact_albums() {
        gtk::test_synced(|| {
            for count in 2..=10 {
                let collage = MediaCollage::new((0..count).map(|index| {
                    let button = gtk::Button::with_label("Вложение");
                    let dimensions = if index % 3 == 0 {
                        (600, 1000)
                    } else {
                        (1600, 900)
                    };
                    (button.upcast(), Some(dimensions))
                }));
                let (minimum_width, natural_width, _, _) =
                    collage.measure(gtk::Orientation::Horizontal, -1);
                let (minimum_height, natural_height, _, _) =
                    collage.measure(gtk::Orientation::Vertical, -1);
                assert!(natural_height >= minimum_height);
                for width in [minimum_width, 240, 360, natural_width] {
                    let (height, _, _, _) = collage.measure(gtk::Orientation::Vertical, width);
                    assert!(
                        minimum_height <= height,
                        "Album of {count} items needs {height}px at width {width}, but its unconstrained minimum forces {minimum_height}px"
                    );
                }
            }
        });
    }
}
