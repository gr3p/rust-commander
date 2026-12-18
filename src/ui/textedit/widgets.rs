// The shortcut bar and the line number gutter of the nano-style editor.

use std::cell::{Cell, RefCell};

use relm4::gtk;
use relm4::gtk::glib;
use relm4::gtk::prelude::*;
use relm4::gtk::subclass::prelude::*;

const PAD: i32 = 6;

mod imp {
    use super::*;

    // Columns of one or two shortcuts. Like nano, the columns that do not fit are left out.
    #[derive(Default)]
    pub struct KeyBar {
        pub columns: RefCell<Vec<(gtk::Widget, Option<gtk::Widget>)>>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for KeyBar {
        const NAME: &'static str = "RustCommanderKeyBar";
        type Type = super::KeyBar;
        type ParentType = gtk::Widget;

        fn class_init(klass: &mut Self::Class) {
            klass.set_css_name("keybar");
        }
    }

    impl ObjectImpl for KeyBar {
        fn dispose(&self) {
            for (top, bottom) in self.columns.take() {
                top.unparent();
                if let Some(bottom) = bottom {
                    bottom.unparent();
                }
            }
        }
    }

    impl KeyBar {
        // The widest shortcut, and the height of the top and the bottom row.
        fn cells(&self) -> (i32, i32, i32) {
            let (mut wide, mut top_h, mut bottom_h) = (0, 0, 0);
            for (top, bottom) in self.columns.borrow().iter() {
                wide = wide.max(top.measure(gtk::Orientation::Horizontal, -1).1);
                top_h = top_h.max(top.measure(gtk::Orientation::Vertical, -1).1);
                if let Some(bottom) = bottom {
                    wide = wide.max(bottom.measure(gtk::Orientation::Horizontal, -1).1);
                    bottom_h = bottom_h.max(bottom.measure(gtk::Orientation::Vertical, -1).1);
                }
            }
            (wide, top_h, bottom_h)
        }
    }

    impl WidgetImpl for KeyBar {
        fn measure(&self, orientation: gtk::Orientation, _for_size: i32) -> (i32, i32, i32, i32) {
            let (wide, top_h, bottom_h) = self.cells();
            if orientation == gtk::Orientation::Horizontal {
                // Never wider than a few columns asks for, so the bar does not widen the window.
                let count = self.columns.borrow().len().min(4) as i32;
                (0, wide * count, -1, -1)
            } else {
                (top_h + bottom_h, top_h + bottom_h, -1, -1)
            }
        }

        fn size_allocate(&self, width: i32, _height: i32, _baseline: i32) {
            let (wide, top_h, bottom_h) = self.cells();
            let columns = self.columns.borrow();
            if columns.is_empty() {
                return;
            }
            let all = columns.len() as i32;
            let fit = if wide > 0 { (width / wide).clamp(1, all) } else { all };
            let each = width / fit;
            for (n, (top, bottom)) in columns.iter().enumerate() {
                let shown = (n as i32) < fit;
                top.set_child_visible(shown);
                if let Some(bottom) = bottom {
                    bottom.set_child_visible(shown);
                }
                if !shown {
                    continue;
                }
                let x = n as i32 * each;
                top.size_allocate(&gtk::Allocation::new(x, 0, each, top_h), -1);
                if let Some(bottom) = bottom {
                    bottom.size_allocate(&gtk::Allocation::new(x, top_h, each, bottom_h), -1);
                }
            }
        }
    }

    // Line numbers left of a text view, drawn for the visible lines only.
    #[derive(Default)]
    pub struct Gutter {
        pub view: glib::WeakRef<gtk::TextView>,
        pub digits: Cell<usize>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for Gutter {
        const NAME: &'static str = "RustCommanderGutter";
        type Type = super::Gutter;
        type ParentType = gtk::Widget;

        fn class_init(klass: &mut Self::Class) {
            klass.set_css_name("linenumbers");
        }
    }

    impl ObjectImpl for Gutter {}

