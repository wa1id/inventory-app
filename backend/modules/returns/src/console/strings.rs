//! Every word the returns pages of the console show, built like
//! `thuis_api::console::strings`: templates only read fields of
//! [`Strings`]; Dutch is a second instance and a line in [`for_locale`].
//!
//! Copy rules: buttons say what happens ("Print", "Fit", "Rotate",
//! "Actual size"); no technical words (no ZPL, dpi, points, crop, pdfium,
//! ids); money in euros as people write it; days in Europe/Brussels.

/// The returns pages' words in one language.
#[derive(Debug)]
pub struct Strings {
    pub nav: &'static str,
    pub returns_title: &'static str,
    pub returns_lead: &'static str,
    pub tab_returns: &'static str,
    pub tab_positions: &'static str,

    // Money waiting.
    pub money_waiting: &'static str,
    pub from_returns: fn(i64, i64) -> String,
    pub nothing_waiting: &'static str,

    // The list.
    pub show_label: &'static str,
    pub show_waiting: &'static str,
    pub show_all: &'static str,
    pub space_label: &'static str,
    pub all_spaces: &'static str,
    pub filter: &'static str,
    pub cases_heading: &'static str,
    pub col_return: &'static str,
    pub col_refund: &'static str,
    pub col_printed: &'static str,
    pub col_space: &'static str,
    pub no_waiting: &'static str,
    pub no_waiting_hint: &'static str,
    pub no_cases: &'static str,
    pub no_cases_hint: &'static str,
    pub amount_unknown: &'static str,
    pub not_printed: &'static str,
    pub received: &'static str,

    // Upload.
    pub add_return: &'static str,
    pub add_return_text: &'static str,
    pub drop_here: &'static str,
    pub for_space: &'static str,
    pub label_file: &'static str,
    pub upload: &'static str,
    pub uploading: &'static str,
    pub choose_space: &'static str,
    pub choose_file: &'static str,

    // The case page.
    pub back_to_returns: &'static str,
    pub label_heading: &'static str,
    pub label_alt: &'static str,
    pub no_label: &'static str,
    pub no_label_hint: &'static str,
    pub add_label_file: &'static str,
    pub change_position: &'static str,
    pub print: &'static str,
    pub print_again: &'static str,
    pub print_again_title: &'static str,
    pub printed_minutes_ago: fn(i64) -> String,
    pub send_again: &'static str,
    pub send_again_title: &'static str,
    pub sent_minutes_ago: fn(i64) -> String,
    pub printer_off: &'static str,
    pub computer_off: &'static str,
    pub printer_not_set_up: &'static str,
    pub printer_waits_hint: &'static str,
    pub printer_set_up_first: &'static str,
    pub no_print_permission: &'static str,
    pub last_print: &'static str,
    pub print_submitting: &'static str,
    pub print_queued: &'static str,
    pub print_sent: &'static str,
    pub print_printed: &'static str,
    pub print_failed: &'static str,
    pub print_expired: &'static str,
    pub print_cancelled: &'static str,
    pub warn_smaller: fn(f64) -> String,
    pub warn_blurry: &'static str,
    pub warn_outside: &'static str,
    pub warn_blank: &'static str,

    pub refund_heading: &'static str,
    pub field_refund_amount: &'static str,
    pub not_filled_in: &'static str,
    pub mark_received: &'static str,
    pub received_on: fn(&str) -> String,
    pub undo: &'static str,
    pub pill_received: &'static str,

    pub details_heading: &'static str,
    pub field_note: &'static str,
    pub field_note_hint: &'static str,
    pub field_expected_hint: &'static str,
    pub save_changes: &'static str,
    pub save: &'static str,
    pub cancel: &'static str,

    // The frame editor.
    pub editor_title: &'static str,
    pub editor_lead: &'static str,
    pub stage_label: &'static str,
    pub editor_help: &'static str,
    pub loading_page: &'static str,
    pub page_failed: &'static str,
    pub page_label: &'static str,
    pub page_of: fn(usize, usize) -> String,
    pub rotate: &'static str,
    pub fit: &'static str,
    pub actual_size: &'static str,
    pub zoom_in: &'static str,
    pub zoom_out: &'static str,
    pub print_size: &'static str,
    pub scale_smaller: &'static str,
    pub scale_blurry: &'static str,
    pub remember: &'static str,
    pub replace: &'static str,
    pub remember_hint: &'static str,
    pub remembered: &'static str,
    pub next: &'static str,

    // Saved positions.
    pub positions_title: &'static str,
    pub positions_lead: &'static str,
    pub col_name: &'static str,
    pub col_page: &'static str,
    pub col_size: &'static str,
    pub col_used: &'static str,
    pub col_actions: &'static str,
    pub used_times: fn(i32) -> String,
    pub never_used: &'static str,
    pub page_a4: &'static str,
    pub page_letter: &'static str,
    pub page_a5: &'static str,
    pub page_a6: &'static str,
    pub page_label_size: &'static str,
    pub page_cm: fn(f64, f64) -> String,
    pub sideways: &'static str,
    pub no_positions: &'static str,
    pub no_positions_hint: &'static str,
    pub delete: &'static str,
    pub delete_position_title: fn(&str) -> String,
    pub delete_position_text: &'static str,

