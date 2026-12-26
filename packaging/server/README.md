# Patina server

This bundle has three parts:

- `patina-server`, the server, for Linux x86_64 with glibc 2.28 or newer, such
  as Ubuntu 20.04 and Red Hat, Rocky or Alma Linux 8.
- `web/`, the browser version, which the server shows at `/`.
- `docs/`, the documentation, which the server shows at `/docs/`.

To run it:

```sh
./patina-server --data /var/lib/patina user add admin --admin   # asks for a password
./patina-server --data /var/lib/patina --addr 0.0.0.0:7171
```

Settings go in `server.toml` in the data folder. `docs/server.md` describes
the settings, and `docs/ways-to-run.html` compares the ways to set a server
up: on your own hardware, on Google Cloud, or for the public. A Docker image of the same bundle is
published as `ghcr.io/jim-bo/patina-server`.
