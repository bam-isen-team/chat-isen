# GCP Infrastructure

This Terraform configuration follows the diagram: a VPC and subnet in `europe-west9`, a global HTTPS load balancer with a managed certificate and Cloud Armor, a Rust backend VM behind a zonal NEG, a STUN/TURN VM, private PostgreSQL on Cloud SQL, a private storage bucket, Artifact Registry, Secret Manager, IAM, and observability resources.

## Before deployment

- Choose a GCP project with billing enabled and enable the required APIs.
- Provide `project_id` and the SQL password. `domain_name` (backend) is optional. Do not commit a tfvars file containing a real secret.
- If `domain_name` is set, create a DNS A record pointing to `load_balancer_ip` after the first apply; the managed certificate becomes active after DNS propagation. If it is empty, no certificate is created and the load balancer answers over HTTP (port 80) on `load_balancer_ip` only.
- Publish a backend image to Artifact Registry. The backend must listen on `0.0.0.0:8080` and return `200` from `/health`.
- The backend VM runs Container-Optimized OS and starts the container from a startup script (`backend-startup.sh.tftpl`): it authenticates to Artifact Registry with the VM service account, retries `docker pull` for about 10 minutes, then runs `docker run` with `BACKEND_BIND_ADDR`. Logs: `sudo journalctl -u google-startup-scripts` over IAP SSH. After pushing a new `latest` image, reboot the VM (or rerun the script) to pull it.
- After deployment, add a version to each of the two secrets (`DATABASE_URL` and `JWT_SECRET`) and configure the container to read them at startup. The secrets are created without versions so their values stay out of Terraform state. The backend service account can access only these two secrets.
- Configure TURN with temporary credentials (TURN REST) and the relay port range `49152-65535`. This repository does not include a TURN image.

## Commands

```sh
cp terraform.tfvars.example terraform.tfvars
# Edit terraform.tfvars, then run:
terraform init
terraform fmt -recursive
terraform plan
terraform apply
```

For an initial iteration, `backend_image` can be omitted, but the default image `backend:latest` must already exist. Set `turn_image` to run a TURN container. The VMs run in a single zone, as shown in the diagram; this is not a highly available setup.

## Firebase Hosting (frontend)

`firebase.tf` adds Firebase to the GCP project, creates a dedicated Hosting site (`firebase_hosting_site_id`, default `PROJECT_ID-web`) and, when `frontend_domain_name` is set, attaches that custom domain. It uses the `google-beta` provider. Terraform does not publish the site content: run `npm run build` then `firebase deploy --only hosting` from `frontend/`.

- Set `"site"` in `frontend/firebase.json` to the `firebase_hosting_site_id` output, otherwise `firebase deploy` targets the project's default site.
- `frontend_domain_name` (for example `bam.isen.fedyna.fr`) is served in HTTPS by Firebase Hosting, which issues its own certificate. It must differ from `domain_name` when that one is set. Leave it empty until the domain is known.
- There is no Cloud DNS zone: after `terraform apply`, read the records with `terraform output firebase_hosting_dns_records` and send them to whoever manages the domain. If the list is empty, wait a minute and run `terraform apply -refresh-only`. `terraform output firebase_hosting_custom_domain_state` shows when ownership, hosting and the certificate are `ACTIVE`.
- The GitHub Actions service account (`github_repository`) already has `roles/firebasehosting.admin`.

## Environment-specific items

GitHub Actions can use Workload Identity Federation when `github_repository` is set. The identity is restricted to that repository and can publish to Artifact Registry and deploy to Firebase Hosting. The workflows still need to be configured in the repository. The file storage bucket is private and uses uniform bucket-level access.

Cloud Armor rules are permissive by default to allow application traffic; add the required abuse protection rules before production. The SQL password supplied through a variable is stored in Terraform state, so use an encrypted state backend with restricted access.
