//! Every word the console shows, in one place. Templates only read fields
//! of [`Strings`]; adding Dutch is a second instance (`NL`) and a line in
//! [`for_locale`], without touching a template.
//!
//! Copy rules: buttons say what happens ("Print test label", "Add person",
//! "Sign out", "Try again"); no technical words (ZPL, SSE, CUPS, OIDC,
//! session ids, UUIDs, JSON, HTTP codes).

/// The console's words in one language.
#[derive(Debug)]
pub struct Strings {
    pub lang: &'static str,
    pub brand: &'static str,
    pub console_title: &'static str,
    pub skip_to_content: &'static str,
    pub signed_in_as: &'static str,
    pub nav_label: &'static str,
    pub nav_overview: &'static str,
    pub nav_people: &'static str,
    pub nav_spaces: &'static str,
    pub nav_presets: &'static str,
    pub nav_system: &'static str,
    pub nav_printing: &'static str,
    pub nav_account: &'static str,

    // Time.
    pub just_now: &'static str,
    pub seconds_ago: fn(i64) -> String,
    pub minutes_ago: fn(i64) -> String,
    pub today: &'static str,
    pub yesterday: &'static str,
    pub tomorrow: &'static str,
    pub weekdays: [&'static str; 7],
    pub months: [&'static str; 12],
    pub months_long: [&'static str; 12],
    pub never: &'static str,

    // Messages and errors.
    pub done: fn(&str) -> Option<&'static str>,
    pub saved: &'static str,
    pub permissions_saved: &'static str,
    pub invite_cancelled: &'static str,
    pub member_added: &'static str,
    pub member_saved: &'static str,
    pub member_removed: &'static str,
    pub retry_queued: &'static str,
    pub test_label_sent: &'static str,
    pub error_title: &'static str,
    pub gone_title: &'static str,
    pub go_back: &'static str,
    pub go_to_console: &'static str,
    pub not_found: &'static str,
    pub session_ended: &'static str,
    pub changed_meanwhile: &'static str,
    pub too_large: &'static str,
    pub busy: &'static str,
    pub server_error: &'static str,
    pub form_unreadable: &'static str,
    pub page_out_of_date: &'static str,

    // Sign-in and access.
    pub sign_in_title: &'static str,
    pub sign_in_text: &'static str,
    pub sign_in: &'static str,
    pub sign_in_not_set_up: &'static str,
    pub signed_out_notice: &'static str,
    pub not_admin_title: &'static str,
    pub not_admin_text: &'static str,
    pub sign_out: &'static str,
    pub sign_out_text: &'static str,

    // Shared words.
    pub cancel: &'static str,
    pub save: &'static str,
    pub save_changes: &'static str,
    pub remove: &'static str,
    pub show: &'static str,
    pub details: &'static str,
    pub done_button: &'static str,
    pub what_went_wrong: &'static str,
    pub ready: &'static str,
    pub not_ready: &'static str,
    pub not_set_up: &'static str,
    pub the_system: &'static str,
    pub troubleshooting: &'static str,

    // Table headings.
    pub col_name: &'static str,
    pub col_preset: &'static str,
    pub col_last_seen: &'static str,
    pub col_status: &'static str,
    pub col_for: &'static str,
    pub col_kind: &'static str,
    pub col_works_until: &'static str,
    pub col_actions: &'static str,
    pub col_device: &'static str,
    pub col_signed_in: &'static str,
    pub col_last_used: &'static str,
    pub col_owner: &'static str,
    pub col_your_role: &'static str,
    pub not_member: &'static str,
    pub col_when: &'static str,
    pub col_who: &'static str,
    pub col_what: &'static str,
    pub col_where: &'static str,

    // Overview.
    pub overview_title: &'static str,
    pub overview_lead: &'static str,
    pub people_count: fn(usize) -> String,
    pub waiting_count: fn(usize) -> String,
    pub deactivated_count: fn(usize) -> String,
    pub open_invites: &'static str,
    pub no_open_invites: &'static str,
    pub no_open_invites_hint: &'static str,
    pub works_until: fn(&str) -> String,
    pub see_people: &'static str,
    pub backups: &'static str,
    pub last_offsite: &'static str,
    pub no_offsite_yet: &'static str,
    pub last_worked: &'static str,
    pub never_worked: &'static str,
    pub see_system: &'static str,
    pub printer: &'static str,
    pub see_printing: &'static str,
    pub failed_tasks: &'static str,
    pub failed_count: fn(usize) -> String,
    pub see_failed: &'static str,
    pub check_ok: &'static str,
    pub check_unknown: &'static str,
    pub check_warning: &'static str,
    pub check_failed: &'static str,

    // People.
    pub people_lead: &'static str,
    pub add_person: &'static str,
    pub add_person_lead: &'static str,
    pub no_people: &'static str,
    pub no_people_hint: &'static str,
    pub admin_badge: &'static str,
    pub no_preset: &'static str,
    pub status_active: &'static str,
    pub status_invited: &'static str,
    pub status_disabled: &'static str,
    pub invite_new: &'static str,
    pub invite_link: &'static str,
    pub show_qr: &'static str,
    pub cancel_invite: &'static str,
    pub cancel_invite_title: &'static str,
    pub cancel_invite_text: &'static str,
    pub field_name: &'static str,
    pub field_language: &'static str,
    pub lang_nl: &'static str,
    pub lang_en: &'static str,
    pub field_preset: &'static str,
    pub preset_hint: &'static str,
    pub field_spaces: &'static str,
    pub spaces_hint: &'static str,
    pub no_shared_spaces: &'static str,
    pub role_none: &'static str,
    pub role_viewer: &'static str,
    pub role_editor: &'static str,
    pub role_owner: &'static str,
    pub invite_for: fn(&str) -> String,
    pub invite_gone_title: &'static str,
    pub invite_gone_text: &'static str,
    pub back_to_people: &'static str,
    pub qr_alt: &'static str,
    pub works_once_until: fn(&str) -> String,
    pub invite_scan_new: fn(&str) -> String,
    pub invite_scan_link: fn(&str) -> String,
    pub invite_link_label: &'static str,
    pub copy_link: &'static str,
    pub copied: &'static str,
    pub qr_not_available: &'static str,
    pub make_new_invite: &'static str,
    pub back_to_person: fn(&str) -> String,
    pub invite_waiting: fn(&str) -> String,
    pub invite_closed: &'static str,
    pub last_seen: &'static str,
    pub extra_permissions: &'static str,
    pub extra_permissions_hint: &'static str,
    pub admin_has_all: &'static str,
    pub no_permissions: &'static str,
    pub no_permissions_hint: &'static str,
    pub comes_with: fn(&str) -> String,
    pub save_permissions: &'static str,
    pub admin_section: &'static str,
    pub is_admin_text: fn(&str) -> String,
    pub make_admin_text: &'static str,
    pub make_admin: &'static str,
    pub remove_admin: &'static str,
    pub remove_admin_title: fn(&str) -> String,
    pub remove_admin_text: &'static str,
    pub remove_admin_self_title: &'static str,
    pub remove_admin_self_text: &'static str,
    pub only_admin: fn(&str) -> String,
    pub only_admin_me: &'static str,
    pub make_admin_title: fn(&str) -> String,
    pub make_admin_confirm: &'static str,
    pub access_title: &'static str,
    pub deactivate: &'static str,
    pub deactivate_title: fn(&str) -> String,
    pub deactivate_text: &'static str,
    pub deactivate_hint: &'static str,
    pub cannot_deactivate_self: &'static str,
    pub reactivate: &'static str,
    pub reactivate_text: &'static str,
    pub pocket_title: &'static str,
    pub pocket_text: &'static str,
    pub reactivate_first: &'static str,
    pub link_pocket: &'static str,
    pub devices_of_person: &'static str,
    pub my_devices: &'static str,
    pub no_devices: &'static str,
    pub no_devices_hint: &'static str,
    pub device_app: &'static str,
    pub device_web: &'static str,
    pub device_agent: &'static str,
    pub this_device: &'static str,
    pub disconnect: &'static str,
    pub disconnect_title: fn(&str) -> String,
    pub disconnect_text: &'static str,

    // Spaces.
    pub spaces_lead: &'static str,
    pub space_tabs: &'static str,
    pub tab_mine: &'static str,
    pub tab_shared: &'static str,
    pub tab_all: &'static str,
    pub no_spaces: &'static str,
    pub no_shared_hint: &'static str,
    pub kind_personal: &'static str,
    pub kind_shared: &'static str,
    pub personal_space_of: fn(&str) -> String,
    pub deleted: &'static str,
    pub deleted_on: &'static str,
    pub deleted_spaces: &'static str,
    pub deleted_spaces_hint: &'static str,
    pub restore_space: &'static str,
    pub restorable_until: fn(&str) -> String,
    pub new_shared_space: &'static str,
    pub field_space_name: &'static str,
    pub create_space: &'static str,
    pub space_deleted_text: &'static str,
    pub rename: &'static str,
    pub save_name: &'static str,
    pub members: &'static str,
    pub no_members: &'static str,
    pub no_members_hint: &'static str,
    pub personal_members_hint: &'static str,
    pub deleted_members_hint: &'static str,
    pub membership_ended: &'static str,
    pub member_until: fn(&str) -> String,
    pub field_role: &'static str,
    pub field_until: &'static str,
    pub field_until_optional: &'static str,
    pub field_person: &'static str,
    pub add_member: &'static str,
    pub everyone_is_member: &'static str,
    pub delete_space: &'static str,
    pub delete_space_title: fn(&str) -> String,
    pub delete_space_text: &'static str,
    pub delete_space_hint: &'static str,

    // Presets.
    pub presets_lead: &'static str,
    pub no_presets: &'static str,
    pub preset_people: fn(i64) -> String,
    pub field_description: &'static str,
    pub not_installed: &'static str,
    pub not_installed_hint: &'static str,
    pub save_preset: &'static str,

    // System.
    pub system_lead: &'static str,
    pub checks: &'static str,
    pub check_name: fn(&str) -> Option<&'static str>,
    pub not_reported: &'static str,
    pub last_checked: &'static str,
    pub problem_now: &'static str,
    pub last_problem: &'static str,
    pub disk_free: fn(&str, &str, f64) -> String,
    pub database_size: fn(&str) -> String,
    pub nothing_failed: &'static str,
    pub nothing_failed_hint: &'static str,
    pub job_name: fn(&str) -> Option<&'static str>,
    pub failed_at: &'static str,
    pub tried_times: fn(i32) -> String,
    pub job_error_database: &'static str,
    pub job_error_timeout: &'static str,
    pub job_error_crash: &'static str,
    pub job_error_restart: &'static str,
    pub job_error_internal: &'static str,
    pub try_again: &'static str,
    pub activity: &'static str,
    pub activity_pages: &'static str,
    pub action_name: fn(&str) -> Option<&'static str>,
    pub filter_person: &'static str,
    pub filter_space: &'static str,
    pub filter_what: &'static str,
    pub filter_period: &'static str,
    pub anyone: &'static str,
    pub any_space: &'static str,
    pub anything: &'static str,
    pub what_people: &'static str,
    pub what_invites: &'static str,
    pub what_devices: &'static str,
    pub what_spaces: &'static str,
    pub what_members: &'static str,
    pub what_presets: &'static str,
    pub what_printing: &'static str,
    pub what_files: &'static str,
    pub period_all: &'static str,
    pub period_today: &'static str,
    pub period_week: &'static str,
    pub period_month: &'static str,
    pub clear_filters: &'static str,
    pub no_activity: &'static str,
    pub no_activity_filtered: &'static str,
    pub newest: &'static str,
    pub older: &'static str,

    // Printing.
    pub printing_lead: &'static str,
    pub printer_ready: &'static str,
    pub printer_off: &'static str,
    pub printer_no_computer: &'static str,
    pub printer_not_set_up: &'static str,
    pub last_heard: &'static str,
    pub never_heard: &'static str,
    pub print_test_label: &'static str,
    pub test_label_hint: &'static str,
    pub recent_prints: &'static str,
    pub no_prints: &'static str,
    pub no_prints_hint: &'static str,
    pub test_label: &'static str,
    pub label: &'static str,
    pub copies: fn(i16) -> String,
    pub print_waiting: &'static str,
    pub print_sent: &'static str,
    pub print_done: &'static str,
    pub print_failed: &'static str,
    pub print_expired: &'static str,
    pub print_cancelled: &'static str,
    pub print_error_off: &'static str,
    pub print_error_paused: &'static str,
    pub print_error_missing: &'static str,
    pub print_error_no_answer: &'static str,
    pub print_error_lp: &'static str,
    pub print_error_other: &'static str,
    pub print_computer: &'static str,
    pub no_print_computer: &'static str,
    pub unnamed_computer: &'static str,
    pub connected: &'static str,
    pub not_connected: &'static str,
    pub signed_out: &'static str,
    pub connect_computer: &'static str,
    pub connect_step_1: &'static str,
    pub connect_step_2: &'static str,
    pub connect_step_3: &'static str,
    pub connect_hint: &'static str,
    pub example_computer: &'static str,

    // My account.
    pub account_lead: fn(&str) -> String,
}

/// The words for a person's language (`nl`, `en`). English only for now.
pub fn for_locale(_locale: &str) -> &'static Strings {
    &EN
}

fn plural(n: usize, one: &str, many: &str) -> String {
    if n == 1 {
        format!("1 {one}")
    } else {
        format!("{n} {many}")
    }
}

/// English.
pub static EN: Strings = Strings {
    lang: "en",
    brand: "Thuis",
    console_title: "Admin",
    skip_to_content: "Skip to content",
    signed_in_as: "Signed in as",
    nav_label: "Console",
    nav_overview: "Overview",
    nav_people: "People",
    nav_spaces: "Spaces",
    nav_presets: "Presets",
    nav_system: "System",
    nav_printing: "Printing",
    nav_account: "My account",

    just_now: "just now",
    seconds_ago: |n| format!("{n} seconds ago"),
    minutes_ago: |n| {
        if n == 1 {
            "1 minute ago".to_owned()
        } else {
            format!("{n} minutes ago")
        }
    },
    today: "today",
    yesterday: "yesterday",
    tomorrow: "tomorrow",
    weekdays: [
        "Monday",
        "Tuesday",
        "Wednesday",
        "Thursday",
        "Friday",
        "Saturday",
        "Sunday",
    ],
    months: [
        "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
    ],
    months_long: [
        "January",
        "February",
        "March",
        "April",
        "May",
        "June",
        "July",
        "August",
        "September",
        "October",
        "November",
        "December",
    ],
    never: "Never",

    done: en_done,
    saved: "Your changes are saved.",
    permissions_saved: "Permissions saved.",
    invite_cancelled: "The invite is cancelled. Its QR code no longer works.",
    member_added: "Added.",
    member_saved: "Saved.",
    member_removed: "Removed.",
    retry_queued: "It will run again in a moment.",
    test_label_sent: "The test label is on its way to the printer. Its progress is under Recent labels.",
    error_title: "That didn't work",
    gone_title: "This page is gone",
    go_back: "Go back",
    go_to_console: "Go to the console",
    not_found: "That could not be found. It may have been removed.",
    session_ended: "You are signed out. Sign in again.",
    changed_meanwhile: "Someone changed this in the meantime. Reload the page and try again.",
    too_large: "That was too much to send at once.",
    busy: "Thuis is busy right now. Try again in a moment.",
    server_error: "Something went wrong on the server. Try again; if it keeps happening, look at the server's log.",
    form_unreadable: "This form could not be read. Reload the page and try again.",
    page_out_of_date: "This page is out of date. Reload it and try again.",

    sign_in_title: "Sign in to Thuis",
    sign_in_text: "The console is where the household admin looks after people, spaces, backups and the printer.",
    sign_in: "Sign in",
    sign_in_not_set_up: "Signing in with Pocket ID is not set up on this server yet. To get in, run this on the server and open the link it prints:",
    signed_out_notice: "You are signed out.",
    not_admin_title: "This is for the admin",
    not_admin_text: "The console is only for the household admin. Everything else is in the Thuis app on your iPhone.",
    sign_out: "Sign out",
    sign_out_text: "Sign out of the console in this browser. Your other devices stay signed in.",

    cancel: "Cancel",
    save: "Save",
    save_changes: "Save changes",
    remove: "Remove",
    show: "Show",
    details: "Details",
    done_button: "Done",
    what_went_wrong: "What went wrong",
    ready: "Ready",
    not_ready: "Not ready",
    not_set_up: "Not set up",
    the_system: "Thuis",
    troubleshooting: "Details for troubleshooting",

    col_name: "Name",
    col_preset: "Preset",
    col_last_seen: "Last seen",
    col_status: "Status",
    col_for: "For",
    col_kind: "Kind",
    col_works_until: "Works until",
    col_actions: "Actions",
    col_device: "Device",
    col_signed_in: "Signed in",
    col_last_used: "Last used",
    col_owner: "Owner",
    col_your_role: "Your role",
    not_member: "Not a member",
    col_when: "When",
    col_who: "Who",
    col_what: "What",
    col_where: "Where",

    overview_title: "Overview",
    overview_lead: "How the household is doing.",
    people_count: |n| plural(n, "person", "people"),
    waiting_count: |n| format!("{n} waiting to sign in"),
    deactivated_count: |n| format!("{n} deactivated"),
    open_invites: "Open invites",
    no_open_invites: "No open invites.",
    no_open_invites_hint: "Add a person to make one. An invite works once, for 15 minutes.",
    works_until: |at| format!("works until {at}"),
    see_people: "See everyone",
    backups: "Backups",
    last_offsite: "Last off-site copy:",
    no_offsite_yet: "No off-site copy yet",
    last_worked: "Last worked",
    never_worked: "Has not worked yet",
    see_system: "See all checks",
    printer: "Label printer",
    see_printing: "Go to printing",
    failed_tasks: "Failed background tasks",
    failed_count: |n| plural(n, "task failed", "tasks failed"),
    see_failed: "See them and try again",
    check_ok: "All good",
    check_unknown: "Not reported yet",
    check_warning: "Needs a look",
    check_failed: "Not working",

    people_lead: "Everyone in the household, and the invites waiting to be used.",
    add_person: "Add person",
    add_person_lead: "This makes an invite: a QR code they scan with their iPhone. It works once, for 15 minutes.",
    no_people: "Nobody here yet.",
    no_people_hint: "Add a person to invite them.",
    admin_badge: "Admin",
    no_preset: "No preset",
    status_active: "Active",
    status_invited: "Waiting to sign in",
    status_disabled: "Deactivated",
    invite_new: "New person",
    invite_link: "Sign-in QR code",
    show_qr: "Show QR code",
    cancel_invite: "Cancel invite",
    cancel_invite_title: "Cancel this invite?",
    cancel_invite_text: "Its QR code and link stop working at once.",
    field_name: "Name",
    field_language: "Language",
    lang_nl: "Nederlands",
    lang_en: "English",
    field_preset: "Preset",
    preset_hint: "What they may do, like Partner or Kid. You can add extra permissions later.",
    field_spaces: "Shared spaces",
    spaces_hint: "Choose what they may do in each shared space.",
    no_shared_spaces: "There are no shared spaces yet. You can add them to spaces later.",
    role_none: "No access",
    role_viewer: "Can view",
    role_editor: "Can edit",
    role_owner: "Owner",
    invite_for: |name| format!("Invite for {name}"),
    invite_gone_title: "This invite is no longer open",
    invite_gone_text: "It was used, cancelled, or it ran out.",
    back_to_people: "Back to people",
    qr_alt: "QR code with the invite link",
    works_once_until: |at| format!("Works once, until {at}"),
    invite_scan_new: |name| {
        format!(
            "Ask {name} to scan this with the camera of their iPhone. They will set up a passkey and land in Thuis."
        )
    },
    invite_scan_link: |name| {
        format!(
            "Ask {name} to scan this with their iPhone and sign in. Their account is then linked to {name} in Thuis."
        )
    },
    invite_link_label: "Or send them this link",
    copy_link: "Copy link",
    copied: "Copied",
    qr_not_available: "This QR code can't be shown again. Make a new invite to get one.",
    make_new_invite: "Make a new invite",
    back_to_person: |name| format!("Back to {name}"),
    invite_waiting: |at| format!("An invite is waiting to be used (works until {at})."),
    invite_closed: "Their invite is no longer open: it ran out or was cancelled. Make a new one when they are ready to scan it; it works for 15 minutes.",
    last_seen: "last seen",
    extra_permissions: "Extra permissions",
    extra_permissions_hint: "On top of what their preset allows.",
    admin_has_all: "Admins may do everything, whatever is ticked here.",
    no_permissions: "Nothing to choose yet.",
    no_permissions_hint: "Permissions appear here as parts of Thuis are installed.",
    comes_with: |preset| format!("(comes with {preset})"),
    save_permissions: "Save permissions",
    admin_section: "Admin",
    is_admin_text: |name| {
        format!("{name} is an admin: they may use this console and change everything.")
    },
    make_admin_text: "An admin may use this console and change everything.",
    make_admin: "Make admin",
    remove_admin: "Remove admin",
    remove_admin_title: |name| format!("Remove {name} as admin?"),
    remove_admin_text: "They keep their preset and spaces, but can no longer use this console.",
    remove_admin_self_title: "Stop being an admin?",
    remove_admin_self_text: "You will lose access to this console right away. You keep your preset and spaces; another admin can make you admin again.",
    only_admin: |name| format!("{name} is the only admin. Make someone else admin first."),
    only_admin_me: "You are the only admin. Make someone else admin before you step down.",
    make_admin_title: |name| format!("Make {name} an admin?"),
    make_admin_confirm: "They can then use this console and change everything: people, permissions, spaces, backups and the printer.",
    access_title: "Access",
    deactivate: "Deactivate",
    deactivate_title: |name| format!("Deactivate {name}?"),
    deactivate_text: "They are signed out on every device at once and cannot sign in until you reactivate them. Nothing they made is deleted.",
    deactivate_hint: "Deactivating signs them out everywhere and keeps them out until you reactivate them.",
    cannot_deactivate_self: "You cannot deactivate yourself. Another admin can.",
    reactivate: "Reactivate",
    reactivate_text: "They are deactivated. Reactivate them to let them sign in again.",
    pocket_title: "Sign-in QR code",
    pocket_text: "Make a one-time QR code that connects this person to the Pocket ID account they sign in with, for example when they start using a new account. It works for 15 minutes.",
    reactivate_first: "Reactivate them first.",
    link_pocket: "New sign-in QR code",
    devices_of_person: "Devices",
    my_devices: "My devices",
    no_devices: "Not signed in anywhere.",
    no_devices_hint: "Devices appear here when they sign in.",
    device_app: "Thuis app",
    device_web: "Web browser",
    device_agent: "Connected computer",
    this_device: "This device",
    disconnect: "Disconnect",
    disconnect_title: |name| format!("Disconnect {name}?"),
    disconnect_text: "It can no longer reach Thuis, so what it does for the household stops at once, such as printing labels. To connect it again, make it a new key on the server.",

    spaces_lead: "Whose things they are: everyone has their own space, and shared ones are for several people.",
    space_tabs: "Which spaces",
    tab_mine: "Mine",
    tab_shared: "Shared",
    tab_all: "All",
    no_spaces: "No spaces here.",
    no_shared_hint: "Make a shared space below, like \"House\" or \"Garage\".",
    kind_personal: "Personal",
    kind_shared: "Shared",
    personal_space_of: |name| format!("{name}'s space"),
    deleted: "Deleted",
    deleted_on: "deleted",
    deleted_spaces: "Deleted spaces",
    deleted_spaces_hint: "A deleted space can be restored for 30 days. After that, it and everything in it is removed for good.",
    restore_space: "Restore space",
    restorable_until: |day| format!("can be restored until {day}"),
    new_shared_space: "New shared space",
    field_space_name: "Name",
    create_space: "Create space",
    space_deleted_text: "This space is deleted: nobody can open it.",
    rename: "Rename",
    save_name: "Save name",
    members: "Members",
    no_members: "No members.",
    no_members_hint: "Add someone below.",
    personal_members_hint: "A personal space belongs to its person alone: nobody else can be added.",
    deleted_members_hint: "Restore the space to change its name or its members.",
    membership_ended: "Ended",
    member_until: |day| format!("until {day}"),
    field_role: "Access",
    field_until: "Until",
    field_until_optional: "Until (optional)",
    field_person: "Person",
    add_member: "Add member",
    everyone_is_member: "Everyone is already a member.",
    delete_space: "Delete space",
    delete_space_title: |name| format!("Delete {name}?"),
    delete_space_text: "Nobody can open it any more. You can restore it from Spaces for 30 days; after that, it and everything in it is removed for good.",
    delete_space_hint: "Members lose access at once. You can restore it for 30 days; after that, it is removed for good.",

    presets_lead: "A preset is a set of permissions for a kind of person. Changing one changes it for everyone who has it.",
    no_presets: "No presets.",
    preset_people: |n| match n {
        0 => "Nobody has this preset.".to_owned(),
        1 => "1 person has this preset.".to_owned(),
        n => format!("{n} people have this preset."),
    },
    field_description: "Description",
    not_installed: "From parts not installed yet",
    not_installed_hint: "These start working when that part of Thuis is installed. Untick to remove them.",
    save_preset: "Save preset",

    system_lead: "Backups, storage and background work.",
    checks: "Checks",
    check_name: en_check_name,
    not_reported: "Has not reported yet.",
    last_checked: "checked",
    problem_now: "Problem",
    last_problem: "Last problem",
    disk_free: |free, total, percent| format!("{free} free of {total} ({percent:.0}% free)"),
    database_size: |size| format!("The database is {size}."),
    nothing_failed: "Nothing has failed.",
    nothing_failed_hint: "Background tasks that give up after trying a few times show up here.",
    job_name: en_job_name,
    failed_at: "Failed",
    tried_times: |n| {
        if n == 1 {
            "tried once".to_owned()
        } else {
            format!("tried {n} times")
        }
    },
    job_error_database: "The database did not answer in time or refused the change.",
    job_error_timeout: "It took too long and was stopped.",
    job_error_crash: "It stopped because of a fault in Thuis.",
    job_error_restart: "The server stopped or restarted while it was running.",
    job_error_internal: "Something went wrong inside Thuis.",
    try_again: "Try again",
    activity: "Activity",
    activity_pages: "More activity",
    action_name: en_action_name,
    filter_person: "Person",
    filter_space: "Space",
    filter_what: "What",
    filter_period: "Period",
    anyone: "Anyone",
    any_space: "Any space",
    anything: "Anything",
    what_people: "People",
    what_invites: "Invites",
    what_devices: "Devices",
    what_spaces: "Spaces",
    what_members: "Members",
    what_presets: "Presets",
    what_printing: "Printing",
    what_files: "Files",
    period_all: "Any time",
    period_today: "Today",
    period_week: "Last 7 days",
    period_month: "Last 30 days",
    clear_filters: "Clear filters",
    no_activity: "Nothing has happened yet.",
    no_activity_filtered: "Nothing matches these filters.",
    newest: "Newest",
    older: "Older",

    printing_lead: "The label printer and the computer it is plugged into.",
    printer_ready: "Ready",
    printer_off: "The printer is off",
    printer_no_computer: "No print computer connected",
    printer_not_set_up: "No printer set up yet",
    last_heard: "last heard from",
    never_heard: "Not heard from yet",
    print_test_label: "Print test label",
    test_label_hint: "Labels sent while nothing is ready are dropped after two minutes, so nothing prints by surprise later.",
    recent_prints: "Recent labels",
    no_prints: "Nothing printed yet.",
    no_prints_hint: "Print a test label to try the printer.",
    test_label: "Test label",
    label: "Label",
    copies: |n| format!("× {n}"),
    print_waiting: "Waiting",
    print_sent: "Sent to the printer",
    print_done: "Printed",
    print_failed: "Failed",
    print_expired: "Not printed (too late)",
    print_cancelled: "Cancelled",
    print_error_off: "The printer is off or not plugged in.",
    print_error_paused: "The printer is paused on the print computer. Start it again in that computer's printer settings.",
    print_error_missing: "The print computer does not know this printer any more. Set the printer up again on that computer.",
    print_error_no_answer: "The print computer did not say whether the label printed.",
    print_error_lp: "The print computer could not print the label.",
    print_error_other: "The print computer reported a problem.",
    print_computer: "Print computer",
    no_print_computer: "No print computer has connected yet.",
    unnamed_computer: "Print computer",
    connected: "Connected",
    not_connected: "Not connected",
    signed_out: "Signed out",
    connect_computer: "Connect a print computer",
    connect_step_1: "Plug the label printer into a computer that is often on.",
    connect_step_2: "On the server, make a key for that computer:",
    connect_step_3: "Install the Thuis print agent on that computer and give it the key.",
    connect_hint: "The key is shown once, on the server. It is never shown here.",
    example_computer: "Desk computer",

    account_lead: |name| format!("Signed in as {name}."),
};

fn en_done(key: &str) -> Option<&'static str> {
    Some(match key {
        "saved" => EN.saved,
        "permissions-saved" => EN.permissions_saved,
        "admin-made" => "They are now an admin.",
        "admin-removed" => "They are no longer an admin.",
        "deactivated" => "Deactivated. They are signed out everywhere.",
        "reactivated" => "Reactivated. They can sign in again.",
        "signed-out" => "That device is signed out.",
        "invite-cancelled" => EN.invite_cancelled,
        "space-created" => "The space is made. Add members below.",
        "space-renamed" => "The name is saved.",
        "space-deleted" => "The space is deleted. You can restore it below for 30 days.",
        "space-restored" => "The space is back.",
        "member-added" => EN.member_added,
        "member-saved" => EN.member_saved,
        "member-removed" => EN.member_removed,
        "preset-saved" => "The preset is saved.",
        "retry-queued" => EN.retry_queued,
        "test-sent" => EN.test_label_sent,
        _ => return None,
    })
}

fn en_check_name(check: &str) -> Option<&'static str> {
    Some(match check {
        "backup.dump" => "Database backup",
        "backup.predump" => "Backup before updates",
        "backup.offsite" => "Off-site copy",
        "backup.check" => "Backup check",
        "backup.restore_test" => "Restore test",
        "storage.files" => "Disk space",
        "storage.database" => "Database size",
        "files.gc" => "Clearing out removed files",
        "events.dispatcher" => "Sending updates",
        "jobs.scheduler" => "Scheduled tasks",
        "jobs.worker" => "Background tasks",
        "notifications.push" => "Phone notifications",
        _ => return None,
    })
}

