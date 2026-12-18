# The tile server behind the view-only site (src/container.js): the
# released server image, run as `patina-server tiles-only`. It needs no
# data folder; HOME (/data) holds only the streaming block cache.
FROM ghcr.io/jim-bo/patina-server:latest
EXPOSE 8080
CMD ["tiles-only", "--addr", "0.0.0.0:8080"]
