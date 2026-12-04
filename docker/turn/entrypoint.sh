#!/bin/sh
# Generate a loopback-only Coturn configuration for local Docker Compose.
# Production uses Terraform's separate VM startup script and Secret Manager.
set -eu

: "${TURN_SHARED_SECRET:?TURN_SHARED_SECRET must be set}"
TURN_MIN_PORT="${TURN_MIN_PORT:-49152}"
TURN_MAX_PORT="${TURN_MAX_PORT:-49200}"
case "$TURN_SHARED_SECRET" in
  *[!A-Za-z0-9+/=]*)
    echo "TURN_SHARED_SECRET must be base64 text for local Coturn" >&2
    exit 1
    ;;
esac

case "$TURN_MIN_PORT:$TURN_MAX_PORT" in
  *[!0-9:]*|:*)
    echo "TURN_MIN_PORT and TURN_MAX_PORT must be positive integers" >&2
    exit 1
    ;;
esac
if [ "$TURN_MIN_PORT" -lt 1 ] || [ "$TURN_MAX_PORT" -gt 65535 ] || [ "$TURN_MIN_PORT" -gt "$TURN_MAX_PORT" ]; then
  echo "Invalid TURN relay port range" >&2
  exit 1
fi

CONFIG_FILE="$(mktemp /tmp/coturn.XXXXXX.conf)"
umask 077
sed \
  -e "s|@TURN_SHARED_SECRET@|$TURN_SHARED_SECRET|g" \
  -e "s|@TURN_MIN_PORT@|$TURN_MIN_PORT|g" \
  -e "s|@TURN_MAX_PORT@|$TURN_MAX_PORT|g" \
  /etc/coturn/turnserver.conf.tmpl > "$CONFIG_FILE"

# Local peer tests can use loopback candidates. The production Terraform
# configuration separately blocks loopback and private destination ranges.
exec turnserver --no-daemon --config="$CONFIG_FILE"
