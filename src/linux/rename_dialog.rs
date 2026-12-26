use gtk::prelude::*;

/// Shows a dark-themed GTK3 modal rename/input dialog near the mouse cursor.
pub fn prompt_rename(parent: Option<&gtk::Window>, title: &str, initial: &str) -> Option<String> {
    let dialog = gtk::Dialog::with_buttons(
        Some(title),
        parent,
        gtk::DialogFlags::MODAL | gtk::DialogFlags::DESTROY_WITH_PARENT,
        &[
            ("Cancel", gtk::ResponseType::Cancel),
            ("Save", gtk::ResponseType::Ok),
        ],
    );
    dialog.set_default_response(gtk::ResponseType::Ok);
    dialog.set_default_size(340, 110);
    dialog.set_resizable(false);
    dialog.set_keep_above(true);
    dialog.set_position(gtk::WindowPosition::Mouse);

    let content = dialog.content_area();
    content.set_margin_top(12);
    content.set_margin_bottom(8);
    content.set_margin_start(14);
    content.set_margin_end(14);
    content.set_spacing(8);

    let entry = gtk::Entry::new();
    entry.set_text(initial);
    entry.set_activates_default(true);
    entry.select_region(0, -1);
    content.pack_start(&entry, false, false, 0);

    dialog.show_all();
    entry.grab_focus();

    let result = if dialog.run() == gtk::ResponseType::Ok {
        let text = entry.text().trim().to_string();
        if text.is_empty() {
            None
        } else {
            Some(text)
        }
    } else {
        None
    };

    dialog.close();
    result
}
