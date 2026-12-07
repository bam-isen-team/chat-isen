variable "project_id" {
  description = "ID of the GCP project to deploy into."
  type        = string
}

variable "region" {
  description = "GCP region. The diagram indicates europe-west9 (Paris)."
  type        = string
  default     = "europe-west9"
}

variable "zone" {
  description = "Zone for the backend and TURN VMs."
  type        = string
  default     = "europe-west9-a"
}

variable "app_name" {
  description = "Short lowercase prefix used in resource names."
  type        = string
  default     = "chat-isen"
}

variable "domain_name" {
  description = "DNS name served by the HTTPS load balancer (managed certificate). Point its A record to the output IP. Leave empty while the backend has no domain: the load balancer is then served over HTTP on its IP only."
  type        = string
  default     = ""
}

variable "frontend_domain_name" {
  description = "Custom domain for the frontend on Firebase Hosting, for example chat.example.com. Must differ from domain_name. Leave empty until the domain is known."
  type        = string
  default     = ""
}

variable "firebase_hosting_site_id" {
  description = "Globally unique Firebase Hosting site ID (lowercase letters, digits and hyphens). Defaults to PROJECT_ID-web."
  type        = string
  default     = ""
  validation {
    condition     = var.firebase_hosting_site_id == "" || can(regex("^[a-z0-9][a-z0-9-]{4,28}[a-z0-9]$", var.firebase_hosting_site_id))
    error_message = "firebase_hosting_site_id must be 6 to 30 characters: lowercase letters, digits and hyphens."
  }
}

variable "network_cidr" {
  description = "Primary VPC subnet CIDR."
  type        = string
  default     = "10.20.0.0/20"
}

variable "backend_image" {
  description = "Container image URL in Artifact Registry, for example europe-west9-docker.pkg.dev/PROJECT/chat-isen/backend:latest. Configure the VM image/startup to run it."
  type        = string
  default     = ""
}

variable "backend_port" {
  description = "HTTP port exposed by the backend container/VM and health check."
  type        = number
  default     = 8080
}

variable "turn_image" {
  description = "coturn container image run by the STUN/TURN VM startup script."
  type        = string
  default     = "docker.io/coturn/coturn:4.7"
}

variable "turn_domain_name" {
  description = "Public DNS name of the STUN/TURN server (A record to the turn_public_ip output). Empty: clients use the static IP."
  type        = string
  default     = ""
}

variable "turn_tls_enabled" {
  description = "Enable TURN/TLS on TCP 443. Requires a certificate for turn_domain_name in /var/lib/coturn-tls on the VM (fullchain.pem, privkey.pem) and its renewal; keep false until then."
  type        = bool
  default     = false
}

variable "github_repository" {
  description = "GitHub repository in OWNER/NAME format allowed to use Workload Identity Federation. Leave empty to omit CI identity resources."
  type        = string
  default     = ""
}

variable "turn_udp_ports" {
  description = "TURN relay UDP port range, used both by coturn (min-port/max-port) and by the firewall."
  type        = string
  default     = "49152-65535"
  validation {
    condition     = can(regex("^[0-9]+-[0-9]+$", var.turn_udp_ports))
    error_message = "turn_udp_ports must look like 49152-65535."
  }
}

variable "sql_tier" {
  description = "Cloud SQL machine tier. db-perf-optimized-N-* tiers are Enterprise Plus; db-custom-* tiers are not accepted with it."
  type        = string
  default     = "db-perf-optimized-N-2"
}

variable "backend_machine_type" {
  type    = string
  default = "e2-standard-2"
}

variable "turn_machine_type" {
  type    = string
  default = "e2-standard-2"
}

variable "labels" {
  type    = map(string)
  default = { app = "chat-isen", managed-by = "terraform" }
}

variable "alert_emails" {
  description = "Liste des emails recevant les alertes Cloud Monitoring"
  type        = list(string)
  default     = ["putzangel6@gmail.com"]
}