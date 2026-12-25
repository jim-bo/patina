#!/usr/bin/env bash
# A Slurm cluster of two machines, both on this computer, for the `--slurm`
# worker test (crates/patina-server/tests/launchers.rs) and for training on
# several machines (scripts/training-test.sh). With an SSH server, not started,
# for clusters.rs beside the first. Ubuntu or Debian, with sudo.
# Afterwards: PATINA_TEST_SLURM=1 cargo test -p patina-server --test launchers --test clusters
set -euo pipefail
# The packages start their services before there is a configuration, and
# the install waits a minute or more for them to give up. This keeps them
# from starting; the daemons are started below.
if [ ! -e /usr/sbin/policy-rc.d ]; then
  printf '#!/bin/sh\nexit 101\n' | sudo tee /usr/sbin/policy-rc.d >/dev/null
  sudo chmod +x /usr/sbin/policy-rc.d
  trap 'sudo rm -f /usr/sbin/policy-rc.d' EXIT
fi
sudo apt-get update -qq
sudo DEBIAN_FRONTEND=noninteractive apt-get install -y -qq --no-install-recommends slurm-wlm munge openssh-server >/dev/null
host=$(hostname -s)
cpus=$(nproc)
mem=$(( $(awk '/MemTotal/{print $2}' /proc/meminfo) / 2048 - 512 ))
# Jobs look each other up by these names.
for n in node1 node2; do
  grep -qw "$n" /etc/hosts || echo "127.0.0.1 $n" | sudo tee -a /etc/hosts >/dev/null
done
sudo mkdir -p /etc/slurm /var/spool/slurmctld /var/spool/slurmd /var/log/slurm /run/munge
# Slurm looks at its queue every 30 to 60 seconds unless told otherwise, which
# is most of the time a test with several short jobs would take.
sudo tee /etc/slurm/slurm.conf >/dev/null <<CONF
ClusterName=patina-test
SlurmctldHost=$host
SlurmUser=root
AuthType=auth/munge
StateSaveLocation=/var/spool/slurmctld
SlurmdSpoolDir=/var/spool/slurmd-%n
SlurmdPidFile=/run/slurmd-%n.pid
SlurmctldLogFile=/var/log/slurm/slurmctld.log
SlurmdLogFile=/var/log/slurm/slurmd-%n.log
ProctrackType=proctrack/linuxproc
TaskPlugin=task/none
SelectType=select/cons_tres
SchedulerType=sched/backfill
SchedulerParameters=batch_sched_delay=0,sched_interval=1,bf_interval=1
ReturnToService=2
NodeName=node[1-2] NodeHostname=$host NodeAddr=127.0.0.1 Port=[17001-17002] CPUs=$cpus RealMemory=$mem State=UNKNOWN
PartitionName=debug Nodes=node[1-2] Default=YES MaxTime=INFINITE State=UP
CONF
# Where there is no systemd bus, as on Namespace's machines, newer versions of
# Slurm stop because they cannot ask it for a control group. No test here needs
# one. Versions up to 23.11 start without, and do not know the setting.
if [ ! -S /run/dbus/system_bus_socket ] && dpkg --compare-versions "$(slurmd -V | cut -d' ' -f2)" ge 24; then
  echo 'CgroupPlugin=disabled' | sudo tee /etc/slurm/cgroup.conf >/dev/null
fi
if [ ! -s /etc/munge/munge.key ]; then
  sudo dd if=/dev/urandom of=/etc/munge/munge.key bs=1024 count=1 status=none
fi
sudo chown munge:munge /etc/munge/munge.key /run/munge
sudo chmod 400 /etc/munge/munge.key
pgrep -x munged >/dev/null || sudo -u munge /usr/sbin/munged
pgrep -x slurmctld >/dev/null || sudo /usr/sbin/slurmctld
for n in node1 node2; do
  pgrep -f "slurmd -N $n" >/dev/null || sudo /usr/sbin/slurmd -N "$n"
done
for _ in $(seq 30); do
  [ "$(sinfo -h -N -o %T 2>/dev/null | grep -c idle)" = 2 ] && break
  sleep 1
done
sinfo
# Without ready nodes, a job waits in the queue for ever, and so does the test.
if [ "$(sinfo -h -N -o %T | grep -c idle)" != 2 ]; then
  echo "Slurm's two nodes are not ready:" >&2
  sudo tail -n 40 /var/log/slurm/slurmctld.log /var/log/slurm/slurmd-*.log >&2
  exit 1
fi
