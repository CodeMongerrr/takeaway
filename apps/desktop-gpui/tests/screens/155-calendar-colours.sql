-- More calendars, so the month grid shows each provider colour softened for the theme:
-- all-day holiday pills and timed bars from a second calendar. All in the past, so Home's
-- Coming up and the chips the calendar captures click by position stay as they were. The
-- holidays have no call link or other people, so Show only meetings (on by default) hides
-- them and the pills show only in captures taken with it off (calendar-popover); the timed
-- ones have a link and stay.
INSERT INTO
  calendars (id, name, enabled, provider, source, color)
VALUES
  (
    'cal-personal',
    'Personal',
    1,
    'apple',
    'iCloud',
    '#e0457b'
  ),
  (
    'cal-holidays',
    'Holidays',
    1,
    'apple',
    'Holidays',
    '#2EA468'
  );
INSERT INTO
  events (
    id,
    calendar_id,
    title,
    started_at,
    ended_at,
    is_all_day,
    meeting_link,
    provider
  )
VALUES
  (
    'evt-holiday-past',
    'cal-holidays',
    'Founders day',
    date('now', 'localtime', '-5 days'),
    date('now', 'localtime', '-4 days'),
    1,
    '',
    'apple'
  ),
  (
    'evt-holiday-next',
    'cal-holidays',
    'Company holiday',
    date('now', 'localtime', '-3 days'),
    date('now', 'localtime', '-2 days'),
    1,
    '',
    'apple'
  ),
  (
    'evt-dentist',
    'cal-personal',
    'Coffee with Maya',
    strftime(
      '%Y-%m-%dT%H:%M:%SZ',
      'now',
      '-2 days',
      'start of day',
      '+9 hours'
    ),
    strftime(
      '%Y-%m-%dT%H:%M:%SZ',
      'now',
      '-2 days',
      'start of day',
      '+10 hours'
    ),
    0,
    'https://example.com/meet',
    'apple'
  ),
  (
    'evt-quarter',
    'cal-work',
    'Quarter planning',
    strftime(
      '%Y-%m-%dT%H:%M:%SZ',
      'now',
      '-2 days',
      'start of day',
      '+11 hours'
    ),
    strftime(
      '%Y-%m-%dT%H:%M:%SZ',
      'now',
      '-2 days',
      'start of day',
      '+12 hours'
    ),
    0,
    'https://example.com/meet',
    'apple'
  );
