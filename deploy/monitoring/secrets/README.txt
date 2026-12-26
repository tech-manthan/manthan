Secret files for the monitoring setup live here and are git-ignored. One value per file, no
trailing newline needed, mode 600:

  metrics-token     the value of telemetry.metrics.token, only if you set one
  smtp-password     the password of the mail account Alertmanager sends alerts from
  webhook-url       the full URL of your alert webhook (Slack, Discord, ntfy, a chat bot)
  grafana-admin     the Grafana admin password (docker compose only)

See the docs page "Monitoring and alerts".
