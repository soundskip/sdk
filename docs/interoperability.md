# Synthetic cross-repository checks

Run `scripts/interoperability.py` with explicit SDK, server, and protocol checkout paths. It builds the actual Rust and Go CLIs, uses protocol v1 vectors, and exercises invited contribution through a disposable PostgreSQL schema. Python 3 uses only its standard library. Requires Rust stable, a Go toolchain compatible with the server's `go.mod`, PostgreSQL client tools, and Git. Local cluster mode also requires `initdb` and `pg_ctl` and must run as a non-root user.

```sh
python3 scripts/interoperability.py \
  --sdk /path/to/sdk --server /path/to/server --protocol /path/to/protocol \
  --local-postgres
```

Local mode creates a private temporary PostgreSQL cluster with Unix sockets only, stops it, and removes it on exit. It ignores inherited database and Soundskip credentials. Rust build outputs use a temporary `CARGO_TARGET_DIR`; Go builds use `-mod=readonly`. Checkouts need not be siblings and remain unmodified.

For CI or a hosted disposable database, set `SOUNDSKIP_TEST_DATABASE_URL` privately to a PostgreSQL URL and pass `--disposable-database` instead. This explicit opt-in is mandatory. Never point it at a developer or production database. The role must create and drop schemas. Each run creates a random schema and drops it on exit; SIGKILL or host loss can leave a schema requiring manual cleanup. The script never reads `SOUNDSKIP_DATABASE_URL` and never prints credentials, DSNs, or subprocess output. Failed commands report an operation label and exit status, timeout, startup failure, or invalid JSON output; reproduce them in a separate disposable environment for further diagnostics.

## Coverage

- Go and Rust identity CLIs match every valid v1 identity vector, including whole-file rendition hashes. CLI-representable invalid identity inputs fail. JSON-only inputs such as NUL, unpaired surrogates, null, and non-string values cannot cross argv; library validation tests own those cases.
- The protocol recipe generates silent MPEG-1 Layer III frames entirely in memory. Their reference file digest and CLI mark match the published vectors. Every MP3 resolve vector checks exact local times, changed ad lengths, absent ads, ambiguity, and fail-closed outcomes. No encoder, downloaded media, or checked-in audio is needed.
- Every strict invalid document is rejected by Rust resolve, Go submit, and the live contributor HTTP endpoint, preserving raw JSON tokens and duplicate fields.
- Administrative CLI migration, bootstrap, one-use invitations, credential redemption, explicit trust, two-contributor corroboration, and idempotent submission replay lead to publication. The harness waits for the private publication outbox to drain before asserting that one trusted contributor, or one trusted plus one untrusted contributor, cannot publish coverage. Only this readiness check reads the test database; playback uses files.
- Snapshot publication and a database-free mirror preserve the document bytes. Before every snapshot, including after moderation, the harness drains the outbox and stops the writer cleanly: HTTP visibility and an empty outbox do not prove the publisher has released its exclusive source lock. It restarts the writer for the next moderation transition. Rust resolves listener renditions using the mirrored document with the write process stopped. Moderation hide, restore, and hide produce increasing revisions, restoration, and deletion tombstones. The mirror returns 404 after removal, even after the upstream and writer stop.

The weekly/manual interoperability workflow checks public repository mains. It retains the existing v0 smoke test and runs this v1 harness against a PostgreSQL service. An unavailable CLI or incompatible contract fails the run; there is no skip or fallback to mocked binaries.

Use only authorized synthetic annotations in this private alpha. This check does not authorize public writes, public evidence export, collection of podcast data, or a community contribution license. All HTTP services bind to loopback and receive JSON metadata only. Processes, requests, and build commands have deadlines; temporary credentials and generated files disappear on normal exit, failure, SIGINT, or SIGTERM.
