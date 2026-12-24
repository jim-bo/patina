#!/usr/bin/env bash
# Prepares this folder for `docker compose up -d`. Run it again at any time:
# it keeps what is already there.
#
#   ./setup.sh --host patina.example.org --slides /mnt/slides
#       A server and a worker. Asks for the first administrator's password.
#       Add one of these for everyone else to sign in with:
#
#         --sign-in https://keycloak.example.org/realms/NAME
#             a realm of the Keycloak you already run. It writes
#             secrets/keycloak-client.json to import there. Works on a later
#             run too.
#         --with-keycloak
#             no Keycloak yet: run one here, beside Patina
#
#   ./setup.sh --worker-for https://patina.example.org --slides /mnt/slides
#       A worker alone, for a Patina server elsewhere. Asks for its token,
#       which `patina-server user token` prints there.
#
#   --port N      where the server listens (default 443)
#   --sign-in-ca FILE  the certificate of the in-house authority that signed
#                      your Keycloak's, if one did
#   --sign-in-port N   where the Keycloak of --with-keycloak listens
#                      (default 8443)
#   --admin NAME  the first administrator (default admin)
#   --image NAME  the image (default ghcr.io/jim-bo/patina-server:latest)
#
# A certificate already in certs/server.crt and certs/server.key is used.
# Otherwise it makes a test certificate that browsers do not trust until
# trust/ca.crt is installed on them.
set -euo pipefail
from=$PWD
cd "$(dirname "$0")"

host="" slides="" port=443 sign_in_port=8443 keycloak=no issuer="" sign_in_ca="" admin=admin worker_for=""
image=ghcr.io/jim-bo/patina-server:latest
die() { echo "setup: $*" >&2; exit 1; }
say() { echo "== $*"; }
while [ $# -gt 0 ]; do
  case $1 in
    -h | --help) sed -n '2,/^set -/{/^set -/d;s/^# \{0,1\}//;p;}' "$(basename "$0")"; exit ;;
    --with-keycloak) keycloak=yes; shift; continue ;;
  esac
  [ $# -ge 2 ] || die "$1 needs a value"
  case $1 in
    --host) host=$2 ;;
    --slides) slides=$2 ;;
    --port) port=$2 ;;
    --sign-in) issuer=${2%/} ;;
    --sign-in-ca) sign_in_ca=$2 ;;
    --sign-in-port) sign_in_port=$2 ;;
    --admin) admin=$2 ;;
    --image) image=$2 ;;
    --worker-for) worker_for=$2 ;;
    *) die "unknown option $1 (see --help)" ;;
  esac
  shift 2
