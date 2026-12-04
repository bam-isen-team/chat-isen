# GCP Infrastructure

This Terraform configuration follows the diagram: a VPC and subnet in `europe-west9`, a global HTTPS load balancer with a managed certificate and Cloud Armor, a Rust backend VM behind a zonal NEG, a private Memorystore for Redis instance for realtime events, a STUN/TURN VM, private PostgreSQL on Cloud SQL, a private storage bucket, Artifact Registry, Secret Manager, IAM, and observability resources.

See [docs/deployment.md](../docs/deployment.md) for the local Compose setup,
TURN secret provisioning, and end-to-end ICE verification steps.

## Before deployment

- Choose a GCP project with billing enabled and enable the required APIs.
- Provide `project_id`. `domain_name` (backend) is optional. The backend VM uses its attached service account and Cloud SQL Auth Proxy for IAM database authentication; no Cloud SQL password is needed. Do not commit a tfvars file containing a real secret.
- If `domain_name` is set, create a DNS A record pointing to `load_balancer_ip` after the first apply; the managed certificate becomes active after DNS propagation. If it is empty, no certificate is created and the load balancer answers over HTTP (port 80) on `load_balancer_ip` only.
- Publish a backend image to Artifact Registry. The backend must listen on `0.0.0.0:8080` and return `200` from `/health`.
- The backend VM runs Container-Optimized OS and starts the container from `backend-startup.sh.tftpl` at boot. It authenticates to Artifact Registry with the VM service account, reads `DATABASE_URL`, `JWT_SECRET`, `CORS_ALLOWED_ORIGINS`, `REDIS_URL` and `TURN_SHARED_SECRET` from Secret Manager, and runs the container with `--network host`. Host networking lets the backend reach the Cloud SQL Auth Proxy on `127.0.0.1:5432` and Memorystore's private IP; the backend must listen on `0.0.0.0:8080` for the load balancer. Logs: `sudo journalctl -u google-startup-scripts` over IAP SSH.
- Terraform creates a private 1 GiB Basic tier Memorystore for Redis instance in the same VPC and region. After `terraform apply`, get its address from `terraform output redis_host` and add a version to the `${app_name}-redis-url` Secret Manager secret with value `redis://<redis_host>:6379/`. Memorystore uses private VPC networking; no Redis port is opened to the public internet. The Basic tier is a single node; choose Standard tier in `terraform/main.tf` if Redis failover is required.
- Keep the Cloud SQL Auth Proxy running as a persistent service on the backend VM with automatic IAM authentication and private IP enabled. It must listen only on `127.0.0.1:5432`; the startup script expects it to be available and does not start a second proxy.
- Add a version to all five secrets (including the TURN shared secret) after initial infrastructure setup. `DATABASE_URL` should use the IAM database username and the local proxy, for example `postgres://chat-isen-backend%40chat-isen.iam@127.0.0.1:5432/chatisen`. Set `CORS_ALLOWED_ORIGINS` to a comma-separated list of allowed frontend origins in Secret Manager. The secrets are created without versions so their values stay out of Terraform state. The backend service account can access only these five secrets. Once CI deployment is configured, publishing a backend image starts it on the VM without a VM reboot.
- Terraform creates the IAM database user and grants its service account the Cloud SQL Client and Instance User roles. Grant SQL access to the application database as a database administrator, then grant matching default privileges for the role that applies migrations. For example, on `chatisen`, grant `CONNECT`, `USAGE` on schema `public`, CRUD permissions on existing tables, and sequence usage/select to the IAM username shown above.
- STUN/TURN: the TURN VM gets a static external IP (`turn_public_ip`), distinct from the load balancer's address, and runs coturn (`turn_image`, default `coturn/coturn:4.7`) from `turn-startup.sh.tftpl` with host networking. Browsers reach it directly, never through the HTTP(S) load balancer. The firewall rule targets only the TURN VM's service account and opens UDP/TCP 3478 and the UDP relay range `turn_udp_ports` (default `49152-65535`, the same range written to coturn's `min-port`/`max-port`). coturn refuses to relay towards private, loopback and link-local ranges so it cannot reach the VPC or the metadata server. The health-check rule targets only the backend service account.
- TURN credentials are temporary (coturn `use-auth-secret`): the backend signs `"<expiry>:<user id>"` with HMAC-SHA1 and hands them out through `GET /calls/{call_id}/ice-servers` to participants of a live call only. Add a version to the `${app_name}-turn-shared-secret` secret (for example `openssl rand -base64 48`); only the backend and TURN service accounts can read it, and the value never appears in Terraform state, metadata or logs. Reboot the TURN VM after rotating it, then restart the backend.
- Optionally set `turn_domain_name` and create its A record towards `turn_public_ip`; otherwise the URLs use the IP. TURN/TLS on TCP 443 stays disabled (`turn_tls_enabled = false`): the load balancer's certificate does not configure coturn. To enable it, provision a certificate for `turn_domain_name` in `/var/lib/coturn-tls/{fullchain,privkey}.pem` on the TURN VM, organize its renewal, then set the variable.
- The backend receives `STUN_URLS`, `TURN_URLS` and `TURN_SHARED_SECRET` from its startup script; CI deployments (`backend-deploy.sh`) read the same settings from the VM metadata and Secret Manager.

## Commands

```sh
cp terraform.tfvars.example terraform.tfvars
# Edit terraform.tfvars, then run:
terraform init
terraform fmt -recursive
terraform plan
terraform apply
```

For an initial iteration, `backend_image` can be omitted, but the default image `backend:latest` must already exist. The VMs run in a single zone, as shown in the diagram; this is not a highly available setup.

## Firebase Hosting (frontend)

`firebase.tf` adds Firebase to the GCP project, creates a dedicated Hosting site (`firebase_hosting_site_id`, default `PROJECT_ID-web`) and, when `frontend_domain_name` is set, attaches that custom domain. It uses the `google-beta` provider. Terraform does not publish the site content: run `npm run build` then `firebase deploy --only hosting` from `frontend/`.

- Set `"site"` in `frontend/firebase.json` to the `firebase_hosting_site_id` output, otherwise `firebase deploy` targets the project's default site.
- `frontend_domain_name` (for example `frontend.example.com`) is served in HTTPS by Firebase Hosting, which issues its own certificate. It must differ from `domain_name` when that one is set. Leave it empty until the domain is known.
- There is no Cloud DNS zone: after `terraform apply`, read the records with `terraform output firebase_hosting_dns_records` and send them to whoever manages the domain. If the list is empty, wait a minute and run `terraform apply -refresh-only`. `terraform output firebase_hosting_custom_domain_state` shows when ownership, hosting and the certificate are `ACTIVE`.
- The GitHub Actions service account (`github_repository`) already has `roles/firebasehosting.admin`.

## Environment-specific items

GitHub Actions uses Workload Identity Federation when `github_repository` is set. The identity is restricted to that repository. Terraform grants its deploy service account permission to publish to Artifact Registry, deploy to Firebase Hosting, and connect to the backend VM over IAP with OS Login. The IAP tunnel permission is limited to the backend VM. Apply Terraform after setting `github_repository` so these permissions and the IAP API are enabled.

The backend workflow publishes both the commit SHA tag and `latest`, then copies `terraform/backend-deploy.sh` to the VM over IAP and deploys the immutable commit SHA image. It fetches the four application secrets from Secret Manager on the VM, replaces the running container without rebooting the VM, checks `/health`, and attempts to restore the previous image if the new one does not become healthy. Container replacement causes a brief interruption on this single VM.

Configure these GitHub Actions variables in the `staging` environment:

| Variable | Value |
| --- | --- |
| `GCP_PROJECT_ID` | GCP project ID (for this setup, `chat-isen`) |
| `GCP_WIF_PROVIDER` | Full Workload Identity Provider resource name from Terraform |
| `GCP_DEPLOY_SERVICE_ACCOUNT` | Email of the deploy service account created by Terraform |
| `GCP_REGION` | Artifact Registry region (for example `europe-west9`) |
| `ARTIFACT_REGISTRY_REPOSITORY` | Repository ID (for this setup, `chat-isen-images`) |

Get the two identity values from the Terraform outputs `github_wif_provider_name` and `github_deploy_service_account_email` after `terraform apply`. Set `github_repository` in `terraform.tfvars` to the exact `OWNER/REPOSITORY` before applying.

The workflow defaults `GCP_ZONE` to `europe-west9-a`, `GCP_BACKEND_VM_NAME` to `chat-isen-backend`, `GCP_APP_NAME` to `chat-isen`, and `BACKEND_PORT` to `8080`. Set those variables too if the Terraform values differ. The frontend workflow continues to use `GCP_PROJECT_ID`, `GCP_WIF_PROVIDER`, `GCP_DEPLOY_SERVICE_ACCOUNT`, and `FIREBASE_HOSTING_SITE_ID`.

The file storage bucket is private and uses uniform bucket-level access.

Cloud Armor rules are permissive by default to allow application traffic; add the required abuse protection rules before production. Use an encrypted Terraform state backend with restricted access.
