resource "google_compute_network" "vpc" {
  name                    = "${var.app_name}-vpc"
  auto_create_subnetworks = false
  depends_on              = [google_project_service.apis]
}

resource "google_compute_subnetwork" "app" {
  name                     = "${var.app_name}-subnet"
  region                   = var.region
  network                  = google_compute_network.vpc.id
  ip_cidr_range            = var.network_cidr
  private_ip_google_access = true
}

resource "google_compute_global_address" "lb" {
  name = "${var.app_name}-lb-ip"
}

resource "google_compute_global_address" "private_service_access" {
  name          = "${var.app_name}-sql-private-range"
  purpose       = "VPC_PEERING"
  address_type  = "INTERNAL"
  prefix_length = 16
  network       = google_compute_network.vpc.id
}

resource "google_service_networking_connection" "private_vpc_connection" {
  network                 = google_compute_network.vpc.id
  service                 = "servicenetworking.googleapis.com"
  reserved_peering_ranges = [google_compute_global_address.private_service_access.name]
  depends_on              = [google_project_service.apis]
}

resource "google_compute_firewall" "backend_from_lb" {
  name      = "${var.app_name}-allow-lb-health-checks"
  network   = google_compute_network.vpc.name
  direction = "INGRESS"
  priority  = 1000
  source_ranges = [
    "35.191.0.0/16",
    "130.211.0.0/22",
  ]
  target_service_accounts = [google_service_account.backend.email]
  allow {
    protocol = "tcp"
    ports    = [tostring(var.backend_port)]
  }
}

# STUN/TURN is reached directly by browsers, never through the HTTP(S) load
# balancer. Only the TURN VM is targeted (by its service account), and only
# with the ports coturn really listens on: 3478 UDP/TCP and the UDP relay
# range configured in coturn. TCP 443 (TURN/TLS) opens only once a certificate
# is provisioned on the VM (turn_tls_enabled).
resource "google_compute_firewall" "turn" {
  name                    = "${var.app_name}-turn-ingress"
  network                 = google_compute_network.vpc.name
  direction               = "INGRESS"
  priority                = 1000
  source_ranges           = ["0.0.0.0/0"]
  target_service_accounts = [google_service_account.turn.email]
  allow {
    protocol = "udp"
    ports    = ["3478", var.turn_udp_ports]
  }
  allow {
    protocol = "tcp"
    ports    = var.turn_tls_enabled ? ["3478", "443"] : ["3478"]
  }
}

# Static public address of the TURN VM, distinct from the load balancer's
# global address (both may listen on 443). Point turn_domain_name here.
resource "google_compute_address" "turn" {
  name         = "${var.app_name}-turn-ip"
  region       = var.region
  address_type = "EXTERNAL"
  network_tier = "PREMIUM"
  depends_on   = [google_project_service.apis]
}

resource "google_compute_firewall" "iap_ssh" {
  name                    = "${var.app_name}-iap-ssh"
  network                 = google_compute_network.vpc.name
  direction               = "INGRESS"
  source_ranges           = ["35.235.240.0/20"]
  target_service_accounts = [google_service_account.backend.email, google_service_account.turn.email]
  allow {
    protocol = "tcp"
    ports    = ["22"]
  }
}

resource "google_sql_database_instance" "postgres" {
  name                = "${var.app_name}-postgres"
  region              = var.region
  database_version    = "POSTGRES_16"
  deletion_protection = true
  settings {
    tier              = var.sql_tier
    availability_type = "ZONAL"
    disk_type         = "PD_SSD"
    disk_size         = 20
    disk_autoresize   = true
    database_flags {
      name  = "cloudsql.iam_authentication"
      value = "on"
    }
    backup_configuration {
      enabled                        = true
      point_in_time_recovery_enabled = true
    }
    ip_configuration {
      ipv4_enabled                                  = false
      private_network                               = google_compute_network.vpc.id
      enable_private_path_for_google_cloud_services = true
    }
    user_labels = var.labels
  }
  depends_on = [google_service_networking_connection.private_vpc_connection]
}

