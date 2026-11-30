# Prometheus + Grafana for ZFS Toolbox

A small monitoring stack to run on the ZFS server itself (or on any machine
that can reach the exporters), with Docker Compose or Podman Compose.

1. Start the exporter on each server: **Automation** page, *Metrics
   (Prometheus)* group, *Start…* (or `a` in tab 7 of `zfs-toolbox-tui`).
   It listens on `127.0.0.1:9811`, which is enough when this stack runs on
   the same server. For other servers, choose `0.0.0.0:9811` and add them
   to `prometheus.yml`.
2. Copy this folder and the dashboard:

   ```sh
   cp -r /usr/share/doc/zfs-toolbox/examples/monitoring ~/zfs-monitoring
   cp /usr/share/doc/zfs-toolbox/examples/prometheus-alerts.yml ~/zfs-monitoring/
   cp /usr/share/zfs-toolbox/grafana/zfs-toolbox-dashboard.json ~/zfs-monitoring/grafana/dashboards/
   cd ~/zfs-monitoring && docker compose up -d
   ```

   From a source checkout, the files are in `data/examples/` and
   `data/grafana/`. `zfs-toolbox-tui grafana -o FILE` (or *Save the Grafana
   dashboard…* in the menu of the metrics) also writes the dashboard.
3. Open <http://127.0.0.1:3000> (user `admin`, password `admin`, to change
   at the first login). The **ZFS Toolbox** dashboard is in *Dashboards*.

Prometheus loads the alerting rules of `prometheus-alerts.yml`; connect an
Alertmanager to receive them, or rely on the alerts of the agent itself
(e-mail, webhook, desktop notifications), which need no extra software.

Without this stack, an existing Grafana can import the dashboard:
*Dashboards → New → Import*, then choose the Prometheus data source.
