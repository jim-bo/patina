#!/usr/bin/env bash
# The programs some tests are compared with or run against, for ci.yml's
# test job (Ubuntu, with sudo):
#   - Orthanc with its DICOMweb plugin on port 8043, the reference for the
#     native DICOM store (crates/patina-dicom-store/tests/side_by_side.rs).
#     A private instance with scripts/orthanc-test.json, not the service the
#     package starts;
#   - a one-node Slurm cluster (scripts/slurm-test-cluster.sh), for the
#     --slurm worker test.
# CI runs this while the tests compile: it mostly waits for downloads.
set -euo pipefail
cd "$(dirname "$0")/.."
# Installing a package otherwise rebuilds the manual pages' index.
echo 'man-db man-db/auto-update boolean false' | sudo debconf-set-selections
sudo rm -f /var/lib/man-db/auto-update
step() { echo "== $1, after $SECONDS s"; }
step "Orthanc"
sudo apt-get update -qq
sudo DEBIAN_FRONTEND=noninteractive apt-get install -y -qq --no-install-recommends orthanc orthanc-dicomweb
sudo systemctl stop orthanc || true
nohup Orthanc scripts/orthanc-test.json > "${RUNNER_TEMP:-/tmp}/orthanc.log" 2>&1 &
step "Slurm"
scripts/slurm-test-cluster.sh
step "waiting for Orthanc"
for _ in $(seq 1 30); do curl -fs http://localhost:8043/system > /dev/null && break; sleep 1; done
curl -fs http://localhost:8043/dicom-web/studies > /dev/null
step "ready"
