# xmrtui relay

A stateless proxy in front of `api.cyphergoat.com`. It holds one API key and
adds the xmrtui affiliate code on the call that creates a swap, so the client
no longer needs a key and the referral is set server-side. It is a separate
crate with its own lockfile: it shares no code with the wallet and is not part
of the client workspace.

It forwards exactly three GETs that the client already made:

| Route          | Behaviour                                                        |
| -------------- | ---------------------------------------------------------------- |
| `/estimate`    | Query passed through unchanged.                                   |
| `/swap`        | Client `affiliate`/`source` removed; this deployment's values set. |
| `/transaction` | Query passed through unchanged.                                   |
| `/healthz`     | `ok`, never calls upstream.                                       |

Everything else returns 404, so it cannot be used as an open proxy.

## Client

`crates/xmrtui-core/src/swap.rs` chooses the route once, in
`CypherGoat::from_env`:

| `XMRTUI_RELAY`     | Route                                                |
| ------------------ | ---------------------------------------------------- |
| unset              | `RELAY_DEFAULT` if the build has one, else direct.    |
| a base URL         | This relay. No key, no `affiliate`, no `source`.      |
| `direct` / `off`   | The API with a user key, even if a default is built in. |

`RELAY_DEFAULT` is `https://swap.cypher-punks.com`, so a released build
swaps with no key and no configuration. Keep it in step with wherever this
relay actually answers, not with a hostname that has no record yet, or a
shipped client points at nothing.

## Environment

| Variable                   | Default                     | Meaning                                      |
| -------------------------- | --------------------------- | -------------------------------------------- |
| `CYPHERGOAT_API_KEY`       | — (required)                | Aggregator key, sent as `Authorization: Bearer`. |
| `RELAY_BIND`               | `127.0.0.1:8099`            | Listen address (`X-Forwarded-For` trusted only from loopback peers). |
| `RELAY_UPSTREAM`           | `https://api.cyphergoat.com`| Aggregator base URL.                         |
| `RELAY_AFFILIATE`          | `CGE4907244`                | Affiliate code set on `/swap`.               |
| `RELAY_SOURCE`             | `xmrtui`                    | `source` set on `/swap`.                     |
| `RELAY_RATE_LIMIT_PER_MIN` | `120`                       | Per-IP requests per minute; `0` disables.    |

The key is never logged, never returned, and never written to disk.

## Run

```sh
cargo test --manifest-path relay/Cargo.toml
CYPHERGOAT_API_KEY=... cargo run --manifest-path relay/Cargo.toml
curl -s localhost:8099/healthz
```

Or with the image:

```sh
podman build -t xmrtui-relay relay
podman run --rm -p 127.0.0.1:8099:8099 -e CYPHERGOAT_API_KEY=... xmrtui-relay
```