done
if [ -n "$issuer" ]; then
  [ $keycloak = no ] || die "--sign-in and --with-keycloak do not go together"
  [[ $issuer =~ ^https?://[^\ \"\|\&]+/realms/[^/\ \"\|\&]+$ ]] || die "--sign-in is a realm's address, such as https://keycloak.example.org/realms/main"
fi
if [ -n "$sign_in_ca" ]; then
  [[ $sign_in_ca == /* ]] || sign_in_ca=$from/$sign_in_ca
  [ -f "$sign_in_ca" ] || die "$sign_in_ca is not a file"
fi
docker compose version >/dev/null 2>&1 || die "Docker with the compose plugin is needed"

# What .env already says wins over the defaults, so that a second run changes
# nothing.
if [ -f .env ]; then
  say ".env is already there: keeping it (edit it to change something)"
else
  [ -n "$slides" ] || die "--slides is needed: the folder with the slides"
  [[ $slides == /* ]] || slides=$from/$slides
  [ -d "$slides" ] || die "$slides is not a folder"
  slides=$(cd "$slides" && pwd)
  if [ -n "$worker_for" ]; then
    profiles=worker
  else
    [ -n "$host" ] || die "--host is needed: the name people will type to reach Patina"
    [[ $host =~ ^[A-Za-z0-9.-]+$ ]] || die "--host is a name, without https:// or a port"
    profiles=server,worker
  fi
  {
    echo "# Written by setup.sh; edit freely, then: docker compose up -d"
    echo "# What runs here: server,worker or only one of them."
    echo "COMPOSE_PROFILES=$profiles"
    echo "PATINA_IMAGE=$image"
    echo "SLIDES_DIR=$slides"
    if [ -n "$worker_for" ]; then
      echo "WORKER_SERVER=$worker_for"
      echo "WORKER_STORAGE=storage.toml"
    else
      echo "PATINA_HOST=$host"
      echo "PATINA_PORT=$port"
      if [ $keycloak = yes ]; then
        echo "# compose.keycloak.yaml is the Keycloak beside Patina."
        echo "COMPOSE_FILE=compose.yaml:compose.keycloak.yaml"
        echo "SIGN_IN_PORT=$sign_in_port"
      fi
      echo "# Slides read from a bucket are kept here, up to this many GB."
      echo "CACHE_DIR=./cache"
      echo "PATINA_CACHE_GB=100"
    fi
    echo "# Processors one worker may use; 0 is all of them."
    echo "WORKER_CPUS=0"
  } >.env
  say "wrote .env"
fi
env_value() { sed -n "s/^$1=//p" .env | tail -1; }
image=$(env_value PATINA_IMAGE)
profiles=$(env_value COMPOSE_PROFILES)
host=$(env_value PATINA_HOST)
port=$(env_value PATINA_PORT)
sign_in_port=$(env_value SIGN_IN_PORT)
[[ $(env_value COMPOSE_FILE) == *keycloak* ]] && keycloak=yes || keycloak=no

docker image inspect "$image" >/dev/null 2>&1 || docker pull "$image"

mkdir -p data certs trust secrets/server secrets/worker secrets/storage models cache
chmod 700 secrets
# The containers run as user 10001. Changing owners takes root, which a
# container has without sudo here.
as_root() {
  docker run --rm -i --network none -u 0 --entrypoint sh -v "$PWD:/kit" -w /kit "$image" -euc "$@"
}

case ,$profiles, in *,server,*)
  address=$host
  [ "$port" = 443 ] || address=$host:$port
  if [ ! -f certs/server.crt ]; then
    # Its own small authority, so that the worker and the browsers have one
    # file to trust. The authority's key is thrown away.
    as_root '
      d=$(mktemp -d); cd "$d"
      openssl req -x509 -newkey rsa:2048 -nodes -days 398 -subj "/CN=Patina test authority" \
        -addext basicConstraints=critical,CA:TRUE -addext keyUsage=critical,keyCertSign \
        -keyout ca.key -out ca.crt 2>/dev/null
      openssl req -newkey rsa:2048 -nodes -subj "/CN=$1" -keyout server.key -out server.csr 2>/dev/null
      printf "subjectAltName=DNS:%s\nbasicConstraints=CA:FALSE\nextendedKeyUsage=serverAuth\n" "$1" >ext
      openssl x509 -req -in server.csr -CA ca.crt -CAkey ca.key -CAcreateserial \
        -days 397 -extfile ext -out server.crt 2>/dev/null
      cp server.crt server.key /kit/certs/; cp ca.crt /kit/trust/' sh "$host"
    say "made a test certificate for $host (trust/ca.crt); replace it with your own for real use"
  fi
  if [ ! -f config/server.toml ]; then
    sed "s|PATINA_ADDRESS|$address|" config/server.toml.example >config/server.toml
    say "wrote config/server.toml"
  fi
  ca_file=""
  if [ $keycloak = yes ]; then
    issuer=https://$host:$sign_in_port/realms/patina
    # A certificate from a public authority needs no file.
    [ ! -f trust/ca.crt ] || ca_file=/trust/ca.crt
  elif [ -n "$sign_in_ca" ]; then
    cp "$sign_in_ca" trust/sign-in-ca.crt
    ca_file=/trust/sign-in-ca.crt
  fi
  if [ -n "$issuer" ] && grep -q '^\[\[auth\.oidc\]\]' config/server.toml; then
    [ $keycloak = yes ] || say "config/server.toml has a sign-in already: keeping it (edit it to change something)"
  elif [ -n "$issuer" ]; then
    # A secret that Patina shows Keycloak, which nobody has to choose. The
    # file for Keycloak holds it too.
    as_root '
      umask 077
      [ -s secrets/server/oidc.secret ] || openssl rand -hex 24 >secrets/server/oidc.secret
      sed "s|PATINA_ADDRESS|$1|; s|CLIENT_SECRET|$(cat secrets/server/oidc.secret)|" \
        config/keycloak-client.json.example >secrets/keycloak-client.json
      chown "$2" secrets/keycloak-client.json' sh "$address" "$(id -u):$(id -g)"
    if [ $keycloak = yes ]; then
      # The passwords of its database and of its own console.
      as_root '
        umask 077; mkdir -p secrets/keycloak/realm
        db=$(openssl rand -hex 24)
        printf "POSTGRES_PASSWORD=%s\n" "$db" >secrets/keycloak/database.env
        printf "KC_DB_PASSWORD=%s\nKC_BOOTSTRAP_ADMIN_USERNAME=admin\nKC_BOOTSTRAP_ADMIN_PASSWORD=%s\n" \
          "$db" "$(openssl rand -hex 24)" >secrets/keycloak/keycloak.env
        sed -e "/^CLIENT$/{r secrets/keycloak-client.json" -e "d}" config/realm.json.example \
          >secrets/keycloak/realm/patina-realm.json
        rm secrets/keycloak-client.json
        chown -R 10001 secrets/keycloak/realm
        # Compose reads these as whoever runs it.
        chown "$1" secrets/keycloak secrets/keycloak/*.env' sh "$(id -u):$(id -g)"
      say "made Keycloak's passwords (secrets/keycloak/keycloak.env has the one for its console)"
    fi
    sed "s|ISSUER|$issuer|; s|CA_FILE|$ca_file|; /^ca_file = \"\"$/d" config/keycloak.toml.example >>config/server.toml
    say "added the sign-in to config/server.toml"
  fi
  as_root '
    chown -R 10001 certs secrets/server; chmod 600 certs/server.key
    for d in data models cache; do [ "$(stat -c %u $d)" = 10001 ] || chown -R 10001 $d; done'
  patina() { docker compose run --rm -T --no-deps "$@"; }
  users=$(patina patina user list 2>/dev/null) || users=""
  if ! grep -q "	admin" <<<"$users"; then
    if [ -z "${PATINA_PASSWORD:-}" ]; then
      read -rsp "Password for the administrator \"$admin\": " PATINA_PASSWORD; echo
      [ -n "$PATINA_PASSWORD" ] || die "a password is needed"
    fi
    printf '%s\n' "$PATINA_PASSWORD" | patina patina user add "$admin" --admin
  fi
  if [[ ,$profiles, == *,worker,* ]] && [ ! -f secrets/worker/token ]; then
    if ! grep -q "^svc-worker	" <<<"$users"; then
      # Nobody signs in with this password; the worker uses the token.
      head -c 32 /dev/urandom | base64 | patina patina user add svc-worker --name "Worker on this site"
    fi
    token=$(patina patina user token svc-worker --days 366 2>/dev/null)
    printf '%s\n' "$token" | as_root 'umask 077; cat >secrets/worker/token'
    say "the worker's token works for 366 days; delete secrets/worker/token and run setup.sh again for a new one"
  fi
  ;;
*)
  if [ ! -f config/storage.toml ]; then
    cp config/storage.toml.example config/storage.toml
    say "wrote config/storage.toml: make the names match the server's"
  fi
  if [ ! -f secrets/worker/token ]; then
    token=${PATINA_TOKEN:-}
    [ -n "$token" ] || { read -rsp "The worker's token: " token; echo; }
    [ -n "$token" ] || die "a token is needed"
    printf '%s\n' "$token" | as_root 'umask 077; cat >secrets/worker/token'
  fi
  ;;
esac
as_root 'chown -R 10001 secrets/worker secrets/storage; [ "$(stat -c %u models)" = 10001 ] || chown -R 10001 models'

say "ready: docker compose up -d"
case ,$profiles, in *,server,*)
  echo "   then open https://$address"
  [ $keycloak = no ] || echo "   people and groups: https://$host:$sign_in_port/admin"
  [ ! -f secrets/keycloak-client.json ] ||
    echo "   in your Keycloak: Clients > Import client, secrets/keycloak-client.json (then delete it)"
  ;;
esac