    impl WidgetImpl for Gutter {
        fn measure(&self, orientation: gtk::Orientation, _for_size: i32) -> (i32, i32, i32, i32) {
            if orientation == gtk::Orientation::Vertical {
                return (0, 0, -1, -1);
            }
            let digit = self.obj().create_pango_layout(Some("0")).pixel_size().0;
            let width = digit * self.digits.get().max(2) as i32 + 2 * PAD;
            (width, width, -1, -1)
        }

        fn snapshot(&self, snapshot: &gtk::Snapshot) {
            let Some(view) = self.view.upgrade() else { return };
            let gutter = self.obj();
            let buffer = view.buffer();
            let palette = rust_commander::theme::current();
            let color = |text: &str| gtk::gdk::RGBA::parse(text).unwrap_or(gtk::gdk::RGBA::BLACK);
            let (dim, bright) = (color(&palette.dim), color(&palette.bright));
            let current = buffer.iter_at_mark(&buffer.get_insert()).line();
            let seen = view.visible_rect();
            let (mut line, _) = view.line_at_y(seen.y());
            let width = gutter.width();
            loop {
                let (y, _) = view.line_yrange(&line);
                if y > seen.y() + seen.height() {
                    break;
                }
                let (_, top) = view.buffer_to_window_coords(gtk::TextWindowType::Left, 0, y);
                let layout = gutter.create_pango_layout(Some(&(line.line() + 1).to_string()));
                let text_w = layout.pixel_size().0;
                snapshot.save();
                snapshot.translate(&gtk::graphene::Point::new((width - text_w - PAD) as f32, top as f32));
                snapshot.append_layout(&layout, if line.line() == current { &bright } else { &dim });
                snapshot.restore();
                if !line.forward_line() {
                    break;
                }
            }
        }
    }
}

glib::wrapper! {
    pub struct KeyBar(ObjectSubclass<imp::KeyBar>) @extends gtk::Widget, @implements gtk::Accessible, gtk::Buildable, gtk::ConstraintTarget;
}

impl KeyBar {
    pub fn new() -> Self {
        glib::Object::new()
    }

    pub fn set_columns(&self, columns: Vec<(gtk::Widget, Option<gtk::Widget>)>) {
        for (top, bottom) in self.imp().columns.take() {
            top.unparent();
            if let Some(bottom) = bottom {
                bottom.unparent();
            }
        }
        for (top, bottom) in &columns {
            top.set_parent(self);
            if let Some(bottom) = bottom {
                bottom.set_parent(self);
            }
        }
        self.imp().columns.replace(columns);
        self.queue_resize();
    }
}

glib::wrapper! {
    pub struct Gutter(ObjectSubclass<imp::Gutter>) @extends gtk::Widget, @implements gtk::Accessible, gtk::Buildable, gtk::ConstraintTarget;
}

impl Gutter {
    // Shown with `TextView::set_gutter`. Scrolling redraws it, since the view does not.
    pub fn new(view: &gtk::TextView) -> Self {
        let gutter: Self = glib::Object::new();
        gutter.imp().view.set(Some(view));
        let hook = |view: &gtk::TextView, gutter: &Gutter| {
            if let Some(adjustment) = view.vadjustment() {
                let weak = gutter.downgrade();
                adjustment.connect_value_changed(move |_| {
                    if let Some(gutter) = weak.upgrade() {
                        gutter.queue_draw();
                    }
                });
            }
        };
        hook(view, &gutter);
        let weak = gutter.downgrade();
        view.connect_vadjustment_notify(move |view| {
            if let Some(gutter) = weak.upgrade() {
                hook(view, &gutter);
            }
        });
        gutter
    }

    // After the text or the cursor changed: wider for more digits, and drawn again.
    pub fn refresh(&self) {
        let Some(view) = self.imp().view.upgrade() else { return };
        let digits = view.buffer().line_count().max(1).to_string().len();
        if digits != self.imp().digits.replace(digits) {
            self.queue_resize();
        }
        self.queue_draw();
    }
}
