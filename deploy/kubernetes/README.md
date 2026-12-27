# «Хватит жрать» on Kubernetes

Plain example manifests: a namespace, PostgreSQL, the app's backend (`foodbot api`) with its photo volume, the
Telegram bot as an option, and the routes of a name to it (Gateway API or a Traefik Ingress). They are a starting
point, not a chart: read them, change what your cluster does differently, apply. The settings themselves are
explained in [docs/selfhost.md](../../docs/selfhost.md) ([English](../../docs/selfhost.en.md)); Docker Compose on a
single machine is [deploy/compose](../compose).

| File | What |
|---|---|
| `namespace.yaml` | the namespace `hvatit` |
| `config.yaml` | ConfigMap `hvatit-config`: every setting that is not secret (the address, the sign-in mode, the operator, the AI models, the storage) |
| `secret.example.yaml` | the keys of the Secret `hvatit`, without values; not applied by the kustomization |
| `postgres.yaml` | PostgreSQL 16, one pod, a 5 GiB volume |
| `api.yaml` | Deployment `hvatit-api` (gRPC 9090, pages 8080), the photo volume `hvatit-photos`, Service `hvatit-api` |
| `bot.yaml` | optional: the Telegram bot, one replica |
| `routes-gateway.yaml` | GRPCRoute (the app's services → 9090) and HTTPRoute (the pages → 8080) on one hostname |
| `routes-ingress.yaml` | the same with an Ingress for Traefik (k3s), instead of the Gateway API |
| `kustomization.yaml` | what `kubectl apply -k` applies, and the image tag |

## Apply

```bash
cd deploy/kubernetes
# 1. Your values: config.yaml (PUBLIC_BASE_URL, who runs the server, the AI), the hostname and the parent Gateway
#    in routes-gateway.yaml, the image tag in kustomization.yaml.
kubectl apply -f namespace.yaml
# 2. The Secret: at least the database password and the AI key.
kubectl -n hvatit create secret generic hvatit \
  --from-literal=POSTGRES_PASSWORD="$(openssl rand -hex 24)" \
  --from-literal=ANTHROPIC_API_KEY='sk-ant-…'
# 3. Everything else.
kubectl apply -k .
kubectl -n hvatit rollout status deploy/hvatit-api
# 4. The first administrator (HZ_AUTH=local): a code and a join link.
kubectl -n hvatit exec deploy/hvatit-api -- foodbot invite --admin
```

Then `https://<your name>/` shows the server's start page, and the app connects to `<your name>` on its sign-in
screen («Сменить» → the address → «Проверить» → «Подключиться» → «Войти по приглашению»).

## What the cluster must provide

- **HTTP/2 to the pods' gRPC port.** The app speaks gRPC: HTTP/2 from the phone (ALPN `h2` on the HTTPS listener)
  and h2c from the gateway to port 9090 (`appProtocol: kubernetes.io/h2c` on the Service, Traefik's
  `service.serversscheme: h2c`). Through a listener that offers only HTTP/1.1 the app cannot connect at all.
  Envoy Gateway serves HTTP/1.1 only on listeners whose certificate other names share: give this name a listener
  of its own. The comments in `routes-gateway.yaml` and `routes-ingress.yaml` have the details.
- **No request timeout on gRPC.** `WatchDrafts` stays open as long as the app is; a phone uploads photos over a
  slow network. Envoy Gateway's default route timeout (15 s) needs the BackendTrafficPolicy at the end of
  `routes-gateway.yaml`.
- **A certificate from a public CA** (cert-manager with Let's Encrypt, say). The app trusts the public roots
  only, never a cluster's own CA.
- **Volumes.** `ReadWriteOnce` is enough: the API uses `strategy: Recreate`, and the bot (if any) is placed on the
  API's node. With S3 storage (`STORAGE_BACKEND=s3`, `S3_ENDPOINT` in the ConfigMap, the keys in the Secret) the
  photo volume is not needed at all, and the API may roll with `RollingUpdate`.
- **The client address**, for the limit of wrong invite codes: `TRUSTED_PROXIES` in `config.yaml` names the pod
  network of your gateway or ingress pods when it is not a private range.
- ingress-nginx (retired upstream) works as well: a second Ingress for the gRPC paths with
  `nginx.ingress.kubernetes.io/backend-protocol: "GRPC"` and long `proxy-read-timeout` / `proxy-send-timeout`.

## Day to day

```bash
kubectl -n hvatit logs deploy/hvatit-api -f                                  # the server's log (JSON)
kubectl -n hvatit exec deploy/hvatit-api -- foodbot invite --name "Мама"     # an invite
kubectl -n hvatit exec deploy/hvatit-api -- foodbot sessions                 # who is signed in where
kubectl -n hvatit exec hvatit-postgres-0 -- pg_dump -U hvatit -d hvatit -Fc > hvatit-$(date +%F).dump
```

An upgrade is a new image tag in `kustomization.yaml` and `kubectl apply -k .`: the schema migrates itself at
start, under a lock (the API and the bot may start together). Backups of the photo volume (or the bucket) belong
with the database dumps: docs/selfhost.md, «Резервные копии и обновления».
