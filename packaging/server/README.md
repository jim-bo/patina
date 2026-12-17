# Patina server

This bundle has three parts:

- `patina-server`, the server, for Linux x86_64.
- `web/`, the browser version, which the server shows at `/`.
- `docs/`, the documentation, which the server shows at `/docs/`.

To run it:

```sh
./patina-server --data /var/lib/patina user add admin --admin   # asks for a password
./patina-server --data /var/lib/patina --addr 0.0.0.0:7171
```

Settings go in `server.toml` in the data folder. `docs/server.md` describes
the settings, and the deployment guide in the documentation covers putting
a public server behind Cloudflare. A Docker image of the same bundle is
published as `ghcr.io/jim-bo/patina-server`.