CI publishes `ghcr.io/<owner>/xmrtui-relay` on pushes to `main` that touch
`relay/`, and on `v*` tags (`latest`, `sha-…`, version tags). It is signed
with cosign and carries build provenance and an SBOM; see [Verify the
image](#verify-the-image). GHCR packages start private even when the
repository is public: either make the package public in its settings or give
the deploying host a `read:packages` token. Pin the deployment to a digest,
not `latest`.

## Deploy

Terminate TLS in front of it and bind the container to loopback. On the
`cypher-punks-server` NixOS host it is deployed as
`podman-swap-relay.service`, pinned to digest
`sha256:ce93b515c9b0ee4acc2cc8da965d50f2eea69f16b107f9497701eca6eb528d77`,
reading its key from `/run/secrets/rendered/swap-relay.env` (mode 0400).
The container itself is reachable on `127.0.0.1:8099` only; Caddy terminates
TLS in front of it, so the relay answers publicly at
`https://swap.cypher-punks.com` (`/healthz` → `ok`, `/estimate` → quotes).

```nix
# nixos/containers.nix — digest, not `latest`
swap-relay = {
  image = "ghcr.io/moralpriest/xmrtui-relay@sha256:…";
  autoStart = true;
  ports = [ "127.0.0.1:8099:8099" ];
  environmentFiles = [ config.sops.templates."swap-relay.env".path ];
};
```

```nix
# nixos/configuration.nix — next to the other sops entries
sops.secrets.cyphergoat_api_key = { };
sops.templates."swap-relay.env".content = ''
  CYPHERGOAT_API_KEY=${config.sops.placeholder.cyphergoat_api_key}
'';
```

The secret itself has to exist in `nixos/secrets.yaml` before this is
deployed, or activation fails: `sops nixos/secrets.yaml` and add
`cyphergoat_api_key`. That needs the admin age key, which is why it is not
something this repository can do.

```
# nixos/caddy.nix
swap.cypher-punks.com {
    reverse_proxy 127.0.0.1:8099
}
```

Plus an A record for the hostname. No `log` directive. Caddy obtains and
renews the certificate once the record resolves.

Do not add a Caddy `log` directive to that vhost and do not add request
logging to the relay. A request names a caller, a pair, an amount and a
payout address; that trail is exactly what this service should not keep.

The relay sees those values in memory and forwards them. It keeps no
database, no cache and no per-request log; only a per-IP counter survives
between requests. Put it behind the same domain only if you are comfortable
with that server learning swap metadata.


## Verify the image

The image is signed keylessly with cosign, and [`.github/workflows/relay.yml`](../.github/workflows/relay.yml)
attaches a build-provenance attestation (`mode=max`) and an SPDX SBOM to the
same digest. Check a digest before deploying it:

```sh
cosign verify ghcr.io/<owner>/xmrtui-relay@sha256:… \
  --certificate-identity-regexp '^https://github.com/<owner>/xmrtui/' \
  --certificate-oidc-issuer https://token.actions.githubusercontent.com
cosign verify-attestation ghcr.io/<owner>/xmrtui-relay@sha256:… --type slsaprovenance \
  --certificate-identity-regexp '^https://github.com/<owner>/xmrtui/' \
  --certificate-oidc-issuer https://token.actions.githubusercontent.com
cosign download sbom ghcr.io/<owner>/xmrtui-relay@sha256:…
```

Deploying by digest rather than `latest` is what makes the signature mean
anything: `latest` moves, and a signature on yesterday's `latest` says
nothing about today's.

## Supplier terms

Read against the Terms of Service (last updated 2026-09-08, operated by
Averique S.A.) and the affiliate program post:

- Nothing in the terms addresses API keys, key sharing, server-side use,
  proxying or attribution. The one relevant prohibited use is *"use any
  robot, scraper or automated process to access the service other than
  through our documented public API"* — the relay uses only the documented
  endpoints, so it is inside that line.
- The affiliate program is described as for anyone operating *"a website,
  tool, or community related to cryptocurrency"* and explicitly not for
  *"mass advertising campaigns or automated traffic schemes"*. A wallet is a
  tool; whether many users routed through one key reads as automated traffic
  is not defined.
- The terms put eligibility, sanctions and geographic restrictions on the
  *user* (§3, §14). A shared relay means CypherGoat sees one datacenter IP and
  cannot tell which jurisdiction a swap came from, and §14 reserves action
  where a partner or authority reports circumvention.
- The privacy policy (§6) has CypherGoat retain IP, user agent and language
  for some partners' compliance periods. Through the relay that is the
  relay's IP, not the user's — but a partner that would normally check the
  user's connection may refuse the trade or ask for identity instead, because
  the metadata it wanted never arrived.

So: technically permitted, commercially undefined. No email was sent; the
terms are recorded here instead. If the account is ever questioned, the
defensible position is the one above — documented endpoints, no resale of
API access, no scraping. The fallback if attribution is refused is the
client talking to the API directly with a user-supplied key and no referral,
which needs no relay at all and is what `XMRTUI_RELAY=direct` already does.