    // Confirmations (`?done=`).
    pub done: fn(&str) -> Option<&'static str>,

    // Refusals in plain words.
    pub err_amount: &'static str,
    pub err_frame: &'static str,
    pub err_notes: &'static str,
    pub err_amount_negative: &'static str,
    pub err_name: &'static str,
    pub err_other: &'static str,
    pub err_too_large: &'static str,
    pub err_upload_broken: &'static str,
}

/// The words for a person's language (`nl`, `en`). English only for now,
/// like the rest of the console.
pub fn for_locale(_locale: &str) -> &'static Strings {
    &EN
}

fn plural(n: i64, one: &str, many: &str) -> String {
    if n == 1 {
        format!("1 {one}")
    } else {
        format!("{n} {many}")
    }
}

/// English.
pub static EN: Strings = Strings {
    nav: "Returns",
    returns_title: "Returns",
    returns_lead: "Return labels to print, and the refunds still to come.",
    tab_returns: "Returns",
    tab_positions: "Saved positions",

    money_waiting: "Money waiting",
    from_returns: |with, without| match (with, without) {
        (with, 0) => format!("from {}", plural(with, "return", "returns")),
        (0, without) => {
            if without == 1 {
                "1 return has no amount yet".to_owned()
            } else {
                format!("{without} returns have no amount yet")
            }
        }
        (with, without) => format!(
            "from {} · {without} more {} no amount yet",
            plural(with, "return", "returns"),
            if without == 1 { "has" } else { "have" }
        ),
    },
    nothing_waiting: "Nothing is waiting.",
    show_label: "Show",
    show_waiting: "Waiting for a refund",
    show_all: "All",
    space_label: "Space",
    all_spaces: "All spaces",
    filter: "Show",
    cases_heading: "Returns",
    col_return: "Return",
    col_refund: "Refund",
    col_printed: "Printed",
    col_space: "Space",
    no_waiting: "Nothing is waiting for a refund",
    no_waiting_hint: "Returns whose refund you marked as received are under All.",
    no_cases: "No returns",
    no_cases_hint: "Upload a return label above to start one.",
    amount_unknown: "Amount not known",
    not_printed: "Not printed yet",
    received: "Received",

    add_return: "Add a return",
    add_return_text: "Drop the return label anywhere on this page, or choose it.",
    drop_here: "Drop the label here",
    for_space: "For",
    label_file: "Label file",
    upload: "Upload",
    uploading: "Uploading…",
    choose_space: "Choose where the return goes.",
    choose_file: "Choose a label file first.",

    back_to_returns: "Returns",
    label_heading: "Label",
    label_alt: "The label exactly as it prints",
    no_label: "No label yet",
    no_label_hint: "Add the label the shop sent.",
    add_label_file: "Add a label file",
    change_position: "Change position",
    print: "Print",
    print_again: "Print again",
    print_again_title: "Print again?",
    printed_minutes_ago: |n| match n {
        0 => "This label was printed less than a minute ago. Print it again?".to_owned(),
        1 => "This label was printed 1 minute ago. Print it again?".to_owned(),
        n => format!("This label was printed {n} minutes ago. Print it again?"),
    },
    send_again: "Send again",
    send_again_title: "Send it again?",
    sent_minutes_ago: |n| {
        match n {
        0 => "This label was sent to the printer less than a minute ago and hasn't come out yet. Send it again?".to_owned(),
        1 => "This label was sent to the printer 1 minute ago and hasn't come out yet. Send it again?".to_owned(),
        n => format!(
            "This label was sent to the printer {n} minutes ago and hasn't come out yet. Send it again?"
        ),
    }
    },
    printer_off: "The printer is off",
    computer_off: "The print computer is off",
    printer_not_set_up: "No printer set up yet",
    printer_waits_hint: "The label stays on this return. Print it when the printer is back.",
    printer_set_up_first: "Set up the printer first.",
    no_print_permission: "You can't print labels.",
    last_print: "Last print",
    print_submitting: "Sending to the printer",
    print_queued: "Waiting for the printer",
    print_sent: "Printing",
    print_printed: "Printed",
    print_failed: "Didn't print",
    print_expired: "Didn't print: the printer was off.",
    print_cancelled: "Cancelled",
    warn_smaller: |p| {
        format!(
            "Smaller than actual size ({} %). The barcode may not scan.",
            p.round()
        )
    },
    warn_blurry: "Low resolution: the label may print blurry.",
    warn_outside: "Part of the frame is outside the page.",
    warn_blank: "This label is empty. Check the page and the frame.",

    refund_heading: "Refund",
    field_refund_amount: "Refund amount",
    not_filled_in: "Not filled in",
    mark_received: "Mark refund as received",
    received_on: |day| format!("Refund received on {day}."),
    undo: "Undo",
    pill_received: "Refund received",

    details_heading: "Details",
    field_note: "Note",
    field_note_hint: "What is in the parcel, so you know which return this is.",
    field_expected_hint: "In euros, like 59.95. Leave empty when you don't know yet.",
    save_changes: "Save changes",
    save: "Save",
    cancel: "Cancel",

    editor_title: "Position the label",
    editor_lead: "Move the page until the label sits in the frame. What is in the frame prints.",
    stage_label: "The label file under the frame",
    editor_help: "Drag the page, or use the arrow keys. Zoom with the mouse wheel, by pinching, or with + and −.",
    loading_page: "Loading the page…",
    page_failed: "The page can't be shown. Reload to try again.",
    page_label: "Page",
    page_of: |n, of| format!("Page {n} of {of}"),
    rotate: "Rotate",
    fit: "Fit",
    actual_size: "Actual size",
    zoom_in: "Zoom in",
    zoom_out: "Zoom out",
    print_size: "Print size",
    scale_smaller: "Smaller than actual size. The barcode may not scan.",
    scale_blurry: "Low resolution: the label may print blurry.",
    remember: "Remember this position for labels like this one",
    replace: "Replace the saved position for labels like this one",
    remember_hint: "The next label with the same layout opens here.",
    remembered: "A position is saved for labels like this one.",
    next: "Next",

    positions_title: "Saved positions",
    positions_lead: "Labels whose page matches open with the saved position.",
    col_name: "Name",
    col_page: "Page",
    col_size: "Print size",
    col_used: "Used",
    col_actions: "Actions",
    used_times: |n| match n {
        1 => "once".to_owned(),
        2 => "twice".to_owned(),
        n => format!("{n} times"),
    },
    never_used: "not yet",
    page_a4: "A4",
    page_letter: "Letter",
    page_a5: "A5",
    page_a6: "A6",
    page_label_size: "4 × 6 in",
    page_cm: |w, h| format!("{w:.1} × {h:.1} cm"),
    sideways: "sideways",
    no_positions: "No saved positions",
    no_positions_hint: "Turn on “Remember this position” when you place a label.",
    delete: "Delete",
    delete_position_title: |name| format!("Delete “{name}”?"),
    delete_position_text: "The next label like this one opens with a suggested frame again.",

    done: en_done,

    err_amount: "Write the amount in euros, like 59.95.",
    err_frame: "The frame can't be printed like that. Press Fit and try again.",
    err_notes: "Notes can be at most 2,000 characters.",
    err_amount_negative: "The amount can't be below zero.",
    err_name: "A name has 1 to 80 characters.",
    err_other: "This can't be saved like that. Check the fields and try again.",
    err_too_large: "This file is too large (at most 20 MB).",
    err_upload_broken: "The file didn't arrive in one piece. Try again.",
};

