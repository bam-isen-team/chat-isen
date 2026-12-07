# GCP deployment diagram

Deployment view based on the resources declared in `terraform/main.tf` and
`terraform/firebase.tf`. Defaults are region `europe-west9` and zone
`europe-west9-a`; Terraform variables can change them. The backend and TURN
VMs and the Cloud SQL instance are currently zonal, so this is not a
high-availability topology.

```mermaid
flowchart TB
    Browser["Browser<br/>Preact client"]
    OtherPeer["Other browser peer"]
    DNS["DNS records<br/>managed outside this Terraform"]
    GitHub["GitHub Actions<br/>optional when repository WIF is configured"]
    WIF["Workload Identity Federation<br/>GitHub OIDC"]
    DeploySA["GitHub deploy service account"]

    subgraph GCP["GCP project"]
        Firebase["Firebase Hosting<br/>static frontend build"]
        GlobalIP["Global external IP"]
        subgraph LB["Global external Application Load Balancer"]
            TLS["HTTPS proxy + Certificate Manager<br/>when domain_name is configured"]
            HTTP["HTTP proxy<br/>when domain_name is empty"]
            URLMap["Current URL map<br/>default action is HTTPS redirect"]
        end
        BackendService["Backend service<br/>Cloud Armor policy attached<br/>HTTP · health check GET /health"]

        subgraph VPC["VPC · europe-west9 / application subnet"]
            NEG["Zonal network endpoint group<br/>GCE VM IP:port · backend port 8080"]
            subgraph BackendVM["Backend VM · europe-west9-a · Container-Optimized OS"]
                API["Docker container<br/>Rust / Axum monolith<br/>REST + WebSocket"]
                SQLProxy["Cloud SQL Auth Proxy<br/>127.0.0.1:5432<br/>required runtime prerequisite"]
                Metrics["Prometheus metrics listener<br/>127.0.0.1:9090<br/>private; collector not provisioned"]
            end
            Redis["Memorystore for Redis 7<br/>private IP · Basic tier"]
            SQL["Cloud SQL for PostgreSQL 16<br/>private IP · database chatisen<br/>zonal + backups / PITR"]
            subgraph TURNVM["TURN VM · europe-west9-a · Container-Optimized OS"]
                Coturn["Coturn container<br/>STUN/TURN"]
            end
            TURNIP["Static external TURN IP"]
        end

        Secrets["Secret Manager<br/>DB URL · JWT · CORS · Redis URL · TURN secret"]
        Registry["Artifact Registry<br/>backend container image"]
        Bucket["Private Cloud Storage bucket<br/>uniform bucket access"]
        Logging["Cloud Logging<br/>application log sink · 30-day bucket"]
        Monitoring["Cloud Monitoring<br/>writer role granted; no active exporter"]
    end

    Browser -->|"HTTPS: static assets"| Firebase
    Browser -->|"HTTPS / WSS: REST and WebSocket"| GlobalIP
    GlobalIP -->|"when domain_name is configured"| TLS
    GlobalIP -->|"when domain_name is empty"| HTTP
    TLS --> URLMap
    HTTP --> URLMap
    URLMap -.->|"intended backend route; not currently connected in Terraform"| BackendService
    BackendService --> NEG
    NEG --> API

    API -->|"local TCP 5432"| SQLProxy
    SQLProxy -->|"private PostgreSQL connection"| SQL
    API -->|"private TCP 6379 · Pub/Sub"| Redis
    API -->|"HTTPS · read runtime secrets"| Secrets
    API -->|"private scrape endpoint"| Metrics
    BackendVM -->|"pull backend image"| Registry
    API -.->|"optional future file storage; not used by current handlers"| Bucket
    API -->|"logs"| Logging
    Metrics -.->|"export requires a collector; not provisioned"| Monitoring

    Browser -->|"ICE: UDP/TCP 3478; UDP relay range 49152-65535"| TURNIP
    TURNIP --> Coturn
    Coturn -->|"read shared TURN secret at boot"| Secrets
    Browser <-->|"WebRTC media: direct peer path or TURN relay"| OtherPeer
    Browser -.->|"TURN/TLS TCP 443 only when enabled and certificate installed"| TURNIP

    GitHub --> WIF
    WIF --> DeploySA
    DeploySA -->|"push image"| Registry
    DeploySA -->|"IAP / OS Login deployment"| BackendVM
    DeploySA -->|"publish frontend build"| Firebase
    DNS -.->|"A records are configured outside this Terraform"| GlobalIP
    DNS -.->|"optional TURN hostname"| TURNIP

    classDef external fill:#eef2ff,stroke:#6366f1,color:#1e293b
    classDef managed fill:#dcfce7,stroke:#22c55e,color:#1e293b
    classDef compute fill:#dbeafe,stroke:#3b82f6,color:#1e293b
    class Browser,OtherPeer,DNS,GitHub external
    class Firebase,GlobalIP,TLS,HTTP,URLMap,BackendService,Redis,SQL,Secrets,Registry,Bucket,Logging,Monitoring,WIF,DeploySA managed
    class BackendVM,API,SQLProxy,Metrics,NEG,TURNVM,Coturn,TURNIP compute
```

## Deployment notes

- The load balancer has a managed HTTPS certificate only when `domain_name` is
  set. Without it, Terraform provisions the HTTP listener on port 80. The
  diagram shows both conditional paths.
- The Terraform URL map currently has an HTTPS-redirect default action and is
  attached to both proxy variants; the backend service is not referenced by
  that URL map. The dashed edge shows the intended path, but the backend route
  must be wired into the URL map before the load balancer can forward API and
  WebSocket traffic as described in the deployment guide. With no
  `domain_name`, the HTTP-only listener also redirects to HTTPS even though
  Terraform omits the HTTPS proxy, so that fallback path needs correction too.
- The backend VM has no external IP in Terraform and is reached through the
  load balancer and IAP. The Cloud SQL Auth Proxy must be installed and kept
  running on that VM; Terraform currently assumes it is available at
  `127.0.0.1:5432` rather than provisioning it in the startup script.
- The backend exposes Prometheus metrics at `127.0.0.1:9090/metrics`. No
  collector is provisioned in the current Terraform configuration, so the
  Cloud Monitoring metric-writer role alone does not export those metrics.
- The TURN VM has a separate static public IP. TURN/TLS on TCP 443 is
  conditional and disabled by default; UDP/TCP 3478 and the configured UDP
  relay range are allowed directly to that VM.
- Terraform creates the private uploads bucket, but current backend handlers
  do not use it. TURN image defaults to the public `coturn/coturn:4.7` image;
  Artifact Registry stores the backend image by default.
- Memorystore is Basic tier and both VMs and Cloud SQL are zonal in the current
  configuration. This deployment has availability and maintenance limits.
- Firebase Hosting serves the built frontend. Terraform provisions the site,
  while the content is published by `firebase deploy` or the optional GitHub
  Actions workflow.
