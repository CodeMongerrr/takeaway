#!/bin/sh
# Our API answers /me without a sign-in with 401. A sign-in page in front of the host answers with
# a redirect or a 200, and an app built against it can't transcribe. The address is not printed.
code=$(curl -s -m 30 -o /dev/null -w '%{http_code}' "$1/me")
[ "$code" = 401 ] || { echo "TAKEAWAY_API_URL is not the API: /me answered $code, not 401." >&2; exit 1; }
