# STUN/TURN deployment

Chat ISEN uses Coturn for STUN discovery and TURN media relay. The backend
signs short-lived Coturn REST credentials for authenticated participants of a
ringing or active call. The shared secret stays in the backend and Coturn; it
is never sent to the browser. The browser receives the ICE server list from
`GET /calls/{call_id}/ice-servers`.

## Local development with Docker Compose

The local Coturn container uses Linux host networking and listens only on
`127.0.0.1`. This keeps the UDP relay ports reachable from a browser on the
same machine without publishing a large port range through Docker. It is a
development setup, not a way to expose TURN to other devices.

1. Copy the sample environment and create a local secret:

   ```sh
   cp .env.example .env
   openssl rand -base64 48
   ```

   Put the generated value in `.env` as `TURN_SHARED_SECRET`. Keep this local
   value out of Git and do not reuse it in GCP.

2. Start the application services:

   ```sh
   docker compose up --build
   ```

   The backend and Coturn use `stun:127.0.0.1:3478` and
   `turn:127.0.0.1:3478`. Coturn relays over UDP ports `49152–49200` by
   default. Change `TURN_MIN_PORT` and `TURN_MAX_PORT` together if more local
   allocations are needed. A host firewall must allow loopback traffic on
   UDP/TCP 3478 and the configured UDP relay range.

3. Start the frontend as described in [frontend/README.md](../frontend/README.md).
   The backend endpoint is ready for a WebRTC client: during a ringing or
   active call, the caller and callee can request ICE servers with their access
   token from `GET /calls/{call_id}/ice-servers`. The response's `ice_servers`
   value is the browser's `RTCPeerConnection` `iceServers` configuration. The
   current frontend does not yet create an `RTCPeerConnection`; local peers must
   be on the same machine because this Coturn instance advertises loopback
   candidates.

To inspect local Coturn startup and allocations, use:

```sh
docker compose logs -f coturn
```

The local configuration permits loopback relay peers so that two browser tabs
on one development machine can exercise TURN. Production uses the hardened
Terraform configuration, which denies loopback, private, link-local,
carrier-grade NAT, and multicast destinations.

## GCP deployment

The Terraform setup creates a dedicated TURN VM with a static public IP in the
VPC. Browsers connect to that IP or its DNS name directly; STUN/TURN traffic
does not pass through the HTTPS load balancer. The VPC firewall targets only
the TURN VM's service account and allows:

- UDP and TCP 3478 for STUN/TURN.
- The configured UDP relay range (`turn_udp_ports`, default `49152-65535`).
- TCP 443 only when `turn_tls_enabled = true` and a Coturn TLS certificate is
  installed on the VM.

The TCP 443 listener follows the supplied GCP architecture diagram and uses a
different public IP from the backend load balancer. The issue's example port
5349 is not needed for this layout. Coturn's TURN/TLS URL is
`turns:<turn-domain>:443?transport=tcp`.

### Provisioning

1. Apply `terraform/` as described in [terraform/README.md](../terraform/README.md).
   Read the TURN address and secret resource name from Terraform outputs:

   ```sh
   cd terraform
   terraform output turn_public_ip
   terraform output secret_resource_names
   ```

2. If using a DNS name, create its A record pointing to `turn_public_ip` and
   set `turn_domain_name` in the Terraform variables. The load balancer's
   managed certificate does not cover the separate TURN VM.

3. Create a version of the `${app_name}-turn-shared-secret` Secret Manager
   secret. Generate a new value for GCP; do not reuse the local secret. For the
   default `app_name`, a temporary file keeps the value out of the command
   line:

   ```sh
   GCP_PROJECT_ID="your-project-id"
   APP_NAME="chat-isen"
   SECRET_FILE="$(mktemp)"
   trap 'rm -f "$SECRET_FILE"' EXIT
   umask 077
   openssl rand -base64 48 > "$SECRET_FILE"
   gcloud secrets versions add "${APP_NAME}-turn-shared-secret" \
     --project="$GCP_PROJECT_ID" --data-file="$SECRET_FILE"
   ```

   Do not put the value in Terraform variables, instance metadata, logs, or
   this repository. The backend and TURN service accounts already have
   narrowly scoped access to that secret.

4. Reboot the TURN VM after the secret version exists so its startup script can
   retrieve the secret and start Coturn. The backend deployment reads the same
   Secret Manager version and receives `STUN_URLS` and `TURN_URLS` from
   Terraform metadata. Restart or redeploy the backend after rotating the
   shared secret so both services use the same value.

5. For TURN/TLS fallback, first provision and maintain a certificate for
   `turn_domain_name` at
   `/var/lib/coturn-tls/fullchain.pem` and
   `/var/lib/coturn-tls/privkey.pem` on the TURN VM. Set
   `turn_tls_enabled = true`, apply Terraform, and reboot the TURN VM so the
   startup script opens TCP 443 and mounts the certificate into Coturn. Arrange
   certificate renewal and restart `chat-isen-turn` after each renewal.
   Leave TLS disabled until certificate installation and renewal are working.

The TURN startup script writes its Coturn configuration to a root-only
temporary directory, fetches the shared secret from Secret Manager at boot,
and removes the secret from its shell environment after creating the config.
The firewall and Coturn peer-deny rules prevent TURN from being used to reach
private or local network services. Review [terraform/README.md](../terraform/README.md)
for the rest of the GCP setup and operational details.

## Verification

1. Make a ringing or active call between two authenticated users. Call
   `GET /calls/{call_id}/ice-servers` as each participant and confirm the
   response contains a STUN URL and temporary TURN `username` and `credential`.
   A non-participant should receive `403`, and a finished call should no longer
   return credentials.
2. Use a WebRTC ICE candidate gathering tool or the browser's WebRTC diagnostics
   with those returned values. Confirm a `srflx` candidate appears for STUN.
3. Force relay-only ICE gathering in a diagnostic client and confirm a `relay`
   candidate appears. On GCP, repeat from a network that blocks direct
   peer-to-peer paths; TURN/TLS on TCP 443 is the fallback for networks that
   block UDP and nonstandard TCP ports.
4. Check Coturn logs on the VM and confirm allocations are authenticated. Also
   confirm no relay allocation can target a loopback or private address.

The `ice-servers` endpoint and TURN credentials are call-scoped. Credentials
expire after `TURN_CREDENTIAL_TTL_SECS` (four hours by default); clients should
fetch a fresh response for each new call.
