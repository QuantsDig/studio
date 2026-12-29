#!/bin/sh
# The public demo of the made-up pair DIG/JPY (docs/spec/runtime.md 1.6.3).
# `quantsdig serve-demo` makes the home and the mark `public-demo`, turns the made-up pair on,
# answers 503 PUBLIC_DEMO_STARTING until its 30 days of history are in, and serves only the
# calls of its table. It runs in the foreground; tini (PID 1) hands it SIGTERM.
set -eu
QUANTSDIG_HOME=${QUANTSDIG_HOME:-/tmp/quantsdig-demo}
# A new home on every start: nothing of an earlier instance is kept.
rm -rf "$QUANTSDIG_HOME"
export QUANTSDIG_HOME
# Cloud Run gives the port in PORT (8080 by default).
QUANTSDIG_PORT=${PORT:-8080}
export QUANTSDIG_PORT
exec /opt/quantsdig/quantsdig serve-demo
