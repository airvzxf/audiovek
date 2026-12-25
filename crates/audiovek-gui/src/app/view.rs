//! Top-level widget assembly.
//!
//! The window layout uses `AdwToolbarView`:
//!   - Top bar: HeaderBar with device switcher, title, theme toggle, and menu.
//!   - Content: A clamped, scrollable view (`AdwClamp` inside `GtkScrolledWindow`)
//!     swapping between `OverviewPage` (the unified control center) and `MyBosePage` (laptop Bose manager).

use std::cell::RefCell;

use adw::prelude::*;
use gtk::glib;

use crate::app::model::{AppModel, AppMsg, Page};
use crate::app::widgets::{
    build_header_bar, busy_spinner, HeaderBarWidgets, MyBosePage, OverviewPage,
};

/// Closure type used by [`build_root`] so the caller can rebuild
/// the page content from anywhere (typically from the message
/// pump). We hand out a small struct that wraps the closure so
/// the lifetime story stays simple.
pub struct RenderHandle {
    rebuild: Box<dyn Fn()>,
    toasts: adw::ToastOverlay,
    /// The last message shown, which may be gone already.
    last_toast: RefCell<Option<adw::Toast>>,
}

impl RenderHandle {
    pub fn rebuild(&self) {
        (self.rebuild)();
    }

    /// Show `text` over the page for a few seconds, in place of the
    /// message before it.
    pub fn toast(&self, text: &str) {
        // A toast's own title is one line; the reason can be longer.
        let label = gtk::Label::new(Some(text));
        label.set_wrap(true);
        label.set_xalign(0.0);
        let toast = adw::Toast::new("");
        toast.set_custom_title(Some(&label));
        // `ToastOverlay::dismiss_all` needs libadwaita 1.7. Its own
        // statement, so that no borrow is alive while `dismiss` runs
        // its handlers.
        let old = self.last_toast.replace(Some(toast.clone()));
        if let Some(old) = old {
            old.dismiss();
        }
        self.toasts.add_toast(toast);
    }
}

/// Build the top-level widget, the page-content `GtkGrid` (used
/// only as a reference for size hints), and a `RenderHandle`
/// for swapping the active page in place.
pub fn build_root(
    app: &adw::Application,
    model: &AppModel,
    sender: &flume::Sender<AppMsg>,
    model_holder: &std::rc::Rc<std::cell::RefCell<AppModel>>,
) -> (gtk::Widget, gtk::Grid, RenderHandle) {
    let toolbar_view = adw::ToolbarView::new();
    toolbar_view.set_top_bar_style(adw::ToolbarStyle::Flat);

    let header_widgets = build_header_bar(model, sender);
    toolbar_view.add_top_bar(&header_widgets.container);

    let content_scroll = gtk::ScrolledWindow::new();
    content_scroll.set_hexpand(true);
    content_scroll.set_vexpand(true);
    content_scroll.set_vscrollbar_policy(gtk::PolicyType::Automatic);
    content_scroll.set_hscrollbar_policy(gtk::PolicyType::Never);

    let clamp = adw::Clamp::new();
    clamp.set_maximum_size(740);
    clamp.set_tightening_threshold(600);
    clamp.set_hexpand(true);
    clamp.set_vexpand(true);

    // One cell: a new page goes on top of the old one (see
    // `build_render_handle`).
    let content_box = gtk::Grid::new();
    content_box.set_margin_top(16);
    content_box.set_margin_bottom(28);
    content_box.set_margin_start(16);
    content_box.set_margin_end(16);
    content_box.set_hexpand(true);
    content_box.set_vexpand(true);

    content_box.attach(&render_active_page(model, sender), 0, 0, 1, 1);
    clamp.set_child(Some(&content_box));
    content_scroll.set_child(Some(&clamp));

    let toasts = adw::ToastOverlay::new();
    toasts.set_child(Some(&content_scroll));
    toolbar_view.set_content(Some(&toasts));

    let _ = app;

    let render_handle =
        build_render_handle(model_holder, sender, &content_box, header_widgets, toasts);

    (
        toolbar_view.upcast::<gtk::Widget>(),
        content_box,
        render_handle,
    )
}

