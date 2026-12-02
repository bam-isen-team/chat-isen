# GCP Infrastructure

This Terraform configuration follows the diagram: a VPC and subnet in `europe-west9`, a global HTTPS load balancer with a managed certificate and Cloud Armor, a Rust backend VM behind a zonal NEG, a STUN/TURN VM, private PostgreSQL on Cloud SQL, a private storage bucket, Artifact Registry, Secret Manager, IAM, and observability resources.

## Before deployment

- Choose a GCP project with billing enabled and enable the required APIs.
- Provide `project_id`, a DNS name, and the SQL password. Do not commit a tfvars file containing a real secret.
- After the first apply, create a DNS A record pointing to `load_balancer_ip`. The certificate will become active after DNS propagation.
- Publish a backend image to Artifact Registry. The backend must listen on `0.0.0.0:8080` and return `200` from `/health`.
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

## Environment-specific items

GitHub Actions can use Workload Identity Federation when `github_repository` is set. The identity is restricted to that repository and can publish to Artifact Registry and deploy to Firebase Hosting. The workflows still need to be configured in the repository. The Firebase Hosting site itself must be connected to the chosen Firebase project. The file storage bucket is private and uses uniform bucket-level access.

Cloud Armor rules are permissive by default to allow application traffic; add the required abuse protection rules before production. The SQL password supplied through a variable is stored in Terraform state, so use an encrypted state backend with restricted access.
