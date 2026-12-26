//! Which calendar events count as coming up. Read only.

/// An event is a meeting with a call link or someone besides you: `participants_json` holds
/// the organizer and the other attendees.
#[macro_export]
macro_rules! is_meeting {
    ($e:literal) => {
        concat!(
            "(",
            $e,
            ".meeting_link <> ''
            OR (json_valid(",
            $e,
            ".participants_json) AND json_array_length(",
            $e,
            ".participants_json) >= 2))"
        )
    };
}

/// With `calendar_meetings_only` on (the default), only meetings.
#[macro_export]
macro_rules! meetings_only {
    ($e:literal) => {
        concat!(
            "(COALESCE((SELECT value_json FROM app_settings WHERE id = 'calendar_meetings_only'),'true') <> 'true'
            OR ", $crate::is_meeting!($e), ")"
        )
    };
}

macro_rules! event_filter {
    () => {
        concat!("e.deleted_at IS NULL
        AND ", meetings_only!("e"), "
        AND COALESCE(CASE WHEN json_valid(e.attendance_json) THEN json_extract(e.attendance_json,'$.self_status') END,'')
            NOT IN ('pending','tentative','declined')
        AND NOT EXISTS(
            SELECT 1 FROM app_settings a,
                json_each(CASE WHEN json_valid(a.value_json) AND json_type(a.value_json) = 'array' THEN a.value_json ELSE '[]' END) ignored
            WHERE e.tracking_id_event <> '' AND ignored.type = 'object' AND (
                (a.id = 'ignored_events' AND json_extract(ignored.value,'$.tracking_id') = e.tracking_id_event)
                OR (a.id = 'ignored_recurring_series' AND e.recurrence_series_id <> ''
                    AND json_extract(ignored.value,'$.id') = e.recurrence_series_id)))")
    };
}

/// Events Home's Coming up can show: not over yet and starting within a week, including those
/// that already have a note (opening one opens its note).
pub const COMING_EVENTS_SQL: &str = concat!(
    "SELECT e.id, substr(e.title,1,4096) AS title, e.started_at, e.ended_at, e.is_all_day,
        e.tracking_id_event AS tracking, e.recurrence_series_id AS series
    FROM events e WHERE ",
    event_filter!(),
    " AND julianday(COALESCE(NULLIF(e.ended_at,''), e.started_at)) > julianday('now','-1 day')
    AND julianday(e.started_at) < julianday('now','+7 days')
    ORDER BY julianday(e.started_at), e.id LIMIT 200"
);

pub const LATER_EVENTS_SQL: &str = concat!(
    "SELECT EXISTS(SELECT 1 FROM events e WHERE ",
    event_filter!(),
    " AND julianday(e.started_at) >= julianday('now','+7 days')) AS later"
);

/// Timed meetings running now or starting within five minutes.
pub const CURRENT_EVENTS_SQL: &str = concat!(
    "SELECT e.id FROM events e WHERE ",
    event_filter!(),
    " AND e.is_all_day = 0
    AND julianday(e.started_at) <= julianday('now','+5 minutes')
    AND julianday(COALESCE(NULLIF(e.ended_at,''), e.started_at)) > julianday('now')
    LIMIT 2"
);