fn en_job_name(kind: &str) -> Option<&'static str> {
    Some(match kind {
        "events.deliver" => "Delivering updates",
        "system.purge" => "Clearing out old records",
        "returns.print_label" => "Printing a return label",
        "returns.remind_refunds" => "Reminding about refunds",
        _ => return None,
    })
}

fn en_action_name(action: &str) -> Option<&'static str> {
    Some(match action {
        "person.created" => "Added a person",
        "person.updated" => "Changed a person",
        "person.deactivated" => "Deactivated a person",
        "person.reactivated" => "Reactivated a person",
        "person.admin_granted" => "Made an admin",
        "person.admin_revoked" => "Removed an admin",
        "person.permission_granted" => "Gave a permission",
        "person.permission_revoked" => "Took away a permission",
        "preset.updated" => "Changed a preset",
        "identity.invite.created" => "Made an invite",
        "identity.invite.redeemed" => "Used an invite",
        "identity.invite.revoked" => "Cancelled an invite",
        "identity.login_link.created" => "Made a sign-in link",
        "identity.login_link.used" => "Signed in with a link",
        "identity.session.revoked" => "Signed out a device",
        "identity.agent_token.created" => "Connected a computer",
        "space.created" => "Made a space",
        "space.renamed" => "Renamed a space",
        "space.deleted" => "Deleted a space",
        "space.restored" => "Restored a space",
        "space.purged" => "Removed a space for good",
        "space.member_added" => "Added a member",
        "space.member_changed" => "Changed a member",
        "space.member_removed" => "Removed a member",
        "space.member_left" => "Left a space",
        "file.uploaded" => "Added a file",
        "file.renamed" => "Renamed a file",
        "file.deleted" => "Deleted a file",
        "printing.job_created" => "Printed a label",
        "printing.job_cancelled" => "Cancelled a label",
        "printing.printer_taken_over" => "Moved the printer to another computer",
        "link.created" => "Linked two things",
        "link.deleted" => "Unlinked two things",
        "setting.updated" => "Changed a setting",
        "setting.reset" => "Put a setting back to its default",
        "system.purged" => "Removed something deleted over 30 days ago",
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plurals_and_lookups() {
        assert_eq!((EN.people_count)(1), "1 person");
        assert_eq!((EN.people_count)(3), "3 people");
        assert_eq!((EN.done)("saved"), Some(EN.saved));
        assert_eq!((EN.done)("nope"), None);
        assert_eq!((EN.check_name)("backup.offsite"), Some("Off-site copy"));
        assert_eq!((EN.action_name)("x.y"), None);
    }

    /// Literals in the kernel shaped like an audit action that are other
    /// kinds of names: permissions, agent scopes, job kinds, events,
    /// settings keys and system checks. Everything else of that shape is
    /// an action the activity log shows, so it needs words.
    const NOT_ACTIONS: &[&str] = &[
        "identity.person_joined",
        "identity.session_revoked",
        "identity.sweeper",
        "person.home_space",
        "space.color",
        "printing.agent",
        "printing.housekeeping",
        "printing.job",
        "printing.job_expired",
        "printing.job_failed",
        "printing.job_printed",
        "printing.job_updated",
        "printing.print",
        "printing.printer",
        "system.backup_failed",
        "system.backup_overdue",
        "system.backup_recovered",
        "system.backup_report",
        "system.purge",
        "system.storage_low",
        "system.storage_recovered",
    ];

    /// `area.thing` or `area.thing.more`, lower case, for the areas that
    /// write to the audit log.
    fn looks_like_action(s: &str) -> bool {
        let mut parts = s.split('.');
        let area = parts.next().unwrap_or("");
        let rest: Vec<&str> = parts.collect();
        [
            "person", "preset", "identity", "space", "file", "link", "setting", "printing",
            "system",
        ]
        .contains(&area)
            && (1..=2).contains(&rest.len())
            && rest
                .iter()
                .all(|p| !p.is_empty() && p.chars().all(|c| c.is_ascii_lowercase() || c == '_'))
    }

    fn kernel_literals(dir: &std::path::Path, found: &mut std::collections::BTreeSet<String>) {
        let Ok(entries) = std::fs::read_dir(dir) else {
            return;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() {
                kernel_literals(&path, found);
                continue;
            }
            if path.extension().is_none_or(|e| e != "rs") {
                continue;
            }
            let Ok(source) = std::fs::read_to_string(&path) else {
                continue;
            };
            let code = source.split("#[cfg(test)]").next().unwrap_or("");
            for line in code.lines() {
                let trimmed = line.trim_start();
                if trimmed.starts_with("//") {
                    continue;
                }
                for quote in ['"', '\''] {
                    for (i, piece) in line.split(quote).enumerate() {
                        if i % 2 == 1 && looks_like_action(piece) {
                            found.insert(piece.to_owned());
                        }
                    }
                }
            }
        }
    }

    /// The activity log never shows a code like `space.member_added`:
    /// every action the kernel writes has words here.
    #[test]
    fn every_audit_action_has_words() {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../kernel/src");
        let mut found = std::collections::BTreeSet::new();
        kernel_literals(&root, &mut found);
        assert!(found.len() > 20, "the scan found the kernel: {found:?}");
        let missing: Vec<&String> = found
            .iter()
            .filter(|a| en_action_name(a).is_none() && !NOT_ACTIONS.contains(&a.as_str()))
            .collect();
        assert!(
            missing.is_empty(),
            "audit actions without words: {missing:?}"
        );
        let stale: Vec<&&str> = NOT_ACTIONS
            .iter()
            .filter(|a| !found.contains(**a))
            .collect();
        assert!(stale.is_empty(), "no longer in the kernel: {stale:?}");
    }

    #[test]
    fn no_technical_words() {
        let words = [
            EN.printer_off,
            EN.printer_no_computer,
            EN.connect_hint,
            EN.test_label_hint,
            EN.sign_in_text,
            EN.not_admin_text,
            EN.sign_in_not_set_up,
            EN.qr_not_available,
            EN.invite_closed,
            EN.disconnect_text,
            EN.job_error_database,
            EN.job_error_timeout,
            EN.job_error_crash,
            EN.job_error_restart,
            EN.job_error_internal,
            EN.print_error_off,
            EN.print_error_paused,
            EN.print_error_missing,
            EN.print_error_no_answer,
            EN.print_error_lp,
            EN.print_error_other,
            EN.test_label_sent,
        ];
        for w in words {
            for banned in [
                "ZPL",
                "SSE",
                "CUPS",
                "OIDC",
                "JSON",
                "HTTP",
                "UUID",
                "session id",
            ] {
                assert!(!w.contains(banned), "{w:?} contains {banned}");
            }
        }
    }
}