resource "google_sql_database" "app" {
  name     = "chatisen"
  instance = google_sql_database_instance.postgres.name
}

resource "google_sql_user" "app" {
  name     = google_service_account.backend.email
  instance = google_sql_database_instance.postgres.name
  type     = "CLOUD_IAM_SERVICE_ACCOUNT"
}

# Shared Pub/Sub broker for backend replicas in the VPC.
resource "google_redis_instance" "realtime" {
  name               = "${var.app_name}-realtime"
  display_name       = "${var.app_name} realtime event bus"
  region             = var.region
  tier               = "BASIC"
  memory_size_gb     = 1
  redis_version      = "REDIS_7_0"
  connect_mode       = "PRIVATE_SERVICE_ACCESS"
  authorized_network = google_compute_network.vpc.id
  labels             = var.labels

  depends_on = [
    google_project_service.apis,
    google_service_networking_connection.private_vpc_connection,
  ]
}

resource "google_storage_bucket" "uploads" {
  name                        = "${var.project_id}-${var.app_name}-files"
  location                    = var.region
  uniform_bucket_level_access = true
  public_access_prevention    = "enforced"
  force_destroy               = false
  labels                      = var.labels
}

resource "google_artifact_registry_repository" "docker" {
  location      = var.region
  repository_id = "${var.app_name}-images"
  description   = "Docker images for the Chat ISEN backend and TURN service"
  format        = "DOCKER"
  labels        = var.labels
}

resource "google_service_account" "backend" {
  account_id   = "${var.app_name}-backend"
  display_name = "Chat ISEN backend VM"
}

resource "google_service_account" "turn" {
  account_id   = "${var.app_name}-turn"
  display_name = "Chat ISEN STUN/TURN VM"
}

resource "google_project_iam_member" "backend_logs" {
  project = var.project_id
  role    = "roles/logging.logWriter"
  member  = "serviceAccount:${google_service_account.backend.email}"
}

resource "google_project_iam_member" "backend_metrics" {
  project = var.project_id
  role    = "roles/monitoring.metricWriter"
  member  = "serviceAccount:${google_service_account.backend.email}"
}

resource "google_project_iam_member" "backend_cloudsql_client" {
  project = var.project_id
  role    = "roles/cloudsql.client"
  member  = "serviceAccount:${google_service_account.backend.email}"
}

resource "google_project_iam_member" "backend_cloudsql_instance_user" {
  project = var.project_id
  role    = "roles/cloudsql.instanceUser"
  member  = "serviceAccount:${google_service_account.backend.email}"
}

resource "google_project_iam_member" "backend_artifact_reader" {
  project = var.project_id
  role    = "roles/artifactregistry.reader"
  member  = "serviceAccount:${google_service_account.backend.email}"
}

resource "google_secret_manager_secret" "database_url" {
  secret_id = "${var.app_name}-database-url"
  replication {
    auto {}
  }
}

resource "google_secret_manager_secret" "redis_url" {
  secret_id = "${var.app_name}-redis-url"
  replication {
    auto {}
  }
}

resource "google_secret_manager_secret_iam_member" "database_url_accessor" {
  secret_id = google_secret_manager_secret.database_url.id
  role      = "roles/secretmanager.secretAccessor"
  member    = "serviceAccount:${google_service_account.backend.email}"
}

resource "google_secret_manager_secret_iam_member" "redis_url_accessor" {
  secret_id = google_secret_manager_secret.redis_url.id
  role      = "roles/secretmanager.secretAccessor"
  member    = "serviceAccount:${google_service_account.backend.email}"
}

resource "google_secret_manager_secret_iam_member" "jwt_accessor" {
  secret_id = google_secret_manager_secret.jwt_secret.id
  role      = "roles/secretmanager.secretAccessor"
  member    = "serviceAccount:${google_service_account.backend.email}"
}

