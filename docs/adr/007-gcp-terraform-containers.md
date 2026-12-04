# ADR-007: Deployment Platform — GCP, Terraform, and Containers

| | |
|---|---|
| **Status** | Accepted |
| **Date** | 2026-12-04 |
| **Deciders** | chat-isen team |
| **Scope** | Cloud infrastructure, application packaging, backend deployment, and static frontend hosting |
| **Relates to** | ADR-002, ADR-003, ADR-004; `terraform/`; `docs/deployment.md` |

## Context

The project needs a repeatable deployment for a Rust API, a browser client, a relational database, realtime event fan-out, and a separate TURN relay. Infrastructure includes network boundaries, TLS entry, secrets, service identities, and monitoring. The repository currently defines GCP resources with Terraform, packages the backend and supporting services in containers, uses Cloud SQL and Memorystore, and configures Firebase Hosting for static frontend assets.

The current GCP topology is a documented first deployment, not a high-availability design: the backend VM and TURN service are deployed in a single zone, and Redis uses Basic tier by default. These limits are accepted for the current project scope and must be revisited before a high-availability production target.

## Decision

**We will describe and provision the target cloud deployment on GCP with Terraform, run the backend and TURN service as containers, and host the static frontend on Firebase Hosting.**

- Use Terraform as the versioned infrastructure definition for GCP networking, load balancing, service accounts, secrets, Cloud SQL, Memorystore, Artifact Registry, TURN, and hosting resources.
- Package the Rust backend as a Docker image and publish it to Artifact Registry.
- Use Cloud SQL for PostgreSQL and Memorystore for Redis in the GCP deployment.
- Deploy the frontend as static build output to Firebase Hosting.
- Keep credentials in Secret Manager or deployment-time environment configuration, not in Terraform variables committed to the repository.
- Use the documented GitHub Actions Workload Identity Federation path when repository-based deployment is configured.

## Consequences

**Positive**

- Terraform makes infrastructure changes reviewable and repeatable across environments.
- Managed database, cache, artifact, and secret services reduce the operational work of running those components directly on virtual machines.
- Containers keep the backend runtime consistent between local development and deployment.
- Static hosting separates frontend delivery from API compute and can serve the built client without a dedicated application server.
- Workload Identity Federation avoids long-lived service-account keys in the deployment workflow.

**Negative / accepted risks**

- GCP-specific services and IAM configuration create provider coupling and require cloud expertise.
- Terraform state contains infrastructure metadata and must use encrypted storage with restricted access; secret values must stay out of state.
- The initial single-zone topology has availability limits; backend replacement during deployment causes brief downtime.
- Cloud SQL, Memorystore, and TURN relay incur ongoing costs and require operational monitoring.
- Local and cloud networking differ, especially for Coturn and Cloud SQL connectivity, so deployment changes need environment-aware verification.

## Alternatives considered

**A VPS-only deployment** — rejected because:

- *Strengths*: lower initial complexity and potentially lower cost for a small installation.
- *Reasons for rejection*: it would require the team to operate database, cache, secrets, networking, and backup components directly. The repository already contains a GCP deployment model aligned with managed services.

**AWS or Azure** — rejected because:

- *Strengths*: both provide equivalent managed databases, caches, container registries, secrets, and hosting options.
- *Reasons for rejection*: the project has an existing GCP resource design and uses Google Cloud-specific integrations such as Cloud SQL IAM authentication and Firebase Hosting. No requirement currently calls for multi-cloud portability.

**Manual cloud-console provisioning** — rejected because:

- *Strengths*: easy for a first experiment and requires little Terraform knowledge.
- *Reasons for rejection*: manual changes are difficult to review, reproduce, and recover. Terraform provides an auditable source for the infrastructure configuration.

**Kubernetes for the first deployment** — rejected because:

- *Strengths*: orchestration, service discovery, and scaling controls for a larger service fleet.
- *Reasons for rejection*: the current service count and deployment needs do not justify operating a cluster. A container on a managed VM is simpler for this stage.

**Serve the frontend from the Rust backend** — rejected because:

- *Strengths*: one deployment unit and same-origin assets/API routing.
- *Reasons for rejection*: static hosting can deliver frontend assets independently, while the backend remains focused on API and WebSocket traffic. The separate deployment is accepted operational complexity.

## References

- `terraform/README.md`, `terraform/main.tf`, `terraform/firebase.tf`
- `docs/deployment.md`, `docs/observability.md`
- `backend/Dockerfile`, `docker-compose.yml`
