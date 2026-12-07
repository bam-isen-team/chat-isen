resource "google_monitoring_notification_channel" "maintainers" {
  for_each     = toset(var.alert_emails)
  display_name = each.value == "putzangel6@gmail.com" ? "ChatISEN Maintainers" : "ChatISEN - ${each.value}"
  type         = "email"

  labels = {
    email_address = each.value
  }
}

locals {
  notification_channel_ids = [for ch in google_monitoring_notification_channel.maintainers : ch.id]
}

# 1. Perte de télémétrie Backend / OTel Collector (T53 - série unique db_pool_connections)
resource "google_monitoring_alert_policy" "telemetry_absent" {
  display_name = "[ChatISEN] Perte de télémétrie Backend / OTel Collector"
  combiner     = "OR"
  enabled      = true

  documentation {
    content   = "Aucune métrique reçue depuis chat-isen-backend depuis plus de 2 minutes. Vérifier chat-isen-backend et otel-collector."
    mime_type = "text/markdown"
  }

  conditions {
    display_name = "Absence de métrique chat_isen/db_pool_connections"
    condition_absent {
      filter   = "metric.type=\"workload.googleapis.com/chat_isen/db_pool_connections\" AND resource.type=\"generic_task\""
      duration = "120s"
      aggregations {
        alignment_period   = "60s"
        per_series_aligner = "ALIGN_MEAN"
      }
    }
  }

  notification_channels = local.notification_channel_ids
}

# 2. Pic d'erreurs HTTP 5xx sur le Load Balancer (T54)
resource "google_monitoring_alert_policy" "http_5xx" {
  display_name = "[ChatISEN] Erreurs HTTP 5xx élevées sur l'API"
  combiner     = "OR"
  enabled      = true

  documentation {
    content   = "Le Load Balancer HTTPS renvoie des erreurs 5xx sur l'API ChatISEN. Vérifier cloud-sql-proxy, Redis et les logs backend."
    mime_type = "text/markdown"
  }

  conditions {
    display_name = "Requêtes HTTP 5xx > 3/min"
    condition_threshold {
      filter          = "metric.type=\"loadbalancing.googleapis.com/https/request_count\" AND resource.type=\"https_lb_rule\" AND metric.labels.response_code_class=\"500\""
      comparison      = "COMPARISON_GT"
      threshold_value = 3
      duration        = "60s"
      aggregations {
        alignment_period   = "60s"
        per_series_aligner = "ALIGN_SUM"
      }
    }
  }

  notification_channels = local.notification_channel_ids
}

# 3. CPU élevé sur la VM Backend (> 80%)
resource "google_monitoring_alert_policy" "vm_cpu" {
  display_name = "[ChatISEN] CPU élevé sur la VM Backend (> 80%)"
  combiner     = "OR"
  enabled      = true

  conditions {
    display_name = "CPU VM > 80% pendant 5 min"
    condition_threshold {
      filter          = "metric.type=\"compute.googleapis.com/instance/cpu/utilization\" AND resource.type=\"gce_instance\""
      comparison      = "COMPARISON_GT"
      threshold_value = 0.8
      duration        = "300s"
      aggregations {
        alignment_period   = "60s"
        per_series_aligner = "ALIGN_MEAN"
      }
    }
  }

  notification_channels = local.notification_channel_ids
}

# 4. CPU élevé sur Cloud SQL PostgreSQL (> 80%)
resource "google_monitoring_alert_policy" "sql_cpu" {
  display_name = "[ChatISEN] CPU élevé sur Cloud SQL PostgreSQL (> 80%)"
  combiner     = "OR"
  enabled      = true

  conditions {
    display_name = "CPU Cloud SQL > 80% pendant 5 min"
    condition_threshold {
      filter          = "metric.type=\"cloudsql.googleapis.com/database/cpu/utilization\" AND resource.type=\"cloudsql_database\""
      comparison      = "COMPARISON_GT"
      threshold_value = 0.8
      duration        = "300s"
      aggregations {
        alignment_period   = "60s"
        per_series_aligner = "ALIGN_MEAN"
      }
    }
  }

  notification_channels = local.notification_channel_ids
}

# 5. Mémoire Redis Memorystore élevée (> 85%)
resource "google_monitoring_alert_policy" "redis_mem" {
  display_name = "[ChatISEN] Mémoire Redis Memorystore élevée (> 85%)"
  combiner     = "OR"
  enabled      = true

  conditions {
    display_name = "Usage mémoire Redis > 85% pendant 5 min"
    condition_threshold {
      filter          = "metric.type=\"redis.googleapis.com/stats/memory/usage_ratio\" AND resource.type=\"redis_instance\""
      comparison      = "COMPARISON_GT"
      threshold_value = 0.85
      duration        = "300s"
      aggregations {
        alignment_period   = "60s"
        per_series_aligner = "ALIGN_MEAN"
      }
    }
  }

  notification_channels = local.notification_channel_ids
}