resource "google_secret_manager_secret_iam_member" "cors_origins_accessor" {
  secret_id = google_secret_manager_secret.cors_origins.id
  role      = "roles/secretmanager.secretAccessor"
  member    = "serviceAccount:${google_service_account.backend.email}"
}

# Shared with coturn (static-auth-secret) to sign time-limited TURN
# credentials. Only the backend (signs) and the TURN VM (verifies) read it.
resource "google_secret_manager_secret" "turn_shared_secret" {
  secret_id = "${var.app_name}-turn-shared-secret"
  replication {
    auto {}
  }
}

resource "google_secret_manager_secret_iam_member" "turn_secret_backend_accessor" {
  secret_id = google_secret_manager_secret.turn_shared_secret.id
  role      = "roles/secretmanager.secretAccessor"
  member    = "serviceAccount:${google_service_account.backend.email}"
}

resource "google_secret_manager_secret_iam_member" "turn_secret_turn_accessor" {
  secret_id = google_secret_manager_secret.turn_shared_secret.id
  role      = "roles/secretmanager.secretAccessor"
  member    = "serviceAccount:${google_service_account.turn.email}"
}

resource "google_secret_manager_secret" "jwt_secret" {
  secret_id = "${var.app_name}-jwt-secret"
  replication {
    auto {}
  }
}

resource "google_secret_manager_secret" "cors_origins" {
  secret_id = "${var.app_name}-cors-allowed-origins"
  replication {
    auto {}
  }
}

locals {
  # Browsers reach TURN by its DNS name when one is configured, else by its static IP.
  turn_host      = var.turn_domain_name != "" ? var.turn_domain_name : google_compute_address.turn.address
  turn_port_span = split("-", var.turn_udp_ports)
  stun_urls      = ["stun:${local.turn_host}:3478"]
  turn_urls = concat(
    ["turn:${local.turn_host}:3478?transport=udp", "turn:${local.turn_host}:3478?transport=tcp"],
    var.turn_tls_enabled ? ["turns:${local.turn_host}:443?transport=tcp"] : [],
  )
}

locals {
  backend_image = var.backend_image != "" ? var.backend_image : "${var.region}-docker.pkg.dev/${var.project_id}/${google_artifact_registry_repository.docker.repository_id}/backend:latest"
}

resource "google_compute_instance" "backend" {
  name         = "${var.app_name}-backend"
  zone         = var.zone
  machine_type = var.backend_machine_type
  tags         = ["${var.app_name}-backend"]
  boot_disk {
    initialize_params { image = "cos-cloud/cos-stable" }
  }
  network_interface {
    subnetwork = google_compute_subnetwork.app.id
  }
  service_account {
    email  = google_service_account.backend.email
    scopes = ["cloud-platform"]
  }
  metadata = {
    # Container-Optimized OS runs this script at every boot: docker pull + docker run.
    startup-script = replace(templatefile("${path.module}/backend-startup.sh.tftpl", {
      image           = local.backend_image
      registry_host   = split("/", local.backend_image)[0]
      port            = var.backend_port
      project_id      = var.project_id
      database_secret = google_secret_manager_secret.database_url.secret_id
      jwt_secret      = google_secret_manager_secret.jwt_secret.secret_id
      cors_secret     = google_secret_manager_secret.cors_origins.secret_id
      redis_secret    = google_secret_manager_secret.redis_url.secret_id
      turn_secret     = google_secret_manager_secret.turn_shared_secret.secret_id
      stun_urls       = join(",", local.stun_urls)
      turn_urls       = join(",", local.turn_urls)
    }), "\r\n", "\n")
    enable-oslogin = "TRUE"
    # Read by backend-deploy.sh (CI deployments) to keep the TURN settings.
    turn-secret-name = google_secret_manager_secret.turn_shared_secret.secret_id
    stun-urls        = join(",", local.stun_urls)
    turn-urls        = join(",", local.turn_urls)
  }
  labels = var.labels
  depends_on = [
    google_project_iam_member.backend_artifact_reader,
    google_project_iam_member.backend_cloudsql_client,
    google_project_iam_member.backend_cloudsql_instance_user,
    google_sql_user.app,
    google_secret_manager_secret_iam_member.database_url_accessor,
    google_secret_manager_secret_iam_member.redis_url_accessor,
    google_secret_manager_secret_iam_member.jwt_accessor,
    google_secret_manager_secret_iam_member.cors_origins_accessor,
    google_secret_manager_secret_iam_member.turn_secret_backend_accessor,
  ]
}

