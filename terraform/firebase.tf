# Firebase Hosting for the frontend (Preact SPA).
# Terraform only manages the infrastructure: the site content is published with
# `firebase deploy --only hosting` from the frontend directory.

locals {
  firebase_hosting_site_id = var.firebase_hosting_site_id != "" ? var.firebase_hosting_site_id : "${var.project_id}-web"
}

# Adds Firebase to the existing GCP project.
resource "google_firebase_project" "default" {
  provider   = google-beta
  project    = var.project_id
  depends_on = [google_project_service.apis]
}

resource "google_firebase_hosting_site" "frontend" {
  provider = google-beta
  project  = google_firebase_project.default.project
  site_id  = local.firebase_hosting_site_id
}

# Custom domain for the frontend. The DNS records are created by hand from the
# firebase_hosting_dns_records output (no Cloud DNS zone in this project).
resource "google_firebase_hosting_custom_domain" "frontend" {
  count    = var.frontend_domain_name == "" ? 0 : 1
  provider = google-beta
  project  = google_firebase_project.default.project
  site_id  = google_firebase_hosting_site.frontend.site_id

  custom_domain = var.frontend_domain_name

  # Do not block `terraform apply` until the DNS records exist.
  wait_dns_verification = false

  lifecycle {
    precondition {
      condition     = var.domain_name == "" || var.frontend_domain_name != var.domain_name
      error_message = "frontend_domain_name must differ from domain_name, which already points to the backend load balancer."
    }
  }
}
