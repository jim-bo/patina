#!/usr/bin/env bash
# The programs some tests are compared with or run against, for ci.yml's
# test job (Ubuntu, with sudo):
#   - Orthanc with its DICOMweb plugin on port 8043, the reference for the
#     native DICOM store (crates/patina-dicom-store/tests/side_by_side.rs).
#     A private instance with scripts/orthanc-test.json, not the service the
#     package starts;
#   - a Slurm cluster of two machines (scripts/slurm-test-cluster.sh), for the
#     --slurm worker test and for training;
#   - MongoDB on port 27017, for the records kept as documents
#     (crates/patina-server/tests/records.rs). One machine as a replica set,
#     because its transactions need one. Firestore speaks the same protocol.
#   - PostgreSQL on port 5432, for the same records. It sorts text as English
#     does, which the tests must not notice.
# CI runs this while the tests compile: it mostly waits for downloads.
set -euo pipefail
cd "$(dirname "$0")/.."
# Installing a package otherwise rebuilds the manual pages' index.
echo 'man-db man-db/auto-update boolean false' | sudo debconf-set-selections
sudo rm -f /var/lib/man-db/auto-update
step() { echo "== $1, after $SECONDS s"; }
step "MongoDB"
docker run -d --name patina-test-mongo -p 127.0.0.1:27017:27017 mongo:8.0 --replSet rs0 --bind_ip_all > /dev/null
step "PostgreSQL"
docker run -d --name patina-test-postgres -p 127.0.0.1:5432:5432 -e POSTGRES_PASSWORD=test \
  -e POSTGRES_INITDB_ARGS="--locale-provider=icu --icu-locale=en-US" postgres:17-alpine -c max_connections=500 > /dev/null
step "Orthanc"
sudo apt-get update -qq
sudo DEBIAN_FRONTEND=noninteractive apt-get install -y -qq --no-install-recommends orthanc orthanc-dicomweb
sudo systemctl stop orthanc || true
nohup Orthanc scripts/orthanc-test.json > "${RUNNER_TEMP:-/tmp}/orthanc.log" 2>&1 &
step "Slurm"
scripts/slurm-test-cluster.sh
step "starting MongoDB's replica set"
mongo() { docker exec patina-test-mongo mongosh --quiet --eval "$1"; }
for _ in $(seq 1 30); do mongo 'db.runCommand({ ping: 1 })' > /dev/null 2>&1 && break; sleep 1; done
mongo 'rs.initiate({ _id: "rs0", members: [{ _id: 0, host: "127.0.0.1:27017" }] })'
for _ in $(seq 1 30); do [ "$(mongo 'db.hello().isWritablePrimary')" = true ] && break; sleep 1; done
[ "$(mongo 'db.hello().isWritablePrimary')" = true ]
step "waiting for PostgreSQL"
for _ in $(seq 1 30); do docker exec patina-test-postgres pg_isready -q -U postgres -h 127.0.0.1 && break; sleep 1; done
docker exec patina-test-postgres pg_isready -U postgres -h 127.0.0.1
step "waiting for Orthanc"
for _ in $(seq 1 30); do curl -fs http://localhost:8043/system > /dev/null && break; sleep 1; done
curl -fs http://localhost:8043/dicom-web/studies > /dev/null
step "ready"
