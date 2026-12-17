# The Patina server image: the release bundle (patina-server, web/, docs/)
# on a small Debian. Built by .github/workflows/release.yml from the
# bundle packaging/server/build-server.sh makes; to build it yourself:
#
#   packaging/server/build-server.sh dev dist
#   docker build -f deploy/Dockerfile dist/server-bundle -t patina-server
FROM debian:bookworm-slim

RUN apt-get update \
 && apt-get install -y --no-install-recommends ca-certificates sqlite3 \
 && rm -rf /var/lib/apt/lists/* \
 && useradd --system --home /data --uid 10001 patina \
 && mkdir -p /data && chown patina /data

COPY --chown=root:root . /opt/patina
ENV PATH=/opt/patina:$PATH

USER patina
VOLUME /data
EXPOSE 7171
# --https-proxy: TLS ends at the proxy (Cloudflare), so session cookies are
# marked Secure.
ENTRYPOINT ["patina-server", "--data", "/data"]
CMD ["--addr", "0.0.0.0:7171", "--https-proxy"]
