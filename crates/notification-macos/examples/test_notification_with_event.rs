//! The two-minute meeting reminder with demo data, as the app sends it.
//! `NOTIFICATION_APPEARANCE=dark` shows Night, `NOTIFICATION_SECONDS` sets how long it stays up
//! (default 100) and `NOTIFICATION_NO_LINK=1` shows the variant for an event with no safe link.
mod common;

use notification_macos::*;

use std::time::Duration;

fn main() {
    common::run_app(|| {
        std::thread::sleep(Duration::from_millis(200));

        setup_expanded_accept_handler(|id, _tag| {
            println!("expanded_accept: {}", id);
        });
        setup_collapsed_confirm_handler(|id, _tag| {
            println!("collapsed_confirm: {}", id);
        });
        setup_dismiss_handler(|id, _tag| {
            println!("dismiss: {}", id);
        });
        setup_collapsed_timeout_handler(|id, _tag| {
            println!("collapsed_timeout: {}", id);
        });

        let start_time = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_secs() as i64
            + 120;
        let linked = std::env::var_os("NOTIFICATION_NO_LINK").is_none();

        let notification = Notification::builder()
            .key("event-weekly-design-review")
            .title("Weekly design review")
            .message("10:00 – 10:30 AM")
            .source(NotificationSource::CalendarEvent {
                event_id: "weekly-design-review".to_string(),
            })
            .action_label(if linked {
                "Join and record"
            } else {
                "Start recording"
            })
            .action(NotificationAction::JoinAndRecord)
            .start_time(start_time)
            .build();

        show(&notification);
        let seconds = std::env::var("NOTIFICATION_SECONDS")
            .ok()
            .and_then(|value| value.parse().ok())
            .unwrap_or(100);
        std::thread::sleep(Duration::from_secs(seconds));
        std::process::exit(0);
    });
}
