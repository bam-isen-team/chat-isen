#!/bin/bash
# Deploy one backend image on the current Compute Engine VM without rebooting it.
set -euo pipefail

IMAGE="${1:?usage: backend-deploy.sh IMAGE PROJECT_ID DATABASE_SECRET JWT_SECRET CORS_SECRET REDIS_SECRET PORT}"
PROJECT_ID="${2:?missing GCP project ID}"
DATABASE_SECRET="${3:?missing database secret name}"
JWT_SECRET="${4:?missing JWT secret name}"
CORS_SECRET="${5:?missing CORS secret name}"
REDIS_SECRET="${6:?missing Redis URL secret name}"
PORT="${7:?missing backend port}"
REGISTRY_HOST="${IMAGE%%/*}"

if [[ ! "$PORT" =~ ^[0-9]+$ ]]; then
  echo "Backend port must be numeric" >&2
  exit 2
fi

# Use the VM service account to pull from Artifact Registry.
export HOME=/home/chronos
mkdir -p "$HOME"
docker-credential-gcr configure-docker --registries="$REGISTRY_HOST"

pulled=false
for attempt in $(seq 1 6); do
  if docker pull "$IMAGE"; then
    pulled=true
    break
  fi
  echo "docker pull failed (attempt $attempt/6), retrying in 10s" >&2
  sleep 10
done
if [[ "$pulled" != true ]]; then
  echo "Could not pull backend image: $IMAGE" >&2
  exit 1
fi

# Fetch secrets on the VM. They are never sent through GitHub Actions or SSH.
umask 077
SECRETS_FILE="$(mktemp)"
trap 'rm -f "$SECRETS_FILE"' EXIT
ACCESS_TOKEN="$(curl --fail --silent --show-error \
  -H 'Metadata-Flavor: Google' \
  'http://metadata.google.internal/computeMetadata/v1/instance/service-accounts/default/token' \
  | sed -n 's/.*"access_token":[[:space:]]*"\([^"]*\)".*/\1/p')"

read_secret() {
  curl --fail --silent --show-error \
    -H "Authorization: Bearer $ACCESS_TOKEN" \
    "https://secretmanager.googleapis.com/v1/projects/$PROJECT_ID/secrets/$1/versions/latest:access" \
    | sed -n 's/.*"data":[[:space:]]*"\([^"]*\)".*/\1/p' \
    | base64 --decode
}

DATABASE_URL="$(read_secret "$DATABASE_SECRET")"
JWT_SECRET_VALUE="$(read_secret "$JWT_SECRET")"
CORS_ALLOWED_ORIGINS_VALUE="$(read_secret "$CORS_SECRET")"
REDIS_URL_VALUE="$(read_secret "$REDIS_SECRET")"

STUN_URLS=$(curl -sf -H "Metadata-Flavor: Google" http://metadata.google.internal/computeMetadata/v1/instance/attributes/stun-urls)
TURN_URLS=$(curl -sf -H "Metadata-Flavor: Google" http://metadata.google.internal/computeMetadata/v1/instance/attributes/turn-urls)

if [[ -z "$DATABASE_URL" || -z "$JWT_SECRET_VALUE" || -z "$CORS_ALLOWED_ORIGINS_VALUE" || -z "$REDIS_URL_VALUE" ]]; then
  echo "One or more secrets resolved to an empty value" >&2
  exit 1
fi

printf 'DATABASE_URL=%s\nJWT_SECRET=%s\nCORS_ALLOWED_ORIGINS=%s\nREDIS_URL=%s\n' \
  "$DATABASE_URL" "$JWT_SECRET_VALUE" "$CORS_ALLOWED_ORIGINS_VALUE" "$REDIS_URL_VALUE" > "$SECRETS_FILE"

# TURN settings are published by Terraform as VM metadata; keep them across
# deployments. The shared secret itself is read from Secret Manager here.
metadata_attribute() {
  curl --fail --silent -H 'Metadata-Flavor: Google' \
    "http://metadata.google.internal/computeMetadata/v1/instance/attributes/$1" 2>/dev/null || true
}
TURN_SECRET_NAME="$(metadata_attribute turn-secret-name)"
if [[ -n "$TURN_SECRET_NAME" ]]; then
  TURN_SHARED_SECRET_VALUE="$(read_secret "$TURN_SECRET_NAME")"
  if [[ -z "$TURN_SHARED_SECRET_VALUE" ]]; then
    echo "The TURN shared secret resolved to an empty value" >&2
    exit 1
  fi
  printf 'TURN_SHARED_SECRET=%s\nSTUN_URLS=%s\nTURN_URLS=%s\n' \
    "$TURN_SHARED_SECRET_VALUE" "$(metadata_attribute stun-urls)" "$(metadata_attribute turn-urls)" >> "$SECRETS_FILE"
  unset TURN_SHARED_SECRET_VALUE
fi
unset ACCESS_TOKEN DATABASE_URL JWT_SECRET_VALUE CORS_ALLOWED_ORIGINS_VALUE REDIS_URL_VALUE

# Keep the COS host firewall rule used by the backend listener.
iptables -C INPUT -p tcp --dport "$PORT" -j ACCEPT 2>/dev/null \
  || iptables -I INPUT -p tcp --dport "$PORT" -j ACCEPT

# Remember either name used by the startup script or the manual deployment.
PREVIOUS_IMAGE=""
for container in chat-isen-backend backend; do
  candidate="$(docker inspect --format '{{.Config.Image}}' "$container" 2>/dev/null || true)"
  if [[ -n "$candidate" ]]; then
    PREVIOUS_IMAGE="$candidate"
    break
  fi
done

remove_backend_containers() {
  docker rm -f chat-isen-backend backend >/dev/null 2>&1 || true
}

start_backend() {
  docker run -d \
    --name chat-isen-backend \
    --restart always \
    --network host \
    --env-file "$SECRETS_FILE" \
    -e "BACKEND_BIND_ADDR=0.0.0.0:$PORT" \
    -e "BACKEND_PORT=$PORT" \
    -e RUST_LOG=info \
    "$1"
}

wait_until_healthy() {
  for attempt in $(seq 1 30); do
    if curl --fail --silent --max-time 3 "http://127.0.0.1:$PORT/health" >/dev/null; then
      return 0
    fi
    sleep 2
  done
  return 1
}

remove_backend_containers
if ! start_backend "$IMAGE"; then
  echo "Could not start new backend image: $IMAGE" >&2
  if [[ -n "$PREVIOUS_IMAGE" ]]; then
    start_backend "$PREVIOUS_IMAGE" || true
  fi
  exit 1
fi

if wait_until_healthy; then
  echo "Backend is healthy on image $IMAGE"
  exit 0
fi

echo "New backend image did not become healthy; rolling back" >&2
docker logs --tail 100 chat-isen-backend >&2 || true
remove_backend_containers
if [[ -n "$PREVIOUS_IMAGE" ]]; then
  start_backend "$PREVIOUS_IMAGE" || true
  wait_until_healthy || true
else
  echo "No previous backend image was running to restore" >&2
fi
exit 1