resource "google_compute_instance" "turn" {
  name         = "${var.app_name}-turn"
  zone         = var.zone
  machine_type = var.turn_machine_type
  tags         = ["${var.app_name}-turn"]
  boot_disk {
    initialize_params { image = "cos-cloud/cos-stable" }
  }
  network_interface {
    subnetwork = google_compute_subnetwork.app.id
    access_config {
      nat_ip       = google_compute_address.turn.address
      network_tier = "PREMIUM"
    }
  }
  service_account {
    email  = google_service_account.turn.email
    scopes = ["cloud-platform"]
  }
  metadata = {
    # Container-Optimized OS runs this script at every boot: reads the shared
    # secret from Secret Manager, then runs coturn with host networking.
    startup-script = replace(templatefile("${path.module}/turn-startup.sh.tftpl", {
      image       = var.turn_image
      project_id  = var.project_id
      turn_secret = google_secret_manager_secret.turn_shared_secret.secret_id
      external_ip = google_compute_address.turn.address
      realm       = var.turn_domain_name != "" ? var.turn_domain_name : var.app_name
      min_port    = local.turn_port_span[0]
      max_port    = local.turn_port_span[1]
      tls_enabled = var.turn_tls_enabled
    }), "\r\n", "\n")
    enable-oslogin = "TRUE"
  }
  labels     = var.labels
  depends_on = [google_secret_manager_secret_iam_member.turn_secret_turn_accessor]
}

resource "google_compute_health_check" "backend" {
  name                = "${var.app_name}-backend-health"
  check_interval_sec  = 10
  timeout_sec         = 3600
  healthy_threshold   = 2
  unhealthy_threshold = 3
  http_health_check {
    port         = var.backend_port
    request_path = "/health"
  }
}

resource "google_compute_network_endpoint_group" "backend" {
  name                  = "${var.app_name}-backend-neg"
  zone                  = var.zone
  network               = google_compute_network.vpc.id
  subnetwork            = google_compute_subnetwork.app.id
  network_endpoint_type = "GCE_VM_IP_PORT"
  default_port          = var.backend_port
}

resource "google_compute_network_endpoint" "backend" {
  network_endpoint_group = google_compute_network_endpoint_group.backend.name
  zone                   = var.zone
  instance               = google_compute_instance.backend.name
  ip_address             = google_compute_instance.backend.network_interface[0].network_ip
  port                   = var.backend_port
  lifecycle {
    replace_triggered_by = [google_compute_instance.backend.id]
  }
}

resource "google_compute_backend_service" "backend" {
  name                  = "${var.app_name}-backend-service"
  protocol              = "HTTP"
  load_balancing_scheme = "EXTERNAL_MANAGED"
  port_name             = "http"
  timeout_sec           = 60
  health_checks         = [google_compute_health_check.backend.id]
  security_policy       = google_compute_security_policy.armor.id
  backend {
    group = google_compute_network_endpoint_group.backend.id
    # Zonal NEGs (GCE_VM_IP_PORT) do not support UTILIZATION: use RATE (requests per second per endpoint).
    balancing_mode        = "RATE"
    max_rate_per_endpoint = 1000
  }
}

