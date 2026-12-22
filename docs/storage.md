# Storage locations

A storage location is a named place where slides live: a shared folder, or a
bucket on an object store that speaks the S3 API. Slides in it are named
`loc://<location>/<path>`, for example `loc://archive/2024/S24-0001.svs`. The
name stays the same when the share is mounted somewhere else or the store
moves to a new address; only the location's settings change.

Locations are set up by whoever runs Patina:

- **On a server**, as `[[storage]]` tables in `server.toml`. Members may add
  slides from every location, as they may from the `--slides` folders, and the
  server's file picker lists them after those folders.
- **In the desktop app** (and `patina serve`), in `storage.toml` in Patina's
  settings folder (`~/Library/Application Support/Patina` on the Mac,
  `~/.config/patina` on Linux, `%APPDATA%\Patina` on Windows, or
  `PATINA_CONFIG_DIR`).

Both files take the same tables.

## Shared folders

```toml
[[storage]]
name = "archive"
kind = "posix"
root = "/mnt/pathology/archive"
description = "Pathology archive"   # what the file picker shows
site = "main-dc"                     # where it is, for placing jobs later
data_class = "identified"            # identified, limited, deidentified or public
```

Any folder the computer can read works: an NFS or SMB share, GPFS, Lustre or
a local disk. Slides are opened as files. A path may not contain `.` or `..`
parts, and a symbolic link inside the folder may not lead out of it.

## S3-compatible stores

```toml
[[storage]]
name = "lab-s3"
kind = "s3"
endpoint = "http://s3.lab.example.org:7070"   # leave out for AWS
bucket = "slides"
prefix = "scans"                    # optional: start inside the bucket
region = "us-east-1"                # optional; on-site stores accept the default
credentials_file = "/etc/patina/lab-s3.key"
```

Slides stream with signed (SigV4) range requests, through the same block
cache as public datasets, so only the parts being looked at are read. With an
`endpoint`, buckets are addressed as `endpoint/bucket/key` (`path_style =
false` changes that); without one, the location is an AWS bucket.

Credentials never go in the settings file. Either name a key file, readable
only by Patina:

```toml
# /etc/patina/lab-s3.key
access_key_id = "..."
secret_access_key = "..."
```

or name the environment variables that hold them: `access_key_id_env`,
`secret_access_key_env` and, for temporary credentials, `session_token_env`. A
location with no credentials reads anonymously.

If a file changes at the source while it is open, reads stop with "the file
changed at the source" instead of mixing old and new bytes. Stores that send
no ETag for a file (Versity S3 Gateway, for files put in its folder from
outside) are checked by modification time instead.

## Trying it with Versity S3 Gateway

[Versity S3 Gateway](https://github.com/versity/versitygw) (Apache 2.0) serves
an ordinary folder over the S3 API: each folder at the top is a bucket, and
the files below it are the objects. Slides can then stay on the shared storage
they are on, readable as files by cluster jobs and through S3 by everything
else.

```sh
go install github.com/versity/versitygw/cmd/versitygw@v1.12.0
ROOT_ACCESS_KEY=patina ROOT_SECRET_KEY='a long secret' \
  versitygw --port 127.0.0.1:7070 posix /data/s3root
```

With slides in `/data/s3root/slides/`, this location reads them:

```toml
[[storage]]
name = "lab-s3"
kind = "s3"
endpoint = "http://127.0.0.1:7070"
bucket = "slides"
credentials_file = "/etc/patina/lab-s3.key"
```

The gateway keeps object metadata in extended attributes; on a file system
without them, start it with `--sidecar DIR` or `--nometa`. Because the code
uses only the plain S3 API, an institution's own store (Ceph, StorageGRID,
ECS and others) replaces the gateway with a change to `endpoint` and the key
file.

The test `crates/patina-slide/tests/locations.rs` runs against a real gateway
when `PATINA_TEST_VERSITYGW` names the `versitygw` binary.

## Not yet

Storage locations are the first step of the plan for institutional storage
and compute. Still to come: studies that limit which locations their members
may use, jobs that run next to a location's data (a Slurm cluster first),
Google Cloud Storage and Azure Blob locations, and credentials delegated per
person rather than one key per location.
