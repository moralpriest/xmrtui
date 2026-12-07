# Monero simple-request RPC

A [connection](https://docs.rs/monero-interface) to a
[Monero daemon](https://docs.rs/monero-daemon-rpc) via
[`simple-request`](https://docs.rs/simple-request), built around
[`monero-oxide`](https://docs.rs/monero-oxide).

## Vendored copy (0.1.0, MIT)

This is the published 0.1.0 release with two changes, both for Cuprate (the
node xmrtui can run itself). Both are commented at the patch site in
`src/lib.rs` (`inner_post` and `inner_post_raw`):

1. **Batch requests fall back instead of failing.** `MoneroDaemon::new`
   probes `/json_rpc` with a batch, and Cuprate answers a batch with a
   plain-text 400. The probe now retries that one request as a single
   call, which a batch-less daemon answers normally. Batching still works
   everywhere else, and a non-batch error is returned unchanged.
2. **`Content-Type: application/json` on JSON routes.** Cuprate rejects a
   JSON-RPC body without it (415); monerod does not care. The header is
   added to every request except the `.bin` (epee) routes, whose binary
   body is left exactly as it was.

`[patch.crates-io]` in the workspace root points
`monero-simple-request-rpc` here. Remove both once a release handles these;
nothing else in the crate is modified.
