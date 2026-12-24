# One machine that prepares catalog slides (docs/view-only.md, "On
# Cloudflare"): the released patina-server, and serve.mjs to hand it slides
# and give back the packs.
FROM node:22-bookworm-slim
RUN apt-get update \
 && apt-get install -y --no-install-recommends ca-certificates \
 && rm -rf /var/lib/apt/lists/*
COPY --from=ghcr.io/jim-bo/patina-server:latest /opt/patina/patina-server /usr/local/bin/
COPY serve.mjs /srv/
USER node
EXPOSE 8080
CMD ["node", "/srv/serve.mjs"]