fn en_done(key: &str) -> Option<&'static str> {
    Some(match key {
        "saved" => "Your changes are saved.",
        "frame-saved" => "The frame is saved. This is exactly what prints.",
        "frame-remembered" => {
            "The frame is saved and remembered for labels like this one. This is exactly what prints."
        }
        "print-sent" => "Sent to the printer.",
        "print-waiting" => {
            "The printer is off. The label stays on this return; print it again when the printer is on."
        }
        "already-imported" => "This file was uploaded before. This is its return.",
        "label-added" => "The new label is added.",
        "position-deleted" => "The position is deleted.",
        "refund-received" => "The refund is marked as received.",
        "refund-waiting" => "The refund is waiting again.",
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn words_with_numbers() {
        assert_eq!((EN.from_returns)(1, 0), "from 1 return");
        assert_eq!(
            (EN.from_returns)(2, 3),
            "from 2 returns · 3 more have no amount yet"
        );
        assert_eq!((EN.from_returns)(0, 1), "1 return has no amount yet");
        assert_eq!(
            (EN.received_on)("Thursday 17 December 2026"),
            "Refund received on Thursday 17 December 2026."
        );
        assert_eq!((EN.used_times)(2), "twice");
        assert_eq!(
            (EN.warn_smaller)(71.4),
            "Smaller than actual size (71 %). The barcode may not scan."
        );
        assert_eq!((EN.done)("print-sent"), Some("Sent to the printer."));
        assert_eq!((EN.done)("<script>"), None);
    }

    #[test]
    fn no_technical_words() {
        let words = [
            EN.add_return_text,
            EN.editor_lead,
            EN.editor_help,
            EN.err_frame,
            EN.printer_waits_hint,
            EN.scale_smaller,
            EN.positions_lead,
        ];
        for w in words {
            for banned in [
                "ZPL", "dpi", "pdfium", "crop", "pt ", "points", "JSON", "UUID",
            ] {
                assert!(!w.contains(banned), "{w:?} contains {banned}");
            }
        }
    }
}
