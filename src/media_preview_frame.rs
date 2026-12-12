use std::cell::{Cell, RefCell};

use adw::prelude::*;
use gtk::glib;

const MAX_WIDTH: i32 = 400;
const MAX_HEIGHT: i32 = 440;
const FALLBACK_HEIGHT: i32 = 250;

fn aspect(dimensions: Option<(i32, i32)>) -> f64 {
    dimensions
        .filter(|(width, height)| *width > 0 && *height > 0)
        .map_or(
            f64::from(MAX_WIDTH) / f64::from(FALLBACK_HEIGHT),
            |(width, height)| (f64::from(width) / f64::from(height)).clamp(0.25, 4.0),
        )
}

fn natural_width(aspect: f64) -> i32 {
    f64::from(MAX_WIDTH)
        .min(f64::from(MAX_HEIGHT) * aspect)
        .round() as i32
}

fn height_for_width(aspect: f64, width: i32) -> i32 {
    (f64::from(width.clamp(1, natural_width(aspect))) / aspect)
        .round()
        .clamp(1.0, f64::from(MAX_HEIGHT)) as i32
}

mod imp {
    use super::*;
    use gtk::subclass::prelude::*;

    pub struct PreviewFrame {
        pub child: RefCell<Option<gtk::Widget>>,
        pub aspect: Cell<f64>,
    }

    impl Default for PreviewFrame {
        fn default() -> Self {
            Self {
                child: RefCell::new(None),
                aspect: Cell::new(super::aspect(None)),
            }
        }
    }

    #[glib::object_subclass]
    impl ObjectSubclass for PreviewFrame {
        const NAME: &'static str = "TgrustMediaPreviewFrame";
        type Type = super::MediaPreviewFrame;
        type ParentType = gtk::Widget;
    }

    impl ObjectImpl for PreviewFrame {
        fn dispose(&self) {
            if let Some(child) = self.child.take() {
                child.unparent();
            }
        }
    }

    impl WidgetImpl for PreviewFrame {
        fn request_mode(&self) -> gtk::SizeRequestMode {
            gtk::SizeRequestMode::HeightForWidth
        }

        fn measure(&self, orientation: gtk::Orientation, for_size: i32) -> (i32, i32, i32, i32) {
            let aspect = self.aspect.get();
            let width = natural_width(aspect);
            if orientation == gtk::Orientation::Horizontal {
                return (width.min(64), width, -1, -1);
            }
            // Downloaded textures never participate in the frame's requisition.
            if for_size < 0 {
                // GTK also queries the opposite request direction before a
                // width is known. Do not turn natural height into a minimum.
                return (
                    height_for_width(aspect, width.min(64)),
                    height_for_width(aspect, width),
                    -1,
                    -1,
                );
            }
            let height = height_for_width(aspect, for_size);
            (height, height, -1, -1)
        }

        fn size_allocate(&self, width: i32, height: i32, _: i32) {
            if let Some(child) = self.child.borrow().as_ref() {
                let aspect = self.aspect.get();
                let width = width.max(0).min(natural_width(aspect));
                let height = height.max(0).min(height_for_width(aspect, width));
                child.allocate(width, height, -1, None);
            }
        }

        fn snapshot(&self, snapshot: &gtk::Snapshot) {
            if let Some(child) = self.child.borrow().as_ref() {
                self.obj().snapshot_child(child, snapshot);
            }
        }
    }
}

glib::wrapper! {
    pub struct MediaPreviewFrame(ObjectSubclass<imp::PreviewFrame>) @extends gtk::Widget,
        @implements gtk::Accessible, gtk::Buildable, gtk::ConstraintTarget;
}

impl MediaPreviewFrame {
    pub fn new(child: &impl IsA<gtk::Widget>, dimensions: Option<(i32, i32)>) -> Self {
        use glib::subclass::prelude::ObjectSubclassIsExt;
        let frame: Self = glib::Object::new();
        frame.imp().aspect.set(aspect(dimensions));
        frame.set_widget_name("media-preview-frame");
        frame.set_halign(gtk::Align::Start);
        frame.set_vexpand(false);
        frame.set_overflow(gtk::Overflow::Hidden);
        let child = child.as_ref().clone();
        child.set_parent(&frame);
        frame.imp().child.replace(Some(child));
        frame
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[ignore = "requires an isolated graphical display"]
    fn unconstrained_minimum_allows_the_frame_to_shrink_to_its_minimum_width() {
        gtk::test_synced(|| {
            let child = gtk::Picture::new();
            let frame = MediaPreviewFrame::new(&child, Some((96, 64)));
            let (minimum_width, _, _, _) = frame.measure(gtk::Orientation::Horizontal, -1);
            let (minimum_height, _, _, _) = frame.measure(gtk::Orientation::Vertical, -1);
            let (height_at_minimum_width, _, _, _) =
                frame.measure(gtk::Orientation::Vertical, minimum_width);
            assert!(
                minimum_height <= height_at_minimum_width,
                "Unconstrained minimum {minimum_height} prevents allocation at the valid minimum width {minimum_width}, height {height_at_minimum_width}"
            );
        });
    }

    #[test]
    fn metadata_reserves_the_same_bounded_box_as_scaled_thumbnails() {
        for (dimensions, expected) in [
            ((260, 520), (220, 440)),
            ((520, 260), (400, 200)),
            ((900, 900), (400, 400)),
            ((253, 1000), (111, 439)),
        ] {
            let aspect = aspect(Some(dimensions));
            let width = natural_width(aspect);
            assert_eq!((width, height_for_width(aspect, width)), expected);
            for available in [1, 48, 80, 160, 264, 900] {
                let height = height_for_width(aspect, available);
                assert!((1..=MAX_HEIGHT).contains(&height));
                assert!(height <= height_for_width(aspect, width));
            }
        }
    }

    #[test]
    fn missing_invalid_and_extreme_dimensions_keep_a_finite_usable_frame() {
        for dimensions in [
            None,
            Some((0, 1)),
            Some((1, 0)),
            Some((-10, 20)),
            Some((i32::MIN, i32::MAX)),
        ] {
            let aspect = aspect(dimensions);
            assert_eq!(
                (natural_width(aspect), height_for_width(aspect, MAX_WIDTH)),
                (MAX_WIDTH, FALLBACK_HEIGHT)
            );
        }
        for dimensions in [(1, i32::MAX), (i32::MAX, 1)] {
            let aspect = aspect(Some(dimensions));
            assert!(aspect.is_finite());
            assert!((48..=MAX_WIDTH).contains(&natural_width(aspect)));
            assert!((1..=MAX_HEIGHT).contains(&height_for_width(aspect, MAX_WIDTH)));
        }
    }
}
