output "load_balancer_ip" {
  description = "Backend load balancer IP. If domain_name is set, create an A record for it pointing here; otherwise the backend is reachable over HTTP (port 80) on this IP."
  value       = google_compute_global_address.lb.address
}

output "turn_public_ip" {
  description = "Static public address of the STUN/TURN VM. Point turn_domain_name's A record here."
  value       = google_compute_address.turn.address
}

output "turn_urls" {
  description = "STUN/TURN URLs handed to the backend (STUN_URLS / TURN_URLS)."
  value       = concat(local.stun_urls, local.turn_urls)
}

output "cloud_sql_private_ip" {
  value = google_sql_database_instance.postgres.private_ip_address
}

output "redis_host" {
  description = "Private IP of the shared Memorystore Redis instance; set REDIS_URL to redis://<host>:6379/."
  value       = google_redis_instance.realtime.host
}

output "uploads_bucket" {
  value = google_storage_bucket.uploads.name
}

output "artifact_registry_repository" {
  value = "${var.region}-docker.pkg.dev/${var.project_id}/${google_artifact_registry_repository.docker.repository_id}"
}

output "github_wif_provider_name" {
  description = "Full Workload Identity Provider resource name for the GitHub Actions GCP auth step."
  value       = var.github_repository == "" ? null : google_iam_workload_identity_pool_provider.github[0].name
}

output "github_deploy_service_account_email" {
  description = "Service account email to set as GCP_DEPLOY_SERVICE_ACCOUNT in GitHub Actions."
  value       = var.github_repository == "" ? null : google_service_account.github_deploy[0].email
}

output "secret_resource_names" {
  description = "Create secret versions for these secrets after deployment; values are intentionally not stored in Terraform state."
  value = {
    database_url         = google_secret_manager_secret.database_url.id
    redis_url            = google_secret_manager_secret.redis_url.id
    jwt_secret           = google_secret_manager_secret.jwt_secret.id
    cors_allowed_origins = google_secret_manager_secret.cors_origins.id
    turn_shared_secret   = google_secret_manager_secret.turn_shared_secret.id
  }
}

output "firebase_hosting_site_id" {
  description = "Set this value as \"site\" in frontend/firebase.json so that `firebase deploy` targets this site."
  value       = google_firebase_hosting_site.frontend.site_id
}

output "firebase_hosting_default_url" {
  value = google_firebase_hosting_site.frontend.default_url
}

output "firebase_hosting_dns_records" {
  description = "DNS records to create for frontend_domain_name (domain ownership, routing and TLS certificate). Run `terraform apply -refresh-only` if the list is empty right after creation."
  value = var.frontend_domain_name == "" ? [] : distinct(concat(
    flatten([
      for update in try(google_firebase_hosting_custom_domain.frontend[0].required_dns_updates, []) : [
        for set in update.desired : [
          for record in set.records : {
            name   = record.domain_name
            type   = record.type
            value  = record.rdata
            action = record.required_action
          }
        ]
      ]
    ]),
    flatten([
      for cert in try(google_firebase_hosting_custom_domain.frontend[0].cert, []) : [
        for verification in cert.verification : [
          for dns in verification.dns : [
            for set in dns.desired : [
              for record in set.records : {
                name   = record.domain_name
                type   = record.type
                value  = record.rdata
                action = record.required_action
              }
            ]
          ]
        ]
      ]
    ]),
  ))
}

output "firebase_hosting_custom_domain_state" {
  description = "Ownership, hosting and certificate states. All three become ACTIVE once the DNS records have propagated."
  value = var.frontend_domain_name == "" ? null : {
    ownership   = google_firebase_hosting_custom_domain.frontend[0].ownership_state
    hosting     = google_firebase_hosting_custom_domain.frontend[0].host_state
    certificate = try(google_firebase_hosting_custom_domain.frontend[0].cert[0].state, null)
  }
}