resource "google_compute_security_policy" "armor" {
  name = "${var.app_name}-armor"
  type = "CLOUD_ARMOR"
rule {
  action   = "rate_based_ban"
  priority = 1000
  match {
    expr {
      expression = "request.path.matches('^/auth/login')"
    }
  }
  rate_limit_options {
    conform_action = "allow"
    exceed_action  = "deny(429)"
    enforce_on_key = "IP"
    rate_limit_threshold {
      count        = 10
      interval_sec = 60
    }
    ban_duration_sec = 300
  }
  description = "Rate limiting sur /auth/login (T17)"
}
}

# These resources are now optional (count): keep existing state entries instead of recreating them.
moved {
  from = google_certificate_manager_certificate.https
  to   = google_certificate_manager_certificate.https[0]
}

moved {
  from = google_certificate_manager_certificate_map.https
  to   = google_certificate_manager_certificate_map.https[0]
}

moved {
  from = google_certificate_manager_certificate_map_entry.https
  to   = google_certificate_manager_certificate_map_entry.https[0]
}

moved {
  from = google_compute_target_https_proxy.https
  to   = google_compute_target_https_proxy.https[0]
}

moved {
  from = google_compute_global_forwarding_rule.https
  to   = google_compute_global_forwarding_rule.https[0]
}

resource "google_certificate_manager_certificate" "https" {
  count       = var.domain_name == "" ? 0 : 1
  name        = "${var.app_name}-cert"
  description = "Managed TLS certificate for ${var.domain_name}"
  scope       = "DEFAULT"
  managed {
    domains = [var.domain_name]
  }
  depends_on = [google_project_service.apis]
}

resource "google_certificate_manager_certificate_map" "https" {
  count = var.domain_name == "" ? 0 : 1
  name  = "${var.app_name}-cert-map"
}

resource "google_certificate_manager_certificate_map_entry" "https" {
  count        = var.domain_name == "" ? 0 : 1
  name         = "${var.app_name}-cert-entry"
  map          = google_certificate_manager_certificate_map.https[0].name
  certificates = [google_certificate_manager_certificate.https[0].id]
  hostname     = var.domain_name
}

resource "google_compute_url_map" "https" {
name = "chat-isen-http-redirect-map"

  default_url_redirect {
    https_redirect         = true
    redirect_response_code = "MOVED_PERMANENTLY_DEFAULT"
    strip_query            = false
  }
}

resource "google_compute_target_https_proxy" "https" {
  count           = var.domain_name == "" ? 0 : 1
  name            = "${var.app_name}-https-proxy"
  url_map         = google_compute_url_map.https.id
  certificate_map = "//certificatemanager.googleapis.com/${google_certificate_manager_certificate_map.https[0].id}"
}

resource "google_compute_global_forwarding_rule" "https" {
  count                 = var.domain_name == "" ? 0 : 1
  name                  = "${var.app_name}-https-forwarding-rule"
  ip_address            = google_compute_global_address.lb.address
  target                = google_compute_target_https_proxy.https[0].id
  port_range            = "443"
  load_balancing_scheme = "EXTERNAL_MANAGED"
  network_tier          = "PREMIUM"
}

# Without a backend domain there is no managed certificate: the load balancer is reachable over HTTP on its IP.
resource "google_compute_target_http_proxy" "http" {
  count   = var.domain_name == "" ? 1 : 0
  name    = "${var.app_name}-http-proxy"
  url_map = google_compute_url_map.https.id
}

resource "google_compute_global_forwarding_rule" "http" {
  count                 = var.domain_name == "" ? 1 : 0
  name                  = "${var.app_name}-http-forwarding-rule"
  ip_address            = google_compute_global_address.lb.address
  target                = google_compute_target_http_proxy.http[0].id
  port_range            = "80"
  load_balancing_scheme = "EXTERNAL_MANAGED"
}