/// Build the closure that swaps the active page in place.
fn build_render_handle(
    model_holder: &std::rc::Rc<std::cell::RefCell<AppModel>>,
    sender: &flume::Sender<AppMsg>,
    content_box: &gtk::Grid,
    header_widgets: HeaderBarWidgets,
    toasts: adw::ToastOverlay,
) -> RenderHandle {
    let model_weak = std::rc::Rc::downgrade(model_holder);
    let content_box_weak = content_box.downgrade();
    let sender = sender.clone();

    RenderHandle {
        toasts,
        last_toast: RefCell::new(None),
        rebuild: Box::new(move || {
            let content_box = match content_box_weak.upgrade() {
                Some(w) => w,
                None => return,
            };
            let model = match model_weak.upgrade() {
                Some(m) => m,
                None => return,
            };

            // Keep the scroll position: the new page has the same
            // layout, so the user stays where they were.
            let vadjustment = content_box
                .ancestor(gtk::ScrolledWindow::static_type())
                .and_downcast::<gtk::ScrolledWindow>()
                .map(|scroll| scroll.vadjustment());
            let scroll_value = vadjustment.as_ref().map(|adj| adj.value());

            // GTK sends a click to the widget it found under the
            // pointer at the last pointer motion, and looks again
            // only when that widget goes away. Removing the old page
            // first made it look while the new page had no size yet:
            // it found this grid, and a click on a button under a
            // pointer that had not moved since did nothing. So the new
            // page goes on top of the old one, in the same cell, and
            // the old one goes once the new one has its size.
            //
            // A page still waiting to replace the old one (two
            // rebuilds within a frame or two) goes now; the old one is
            // hidden, and goes when the new page has its size.
            let mut dropped = 0;
            let mut child = content_box.first_child().and_then(|c| c.next_sibling());
            while let Some(c) = child {
                child = c.next_sibling();
                content_box.remove(&c);
                dropped += 1;
            }
            if let Some(shown) = content_box.first_child() {
                shown.set_opacity(0.0);
            }
            let snapshot = model.borrow();
            let active_page = snapshot.current_page;
            let new_widget = render_active_page(&snapshot, &sender);
            content_box.attach(&new_widget, 0, 0, 1, 1);
            new_widget.add_tick_callback(|page, _| {
                if page.width() == 0 {
                    return glib::ControlFlow::Continue;
                }
                if let Some(grid) = page.parent().and_downcast::<gtk::Grid>() {
                    while let Some(old) = page.prev_sibling() {
                        grid.remove(&old);
                    }
                }
                glib::ControlFlow::Break
            });
            if let (Some(adj), Some(value)) = (vadjustment, scroll_value) {
                // The new page has no size until the next layout pass.
                glib::idle_add_local_once(move || adj.set_value(value));
            }

            // Update header bar controls
            header_widgets
                .back_btn
                .set_visible(active_page == Page::MyBose);
            header_widgets
                .device_switcher
                .set_visible(active_page == Page::Overview);
            header_widgets
                .window_title
                .set_subtitle(&active_page.subtitle());

            header_widgets
                .device_label
                .set_label(&crate::app::widgets::device_button_label(&snapshot));
            crate::app::widgets::fill_device_menu(
                &header_widgets.device_menu,
                &header_widgets.device_popover,
                &snapshot,
                &sender,
            );

            tracing::info!(
                target: "rebuild",
                "rebuild fired: appended page {}, dropped {dropped} pending",
                active_page.title()
            );

            let _ = glib::ControlFlow::Continue;
        }),
    }
}

/// Render the page that the model says is active.
pub fn render_active_page(model: &AppModel, sender: &flume::Sender<AppMsg>) -> gtk::Widget {
    let page = match model.current_page {
        Page::Overview => OverviewPage::render(model, sender),
        Page::MyBose => MyBosePage::render(model, sender),
    };
    if !model.device_busy {
        return page;
    }
    // A command is waiting for the device: say so, and keep every
    // control disabled until the answer arrives.
    let wrapper = gtk::Box::new(gtk::Orientation::Vertical, 12);
    let banner = gtk::Box::new(gtk::Orientation::Horizontal, 8);
    banner.set_halign(gtk::Align::Center);
    banner.append(&busy_spinner());
    banner.append(&gtk::Label::new(Some(&crate::t!("device-busy"))));
    wrapper.append(&banner);
    page.set_sensitive(false);
    wrapper.append(&page);
    wrapper.upcast()
}
