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
    pub tab_shops: &'static str,

    // Money waiting.
    pub money_waiting: &'static str,
    pub from_returns: fn(i64, i64) -> String,
    pub nothing_waiting: &'static str,
    pub late_money: fn(&str, i64) -> String,
    pub to_drop_off: fn(i64) -> String,
    pub drop_off_soon: fn(i64) -> String,

    // The list.
    pub show_label: &'static str,
    pub show_open: &'static str,
    pub show_late: &'static str,
    pub show_done: &'static str,
    pub show_all: &'static str,
    pub space_label: &'static str,
    pub all_spaces: &'static str,
    pub filter: &'static str,
    pub cases_heading: &'static str,
    pub col_return: &'static str,
    pub col_status: &'static str,
    pub col_due: &'static str,
    pub col_waiting: &'static str,
    pub col_space: &'static str,
    pub no_open: &'static str,
    pub no_open_hint: &'static str,
    pub no_late: &'static str,
    pub no_late_hint: &'static str,
    pub no_done: &'static str,
    pub no_cases: &'static str,
    pub no_cases_hint: &'static str,
    pub amount_unknown: &'static str,
    pub no_shop: &'static str,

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

    // Statuses and due days.
    pub status_imported: &'static str,
    pub status_printed: &'static str,
    pub status_dropped_off: &'static str,
    pub status_partly_refunded: &'static str,
    pub status_disputed: &'static str,
    pub status_refunded: &'static str,
    pub status_cancelled: &'static str,
    pub refund_late: &'static str,
    pub days_late: fn(i64) -> String,
    pub refund_due: fn(&str) -> String,
    pub drop_off_by: fn(&str) -> String,
    pub drop_off_passed: fn(&str) -> String,
    pub refunded_on: fn(&str) -> String,
    pub cancelled_on: fn(&str) -> String,

    // The case page.
    pub back_to_returns: &'static str,
    pub handled_by: fn(&str) -> String,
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
    pub closed_no_print: &'static str,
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

    pub details_heading: &'static str,
    pub field_title: &'static str,
    pub field_shop: &'static str,
    pub field_order: &'static str,
    pub field_tracking: &'static str,
    pub field_carrier: &'static str,
    pub carrier_none: &'static str,
    pub carrier_other: &'static str,
    pub field_expected: &'static str,
    pub field_expected_hint: &'static str,
    pub field_requested_on: &'static str,
    pub field_drop_off_by: &'static str,
    pub field_drop_off_by_from_shop: &'static str,
    pub field_refund_days: &'static str,
    pub field_refund_days_hint: fn(i32) -> String,
    pub field_dropped_off_on: &'static str,
    pub field_refunded_on: &'static str,
    pub field_notes: &'static str,
    pub track_parcel: &'static str,
    pub save_changes: &'static str,

    pub money_heading: &'static str,
    pub expected_back: &'static str,
    pub received: &'static str,
    pub still_waiting: &'static str,
    pub refund_due_line: fn(&str, i32) -> String,
    pub refund_due_after_drop_off: fn(i32) -> String,

    pub actions_heading: &'static str,
    pub nothing_to_do: &'static str,
    pub dropped_off_button: &'static str,
    pub dropped_off_title: &'static str,
    pub dropped_off_text: &'static str,
    pub field_day: &'static str,
    pub field_receipt: &'static str,
    pub field_receipt_hint: &'static str,
    pub refunded_button: &'static str,
    pub refunded_title: &'static str,
    pub refunded_text: &'static str,
    pub field_amount: &'static str,
    pub dispute_button: &'static str,
    pub dispute_title: &'static str,
    pub dispute_text: &'static str,
    pub field_note: &'static str,
    pub cancel_button: &'static str,
    pub cancel_title: &'static str,
    pub cancel_text: &'static str,
    pub keep_it: &'static str,
    pub reopen_button: &'static str,
    pub save: &'static str,
    pub cancel: &'static str,

    pub receipt_heading: &'static str,
    pub receipt_alt: &'static str,
    pub open_receipt: &'static str,
    pub remove_receipt: &'static str,
    pub remove_receipt_title: &'static str,
    pub remove_receipt_text: &'static str,
    pub add_receipt: &'static str,
    pub no_receipt: &'static str,

    pub timeline_heading: &'static str,
    pub the_system: &'static str,
    pub someone: &'static str,
    pub ev_imported: &'static str,
    pub ev_created: &'static str,
    pub ev_label_added: &'static str,
    pub ev_crop_changed: &'static str,
    pub ev_print_requested: &'static str,
    pub ev_printed: &'static str,
    pub ev_print_failed: &'static str,
    pub ev_dropped_off: fn(&str) -> String,
    pub ev_refunded: fn(&str) -> String,
    pub ev_partly_refunded: fn(&str) -> String,
    pub ev_disputed: &'static str,
    pub ev_cancelled: &'static str,
    pub ev_reopened: &'static str,
    pub ev_edited: &'static str,
    pub ev_reminder_drop_off: &'static str,
    pub ev_reminder_refund_due: &'static str,
    pub ev_reminder_refund_late: &'static str,
    pub ev_reminder: &'static str,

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
    pub remember_for: fn(&str) -> String,
    pub remember_hint: fn(&str) -> String,
    pub remember_needs_shop: &'static str,
    pub remembered_for: fn(&str) -> String,
    pub replace_for: fn(&str) -> String,
    pub next: &'static str,

    // Shops and positions.
    pub shops_title: &'static str,
    pub shops_lead: &'static str,
    pub shops_heading: &'static str,
    pub col_shop: &'static str,
    pub col_refund_within: &'static str,
    pub col_drop_off_within: &'static str,
    pub col_open: &'static str,
    pub days_suffix: &'static str,
    pub usual_days: fn(i32) -> String,
    pub no_drop_off_limit: &'static str,
    pub shops_hint: &'static str,
    pub no_shops: &'static str,
    pub no_shops_hint: &'static str,
    pub positions_heading: &'static str,
    pub positions_hint: &'static str,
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
    pub err_day: &'static str,
    pub err_days: &'static str,
    pub err_frame: &'static str,
    pub err_title: &'static str,
    pub err_order: &'static str,
    pub err_notes: &'static str,
    pub err_note: &'static str,
    pub err_tracking: &'static str,
    pub err_shop_name: &'static str,
    pub err_future_drop_off: &'static str,
    pub err_future_refund: &'static str,
    pub err_future_dispute: &'static str,
    pub err_amount_zero: &'static str,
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
    returns_lead: "Parcels going back to shops, and the money still to come back.",
    tab_returns: "Returns",
    tab_shops: "Shops and positions",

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
    late_money: |amount, n| {
        if n == 1 {
            format!("{amount} of it is late, on 1 return.")
        } else {
            format!("{amount} of it is late, on {n} returns.")
        }
    },
    to_drop_off: |n| format!("{} to drop off.", plural(n, "parcel", "parcels")),
    drop_off_soon: |n| {
        if n == 1 {
            "1 of them must go within two days.".to_owned()
        } else {
            format!("{n} of them must go within two days.")
        }
    },

    show_label: "Show",
    show_open: "Open",
    show_late: "Late",
    show_done: "Done",
    show_all: "All",
    space_label: "Space",
    all_spaces: "All spaces",
    filter: "Show",
    cases_heading: "Returns",
    col_return: "Return",
    col_status: "Status",
    col_due: "Due",
    col_waiting: "Waiting",
    col_space: "Space",
    no_open: "No open returns",
    no_open_hint: "Upload a return label above to start one.",
    no_late: "Nothing is late",
    no_late_hint: "Every refund still has time.",
    no_done: "Nothing done yet",
    no_cases: "No returns",
    no_cases_hint: "Upload a return label above to start one.",
    amount_unknown: "Amount not known",
    no_shop: "No shop yet",

    add_return: "Add a return",
    add_return_text: "Drop the return label anywhere on this page, or choose it.",
    drop_here: "Drop the label here",
    for_space: "For",
    label_file: "Label file",
    upload: "Upload",
    uploading: "Uploading…",
    choose_space: "Choose where the return goes.",
    choose_file: "Choose a label file first.",

    status_imported: "Not printed yet",
    status_printed: "Printed",
    status_dropped_off: "Dropped off",
    status_partly_refunded: "Partly refunded",
    status_disputed: "Disputed",
    status_refunded: "Refunded",
    status_cancelled: "Cancelled",
    refund_late: "Refund late",
    days_late: |n| {
        if n == 1 {
            "Refund 1 day late".to_owned()
        } else {
            format!("Refund {n} days late")
        }
    },
    refund_due: |day| format!("Refund due {day}"),
    drop_off_by: |day| format!("Drop off by {day}"),
    drop_off_passed: |day| format!("Drop-off day passed ({day})"),
    refunded_on: |day| format!("Refunded {day}"),
    cancelled_on: |day| format!("Cancelled {day}"),

    back_to_returns: "Returns",
    handled_by: |name| format!("handled by {name}"),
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
    closed_no_print: "This return is closed, so its label isn't printed any more.",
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

    details_heading: "Details",
    field_title: "Name",
    field_shop: "Shop",
    field_order: "Order number",
    field_tracking: "Tracking number",
    field_carrier: "Carrier",
    carrier_none: "Not known",
    carrier_other: "Another carrier",
    field_expected: "Amount expected back",
    field_expected_hint: "In euros, like 59.95. Leave empty when you don't know yet.",
    field_requested_on: "Return asked for on",
    field_drop_off_by: "Drop off by",
    field_drop_off_by_from_shop: "From the shop's drop-off days: it moves when the shop or the day the return was asked for changes. Pick another day to keep one.",
    field_refund_days: "Refund within (days)",
    field_refund_days_hint: |days| {
        format!("Leave empty to use the shop's: {days} days after the return was asked for.")
    },
    field_dropped_off_on: "Dropped off on",
    field_refunded_on: "Last money received on",
    field_notes: "Notes",
    track_parcel: "Track the parcel",
    save_changes: "Save changes",

    money_heading: "Money",
    expected_back: "Expected back",
    received: "Received",
    still_waiting: "Still waiting",
    refund_due_line: |day, days| {
        format!(
            "The refund is due {day} ({days} days after the return was asked for, or the drop-off day if that is later)."
        )
    },
    refund_due_after_drop_off: |days| {
        format!(
            "The refund is due {days} days after the return was asked for, counted once the parcel is dropped off."
        )
    },

    actions_heading: "What happened next",
    nothing_to_do: "Nothing more to do for this return.",
    dropped_off_button: "Dropped off",
    dropped_off_title: "Dropped off",
    dropped_off_text: "The day you handed the parcel in. Add a photo of the receipt if you have one.",
    field_day: "Day",
    field_receipt: "Receipt photo (optional)",
    field_receipt_hint: "A photo or a PDF.",
    refunded_button: "Money received",
    refunded_title: "Money received",
    refunded_text: "How much the shop paid back, and when. Part payments add up.",
    field_amount: "Amount",
    dispute_button: "Dispute",
    dispute_title: "Dispute the refund",
    dispute_text: "When the shop won't pay, or pays too little. Reminders stop until you mark money as received.",
    field_note: "Note (optional)",
    cancel_button: "Cancel return",
    cancel_title: "Cancel this return?",
    cancel_text: "For when you keep the item after all. You can reopen it later.",
    keep_it: "Keep it open",
    reopen_button: "Reopen",
    save: "Save",
    cancel: "Cancel",

    receipt_heading: "Drop-off receipt",
    receipt_alt: "The drop-off receipt",
    open_receipt: "Open the receipt",
    remove_receipt: "Remove",
    remove_receipt_title: "Remove the receipt?",
    remove_receipt_text: "The receipt is taken off this return.",
    add_receipt: "Add a receipt",
    no_receipt: "No receipt added.",

    timeline_heading: "What happened",
    the_system: "Thuis",
    someone: "Someone",
    ev_imported: "Uploaded the label",
    ev_created: "Added the return",
    ev_label_added: "Added a new label",
    ev_crop_changed: "Moved the frame",
    ev_print_requested: "Sent the label to the printer",
    ev_printed: "The label came out of the printer",
    ev_print_failed: "The label didn't print",
    ev_dropped_off: |day| format!("Dropped off the parcel ({day})"),
    ev_refunded: |amount| format!("Received {amount}: all of it"),
    ev_partly_refunded: |amount| format!("Received {amount}"),
    ev_disputed: "Disputed the refund",
    ev_cancelled: "Cancelled the return",
    ev_reopened: "Reopened the return",
    ev_edited: "Changed the details",
    ev_reminder_drop_off: "Reminded: drop off by tomorrow",
    ev_reminder_refund_due: "Reminded: the refund is due tomorrow",
    ev_reminder_refund_late: "Reminded: the refund is late",
    ev_reminder: "Sent a reminder",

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
    remember_for: |shop| format!("Remember this position for {shop}"),
    replace_for: |shop| format!("Replace the saved position for {shop}"),
    remember_hint: |shop| format!("The next label from {shop} opens here."),
    remember_needs_shop: "Add the shop to this return to remember the position for its next label.",
    remembered_for: |shop| format!("{shop} has a saved position for labels like this one."),
    next: "Next",

    shops_title: "Shops and positions",
    shops_lead: "How long each shop takes to pay back, and the label positions Thuis remembers.",
    shops_heading: "Shops",
    col_shop: "Shop",
    col_refund_within: "Refund within",
    col_drop_off_within: "Drop off within",
    col_open: "Open returns",
    days_suffix: "days",
    usual_days: |days| format!("Empty: the usual {days} days."),
    no_drop_off_limit: "Empty: no drop-off day.",
    shops_hint: "Days count from the day the return was asked for. A change moves the due days of open returns too, unless a return has its own.",
    no_shops: "No shops yet",
    no_shops_hint: "A shop is added when a return names it.",
    positions_heading: "Saved positions",
    positions_hint: "Labels whose page matches open with the saved position.",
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
    delete_position_text: "The next label from this shop opens with a suggested frame again.",

    done: en_done,

    err_amount: "Write the amount in euros, like 59.95.",
    err_day: "Pick a day.",
    err_days: "Write a number of days from 1 to 365, or leave it empty.",
    err_frame: "The frame can't be printed like that. Press Fit and try again.",
    err_title: "Give the return a name of at most 120 characters.",
    err_order: "The order number can be at most 80 characters.",
    err_notes: "Notes can be at most 2,000 characters.",
    err_note: "A note can be at most 500 characters.",
    err_tracking: "A tracking number has 6 to 40 letters and digits.",
    err_shop_name: "A shop name has 1 to 80 characters.",
    err_future_drop_off: "The drop-off day can't be in the future.",
    err_future_refund: "The day the money came can't be in the future.",
    err_future_dispute: "The dispute can't start in the future.",
    err_amount_zero: "Write an amount above zero.",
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
            "The frame is saved and remembered for this shop. This is exactly what prints."
        }
        "print-sent" => "Sent to the printer.",
        "print-waiting" => {
            "The printer is off. The label stays on this return; print it again when the printer is on."
        }
        "dropped-off" => "Marked as dropped off.",
        "refunded" => "The money is noted.",
        "disputed" => "Marked as disputed.",
        "cancelled" => "The return is cancelled. You can reopen it below.",
        "reopened" => "The return is open again.",
        "receipt-added" => "The receipt is added.",
        "receipt-removed" => "The receipt is removed.",
        "already-imported" => "This file was uploaded before. This is its return.",
        "label-added" => "The new label is added.",
        "shop-saved" => "The shop is saved.",
        "position-deleted" => "The position is deleted.",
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
        assert_eq!((EN.days_late)(1), "Refund 1 day late");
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
            EN.positions_hint,
            EN.shops_hint,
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