resource "google_logging_project_sink" "application" {
  name                   = "${var.app_name}-application-logs"
  destination            = "logging.googleapis.com/projects/${var.project_id}/locations/global/buckets/${google_logging_project_bucket_config.application.bucket_id}"
  filter                 = "resource.type=\"gce_instance\" AND resource.labels.project_id=\"${var.project_id}\""
  unique_writer_identity = true
}

resource "google_logging_project_bucket_config" "application" {
  project        = var.project_id
  location       = "global"
  bucket_id      = "${var.app_name}-application"
  retention_days = 30
}

resource "google_iam_workload_identity_pool" "github" {
  count                     = var.github_repository == "" ? 0 : 1
  workload_identity_pool_id = "${var.app_name}-github"
  display_name              = "${var.app_name} GitHub Actions"
}

resource "google_iam_workload_identity_pool_provider" "github" {
  count                              = var.github_repository == "" ? 0 : 1
  workload_identity_pool_id          = google_iam_workload_identity_pool.github[0].workload_identity_pool_id
  workload_identity_pool_provider_id = "github-actions"
  display_name                       = "GitHub Actions OIDC"
  attribute_mapping = {
    "google.subject"       = "assertion.sub"
    "attribute.repository" = "assertion.repository"
  }
  attribute_condition = "assertion.repository == '${var.github_repository}'"
  oidc {
    issuer_uri = "https://token.actions.githubusercontent.com"
  }
}

resource "google_service_account" "github_deploy" {
  count        = var.github_repository == "" ? 0 : 1
  account_id   = "${var.app_name}-github-deploy"
  display_name = "${var.app_name} GitHub Actions deploy"
}

resource "google_service_account_iam_member" "github_wif" {
  count              = var.github_repository == "" ? 0 : 1
  service_account_id = google_service_account.github_deploy[0].name
  role               = "roles/iam.workloadIdentityUser"
  member             = "principalSet://iam.googleapis.com/${google_iam_workload_identity_pool.github[0].name}/attribute.repository/${var.github_repository}"
}

resource "google_project_iam_member" "github_artifact_writer" {
  count   = var.github_repository == "" ? 0 : 1
  project = var.project_id
  role    = "roles/artifactregistry.writer"
  member  = "serviceAccount:${google_service_account.github_deploy[0].email}"
}

resource "google_project_iam_member" "github_firebase_deployer" {
  count   = var.github_repository == "" ? 0 : 1
  project = var.project_id
  role    = "roles/firebasehosting.admin"
  member  = "serviceAccount:${google_service_account.github_deploy[0].email}"
}

resource "google_project_iam_member" "github_compute_viewer" {
  count   = var.github_repository == "" ? 0 : 1
  project = var.project_id
  role    = "roles/compute.viewer"
  member  = "serviceAccount:${google_service_account.github_deploy[0].email}"
}

resource "google_iap_tunnel_instance_iam_member" "github_backend_iap_tunnel" {
  count    = var.github_repository == "" ? 0 : 1
  project  = var.project_id
  zone     = var.zone
  instance = google_compute_instance.backend.name
  role     = "roles/iap.tunnelResourceAccessor"
  member   = "serviceAccount:${google_service_account.github_deploy[0].email}"
}

resource "google_compute_instance_iam_member" "github_backend_os_login" {
  count         = var.github_repository == "" ? 0 : 1
  project       = var.project_id
  zone          = var.zone
  instance_name = google_compute_instance.backend.name
  role          = "roles/compute.osAdminLogin"
  member        = "serviceAccount:${google_service_account.github_deploy[0].email}"
}

resource "google_service_account_iam_member" "github_backend_service_account_user" {
  count              = var.github_repository == "" ? 0 : 1
  service_account_id = google_service_account.backend.name
  role               = "roles/iam.serviceAccountUser"
  member             = "serviceAccount:${google_service_account.github_deploy[0].email}"
}
