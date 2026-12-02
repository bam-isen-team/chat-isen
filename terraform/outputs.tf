output "load_balancer_ip" {
  description = "Create an A record for domain_name pointing here."
  value       = google_compute_global_address.lb.address
}

output "turn_public_ip" {
  description = "Public address clients use for STUN/TURN. Configure relay credentials and relay port range in the server."
  value       = google_compute_instance.turn.network_interface[0].access_config[0].nat_ip
}

output "cloud_sql_private_ip" {
  value = google_sql_database_instance.postgres.private_ip_address
}

output "uploads_bucket" {
  value = google_storage_bucket.uploads.name
}

output "artifact_registry_repository" {
  value = "${var.region}-docker.pkg.dev/${var.project_id}/${google_artifact_registry_repository.docker.repository_id}"
}

output "secret_resource_names" {
  description = "Create secret versions for these secrets after deployment; values are intentionally not stored in Terraform state."
  value = {
    database_url = google_secret_manager_secret.database_url.id
    jwt_secret   = google_secret_manager_secret.jwt_secret.id
  }
}
